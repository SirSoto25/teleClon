//! `MockBackend`: implementación simulada y determinista de `tc_core::ChatBackend`
//! (semilla fija, latencia configurable, modo sin conexión, mensajes entrantes guionizados
//! con tokio y un chat secreto simulado). Ver docs/architecture.md §5.
//!
//! El chat secreto de este hito es solo una simulación de estado: no ejecuta todavía el
//! cifrado real de `tc-secret` (la huella visual es ilustrativa, no deriva de una clave).
#![forbid(unsafe_code)]

mod audio;
mod data;
mod dialog_actions;
/// Grupo con temas (foro) simulado.
mod forum;
pub mod gifs;
mod images;
/// Crear chats nuevos: desconocidos por `@usuario`/teléfono y grupos básicos (S36).
mod new_chats;
mod rng;
mod search;
/// Subidas y descargas simuladas con progreso, cancelación y fallos inyectables (ADR-0011).
mod transfers;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures::stream::{self, BoxStream, StreamExt};
use tc_core::*;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::task::JoinHandle;

use crate::rng::Lcg;
pub use new_chats::{FIRST_NEW_GROUP, PRIVATE_STRANGER, STRANGER};
pub use forum::{FORUM_BUSY_TOPIC, FORUM_CHAT, FORUM_GROUP};
pub use transfers::{MAX_STEPS, TransferSim};
pub use data::{ANIMATED_SET_ID, BIG_CHAT, BIG_CHAT_LEN, ME, SECRET_ID, UNREAD_CHAT, UNREAD_CHAT_COUNT};

#[derive(Debug, Clone)]
pub struct MockConfig {
    pub seed: u64,
    /// Retardo artificial de cada operación (0 = inmediato).
    pub latency: Duration,
    /// Instante "ahora" del que cuelgan las fechas de muestra (`None` = reloj real).
    pub now: Option<i64>,
    /// Retardo con el que la otra parte acepta un chat secreto solicitado.
    pub secret_accept_delay: Duration,
    /// Arrancar con la sesión ya iniciada (por defecto) o en la pantalla de login.
    pub logged_in: bool,
    /// Retardo con el que «otro dispositivo» escanea el QR simulado.
    pub qr_accept_delay: Duration,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            latency: Duration::ZERO,
            now: None,
            secret_accept_delay: Duration::from_millis(300),
            logged_in: true,
            qr_accept_delay: Duration::from_secs(2),
        }
    }
}

struct State {
    me: User,
    users: BTreeMap<UserId, User>,
    groups: BTreeMap<GroupId, Group>,
    secrets: BTreeMap<SecretChatId, SecretChat>,
    dialogs: HashMap<PeerRef, Dialog>,
    messages: HashMap<PeerRef, Vec<Message>>,
    sets: Vec<StickerSet>,
    rng: Lcg,
    offline: bool,
    clock: i64,
    next_secret: i32,
    auth: AuthState,
    /// Teléfono del login en curso (simulado).
    auth_phone: Option<String>,
    /// Uso de emojis del panel: emoji → (veces, último uso).
    emoji: HashMap<String, (u32, i64)>,
    /// Gestión de chats (bloqueados, mensajes fijados, silencios con plazo): ver `dialog_actions.rs`.
    acts: dialog_actions::Acts,
    /// Temas de los grupos foro y a qué tema va cada mensaje (ver `forum.rs`).
    forums: forum::Forums,
    /// Desconocidos con teléfono, privacidad de grupos y siguiente grupo creado (`new_chats.rs`).
    dir: new_chats::Directory,
}

struct Inner {
    state: Mutex<State>,
    tx: broadcast::Sender<BackendEvent>,
    auth_tx: broadcast::Sender<AuthState>,
    cfg: MockConfig,
    /// Subidas y descargas en curso y su simulación (ver `transfers.rs`).
    transfers: transfers::Transfers,
}

pub struct MockBackend {
    inner: Arc<Inner>,
    script: Mutex<Option<JoinHandle<()>>>,
}

fn real_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new(MockConfig::default())
    }
}

impl MockBackend {
    pub fn new(cfg: MockConfig) -> Self {
        let now = cfg.now.unwrap_or_else(real_now);
        let mut seed = data::build(cfg.seed, now);
        let forums = forum::seed(&mut seed, now, cfg.seed);
        let dir = new_chats::seed(&mut seed.users);
        let state = State {
            me: seed.me.clone(),
            users: seed.users,
            groups: seed.groups,
            secrets: seed.secrets,
            dialogs: seed.dialogs,
            messages: seed.messages,
            sets: seed.sets,
            rng: Lcg::new(cfg.seed.wrapping_add(1)),
            offline: false,
            clock: now,
            next_secret: 2,
            auth: if cfg.logged_in { AuthState::LoggedIn(seed.me.clone()) } else { AuthState::LoggedOut },
            auth_phone: None,
            emoji: HashMap::new(),
            acts: dialog_actions::Acts::default(),
            forums,
            dir,
        };
        let (tx, _) = broadcast::channel(1024);
        let (auth_tx, _) = broadcast::channel(64);
        Self { inner: Arc::new(Inner { state: Mutex::new(state), tx, auth_tx, cfg, transfers: Default::default() }), script: Mutex::new(None) }
    }

    /// Conmuta el modo sin conexión: las operaciones devuelven `Network` y se emite `Connection`.
    pub fn set_offline(&self, offline: bool) {
        self.inner.lock().offline = offline;
        self.inner.emit(BackendEvent::Connection(if offline {
            ConnectionState::Offline
        } else {
            ConnectionState::Online
        }));
    }

    /// Arranca el guion de tiempo real: cada `interval` llega un mensaje entrante simulado
    /// (precedido de «escribiendo…»). Requiere un runtime tokio. Sustituye a un guion previo.
    pub fn start_script(&self, interval: Duration) {
        let inner = Arc::clone(&self.inner);
        let handle = tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                inner.simulate_incoming(interval / 4).await;
            }
        });
        if let Some(old) = self.script.lock().unwrap().replace(handle) {
            old.abort();
        }
    }

    pub fn stop_script(&self) {
        if let Some(h) = self.script.lock().unwrap().take() {
            h.abort();
        }
    }

    /// Inyecta un mensaje entrante ahora mismo (útil en tests y demos).
    pub fn inject_incoming(&self, peer: PeerRef, text: &str) -> BackendResult<Message> {
        self.inner.incoming(peer, text.to_string())
    }
}

impl Drop for MockBackend {
    fn drop(&mut self) {
        self.stop_script();
    }
}

impl State {
    fn tick(&mut self) -> Timestamp {
        self.clock += 1;
        Timestamp(self.clock)
    }

    fn peer_title(&self, peer: PeerRef) -> Option<String> {
        match peer {
            PeerRef::User(u) => self.users.get(&u).map(User::display_name),
            PeerRef::Group(g) => self.groups.get(&g).map(|g| g.title.clone()),
            PeerRef::Secret(s) => self.secrets.get(&s).and_then(|s| self.users.get(&s.user)).map(User::display_name),
        }
    }

    /// Foto de perfil vigente del chat (en un chat secreto, la del otro usuario).
    fn peer_photo(&self, peer: PeerRef) -> Option<ProfilePhoto> {
        match peer {
            PeerRef::User(u) if u == self.me.id => self.me.photo,
            PeerRef::User(u) => self.users.get(&u).and_then(|u| u.photo),
            PeerRef::Group(g) => self.groups.get(&g).and_then(|g| g.photo),
            PeerRef::Secret(s) => self.secrets.get(&s).and_then(|s| self.users.get(&s.user)).and_then(|u| u.photo),
        }
    }

    fn ensure_peer(&self, peer: PeerRef) -> BackendResult<()> {
        if self.dialogs.contains_key(&peer) { Ok(()) } else { Err(BackendError::NotFound) }
    }

    fn ensure_writable(&self, peer: PeerRef) -> BackendResult<()> {
        self.ensure_peer(peer)?;
        match peer {
            PeerRef::Secret(s) => match self.secrets.get(&s).map(|c| c.state) {
                Some(SecretChatState::Accepted) => Ok(()),
                _ => Err(BackendError::Forbidden("el chat secreto no está activo".into())),
            },
            PeerRef::Group(g) if self.groups.get(&g).is_some_and(|g| g.kind == GroupKind::Channel) => {
                Err(BackendError::Forbidden("no puedes escribir en este canal".into()))
            }
            _ => Ok(()),
        }
    }

    fn blank_message(&self, peer: PeerRef, outgoing: bool, sender: Option<UserId>) -> Message {
        Message {
            id: MsgId(0),
            peer,
            sender,
            date: Timestamp(self.clock),
            edit_date: None,
            outgoing,
            text: String::new(),
            entities: vec![],
            reply_to: None,
            forwarded_from: None,
            media: None,
            sticker: None,
            reactions: vec![],
            random_id: None,
            state: SendState::Sent,
            ttl_secs: match peer {
                PeerRef::Secret(s) => self.secrets.get(&s).and_then(|c| c.ttl_secs),
                _ => None,
            },
        }
    }

    /// Añade el mensaje al historial, asigna id y fecha, y actualiza el diálogo.
    fn append(&mut self, mut m: Message) -> (Message, Dialog) {
        let peer = m.peer;
        m.date = self.tick();
        let list = self.messages.entry(peer).or_default();
        m.id = MsgId(list.last().map_or(0, |l| l.id.0) + 1);
        list.push(m.clone());
        let d = self.dialogs.get_mut(&peer).expect("diálogo comprobado antes");
        d.last_message = Some(m.clone());
        d.activity = m.date;
        if !m.outgoing {
            d.unread_count += 1;
        } else {
            d.draft = None;
        }
        (m, d.clone())
    }

    fn find_mut(&mut self, peer: PeerRef, id: MsgId) -> BackendResult<&mut Message> {
        let list = self.messages.get_mut(&peer).ok_or(BackendError::NotFound)?;
        let idx = list.binary_search_by_key(&id, |m| m.id).map_err(|_| BackendError::NotFound)?;
        Ok(&mut list[idx])
    }

    fn refresh_last(&mut self, peer: PeerRef) -> Dialog {
        let last = self.messages.get(&peer).and_then(|l| l.last().cloned());
        let d = self.dialogs.get_mut(&peer).expect("diálogo existente");
        d.last_message = last;
        d.clone()
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, ev: BackendEvent) {
        // Sin suscriptores no es un error.
        let _ = self.tx.send(ev);
    }

    async fn gate(&self) -> BackendResult<()> {
        if !self.cfg.latency.is_zero() {
            tokio::time::sleep(self.cfg.latency).await;
        }
        if self.lock().offline { Err(BackendError::Network) } else { Ok(()) }
    }

    fn incoming(&self, peer: PeerRef, text: String) -> BackendResult<Message> {
        // En un grupo foro el entrante va a un tema (ver `forum.rs`).
        if let Some(r) = self.forum_incoming(peer, None, &text) {
            return r;
        }
        let (m, d) = {
            let mut st = self.lock();
            st.ensure_peer(peer)?;
            let sender = match peer {
                PeerRef::User(u) => Some(u),
                PeerRef::Secret(s) => st.secrets.get(&s).map(|c| c.user),
                PeerRef::Group(g) => {
                    if st.groups.get(&g).is_some_and(|g| g.kind == GroupKind::Channel) {
                        None
                    } else {
                        let ids: Vec<UserId> = st.users.values().filter(|u| u.is_contact).map(|u| u.id).collect();
                        Some(ids[st.rng.below(ids.len())])
                    }
                }
            };
            let mut m = st.blank_message(peer, false, sender);
            m.text = text;
            st.append(m)
        };
        self.emit(BackendEvent::MessageNew(m.clone()));
        self.emit(BackendEvent::DialogUpserted(d));
        Ok(m)
    }

    async fn simulate_incoming(&self, typing_for: Duration) {
        let (peer, user, text) = {
            let mut st = self.lock();
            if st.offline {
                return;
            }
            let mut peers: Vec<PeerRef> = st
                .dialogs
                .values()
                .filter(|d| !d.archived && !matches!(d.peer, PeerRef::Secret(_)))
                .map(|d| d.peer)
                .collect();
            peers.sort_by_key(|p| format!("{p:?}"));
            let peer = peers[st.rng.below(peers.len())];
            let user = match peer {
                PeerRef::User(u) => Some(u),
                _ => None,
            };
            (peer, user, data::incoming_text(&mut st.rng))
        };
        if let Some(user) = user {
            self.emit(BackendEvent::Typing { peer, user, typing: true });
            tokio::time::sleep(typing_for).await;
            self.emit(BackendEvent::Typing { peer, user, typing: false });
        }
        let _ = self.incoming(peer, text);
    }
}

#[async_trait]
impl ProfileApi for MockBackend {
    async fn me(&self) -> BackendResult<User> {
        self.inner.gate().await?;
        Ok(self.inner.lock().me.clone())
    }
    async fn user(&self, id: UserId) -> BackendResult<User> {
        self.inner.gate().await?;
        self.inner.lock().users.get(&id).cloned().ok_or(BackendError::NotFound)
    }
    async fn group(&self, id: GroupId) -> BackendResult<Group> {
        self.inner.gate().await?;
        self.inner.lock().groups.get(&id).cloned().ok_or(BackendError::NotFound)
    }
    async fn contacts(&self) -> BackendResult<Vec<User>> {
        self.inner.gate().await?;
        Ok(self.inner.lock().users.values().filter(|u| u.is_contact).cloned().collect())
    }
    async fn set_blocked(&self, user: UserId, blocked: bool) -> BackendResult<()> {
        self.act_set_blocked(user, blocked).await
    }
    async fn chat_info(&self, peer: PeerRef) -> BackendResult<ChatInfo> {
        self.act_chat_info(peer).await
    }
    async fn resolve_username(&self, query: &str) -> BackendResult<Option<User>> {
        self.act_resolve(query).await
    }
}

#[async_trait]
impl DialogsApi for MockBackend {
    async fn folders(&self) -> BackendResult<Vec<ChatFolder>> {
        self.inner.gate().await?;
        let base = ChatFolder::default();
        Ok(vec![
            ChatFolder { id: 2, title: "Trabajo".into(), emoticon: Some("💼".into()), include_groups: true, include_peers: vec![BIG_CHAT], ..base.clone() },
            ChatFolder { id: 3, title: "Familia".into(), include_contacts: true, exclude_muted: true, ..base.clone() },
            ChatFolder { id: 4, title: "Canales".into(), include_broadcasts: true, ..base },
        ])
    }
    async fn dialogs(&self, page: DialogsPage) -> BackendResult<Vec<Dialog>> {
        self.inner.gate().await?;
        let st = self.inner.lock();
        let mut list: Vec<Dialog> = st.dialogs.values().filter(|d| d.archived == page.archived).cloned().collect();
        list.sort_by(|a, b| {
            let pa = a.pinned_order.unwrap_or(u32::MAX);
            let pb = b.pinned_order.unwrap_or(u32::MAX);
            pa.cmp(&pb).then(b.activity.cmp(&a.activity)).then_with(|| format!("{:?}", a.peer).cmp(&format!("{:?}", b.peer)))
        });
        Ok(list.into_iter().skip(page.offset).take(page.limit).collect())
    }

    async fn set_pinned(&self, peer: PeerRef, pinned: bool) -> BackendResult<()> {
        self.inner.gate().await?;
        let d = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            dialog_actions::check_pin_limit(&st.dialogs, peer, pinned)?;
            let next = st.dialogs.values().filter_map(|d| d.pinned_order).max().map_or(0, |m| m + 1);
            let d = st.dialogs.get_mut(&peer).expect("comprobado");
            d.pinned_order = if pinned { d.pinned_order.or(Some(next)) } else { None };
            d.clone()
        };
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(())
    }

    async fn set_archived(&self, peer: PeerRef, archived: bool) -> BackendResult<()> {
        self.inner.gate().await?;
        let d = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            let d = st.dialogs.get_mut(&peer).expect("comprobado");
            d.archived = archived;
            if archived {
                d.pinned_order = None;
            }
            d.clone()
        };
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(())
    }

    async fn set_muted(&self, peer: PeerRef, muted: bool) -> BackendResult<()> {
        self.inner.gate().await?;
        let d = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            let d = st.dialogs.get_mut(&peer).expect("comprobado");
            d.muted = muted;
            d.clone()
        };
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(())
    }

    async fn save_draft(&self, peer: PeerRef, draft: Option<Draft>) -> BackendResult<()> {
        self.inner.gate().await?;
        let d = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            let d = st.dialogs.get_mut(&peer).expect("comprobado");
            d.draft = draft.filter(|d| !d.text.is_empty());
            d.clone()
        };
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(())
    }

    async fn mute_until(&self, peer: PeerRef, until: Option<Timestamp>) -> BackendResult<()> {
        self.act_mute_until(peer, until).await
    }
    async fn set_unread_mark(&self, peer: PeerRef, unread: bool) -> BackendResult<()> {
        self.act_unread_mark(peer, unread).await
    }
    async fn mark_dialog_read(&self, peer: PeerRef) -> BackendResult<()> {
        self.act_mark_dialog_read(peer).await
    }
    async fn clear_history(&self, peer: PeerRef) -> BackendResult<()> {
        self.act_clear_history(peer).await
    }
    async fn delete_dialog(&self, peer: PeerRef, revoke: bool) -> BackendResult<()> {
        self.act_delete_dialog(peer, revoke).await
    }
    async fn leave_chat(&self, peer: PeerRef) -> BackendResult<()> {
        self.act_leave_chat(peer).await
    }
    async fn create_group(&self, title: String, users: Vec<UserId>) -> BackendResult<NewGroup> {
        self.act_create_group(title, users).await
    }
}

#[async_trait]
impl MessagesApi for MockBackend {
    async fn history(&self, peer: PeerRef, anchor: Anchor, limit: usize) -> BackendResult<Vec<Message>> {
        self.inner.gate().await?;
        let st = self.inner.lock();
        if st.is_new_private(peer) {
            return Ok(Vec::new());
        }
        st.ensure_peer(peer)?;
        let list: &[Message] = st.messages.get(&peer).map_or(&[], Vec::as_slice);
        // Índice del primer mensaje con id >= x.
        let lower = |x: MsgId| list.partition_point(|m| m.id < x);
        let (start, end) = match anchor {
            Anchor::Latest => (list.len().saturating_sub(limit), list.len()),
            Anchor::Before(id) => {
                let e = lower(id);
                (e.saturating_sub(limit), e)
            }
            Anchor::After(id) => {
                let s = list.partition_point(|m| m.id <= id);
                (s, (s + limit).min(list.len()))
            }
            Anchor::Around(id) => {
                let c = lower(id);
                let s = c.saturating_sub(limit / 2);
                (s, (s + limit).min(list.len()))
            }
        };
        Ok(list[start..end].to_vec())
    }

    async fn search_in_chat(&self, peer: PeerRef, query: SearchQuery) -> BackendResult<SearchPage> {
        self.inner.gate().await?;
        let st = self.inner.lock();
        st.ensure_peer(peer)?;
        Ok(search::search(st.messages.get(&peer).into_iter().flatten(), &query))
    }

    async fn search_global(&self, query: GlobalSearchQuery) -> BackendResult<GlobalSearchPage> {
        self.inner.gate().await?;
        let st = self.inner.lock();
        let topic_of = |m: &Message| match m.peer {
            PeerRef::Group(g) => st.forums.topic_of(g, m.id),
            _ => None,
        };
        Ok(search::search_global(st.messages.values().flatten(), &query, topic_of))
    }

    async fn send_text(&self, peer: PeerRef, msg: OutgoingText) -> BackendResult<Message> {
        self.inner.gate().await?;
        if msg.text.trim().is_empty() {
            return Err(BackendError::InvalidInput("text"));
        }
        let (m, d) = {
            let mut st = self.inner.lock();
            st.writable(peer)?;
            if let Some(prev) = st.messages.get(&peer).and_then(|l| l.iter().rev().find(|m| m.random_id == Some(msg.random_id))) {
                return Ok(prev.clone());
            }
            if let Some(r) = msg.reply_to {
                st.find_mut(peer, r)?;
            }
            let me = st.me.id;
            let mut m = st.blank_message(peer, true, Some(me));
            m.text = msg.text;
            m.entities = msg.entities;
            m.reply_to = msg.reply_to;
            m.random_id = Some(msg.random_id);
            st.append(m)
        };
        self.inner.emit(BackendEvent::MessageSent { random_id: msg.random_id, msg: m.clone() });
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(m)
    }

    async fn edit_message(&self, peer: PeerRef, id: MsgId, text: String, entities: Vec<TextEntity>) -> BackendResult<Message> {
        self.inner.gate().await?;
        if text.trim().is_empty() {
            return Err(BackendError::InvalidInput("text"));
        }
        let (m, d) = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            let now = st.tick();
            let m = st.find_mut(peer, id)?;
            if !m.outgoing {
                return Err(BackendError::Forbidden("solo puedes editar tus mensajes".into()));
            }
            m.text = text;
            m.entities = entities;
            m.edit_date = Some(now);
            let m = m.clone();
            let is_last = st.messages[&peer].last().is_some_and(|l| l.id == id);
            let d = if is_last { Some(st.refresh_last(peer)) } else { None };
            (m, d)
        };
        self.inner.emit(BackendEvent::MessageEdited(m.clone()));
        if let Some(d) = d {
            self.inner.emit(BackendEvent::DialogUpserted(d));
        }
        Ok(m)
    }

    async fn delete_messages(&self, peer: PeerRef, ids: Vec<MsgId>, _revoke: bool) -> BackendResult<()> {
        self.inner.gate().await?;
        let (removed, d) = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            let list = st.messages.get_mut(&peer).ok_or(BackendError::NotFound)?;
            let removed: Vec<MsgId> = list.iter().filter(|m| ids.contains(&m.id)).map(|m| m.id).collect();
            list.retain(|m| !ids.contains(&m.id));
            (removed, st.refresh_last(peer))
        };
        if !removed.is_empty() {
            self.inner.emit(BackendEvent::MessagesDeleted { peer, ids: removed });
            self.inner.emit(BackendEvent::DialogUpserted(d));
        }
        Ok(())
    }

    async fn forward_messages(&self, from: PeerRef, ids: Vec<MsgId>, to: Vec<PeerRef>, hide_sender: bool) -> BackendResult<()> {
        self.inner.gate().await?;
        let mut events = Vec::new();
        {
            let mut st = self.inner.lock();
            st.ensure_peer(from)?;
            for dest in &to {
                st.writable(*dest)?;
            }
            let originals: Vec<Message> = st
                .messages
                .get(&from)
                .map(|l| l.iter().filter(|m| ids.contains(&m.id)).cloned().collect())
                .unwrap_or_default();
            if originals.is_empty() {
                return Err(BackendError::NotFound);
            }
            let me = st.me.id;
            for dest in to {
                for o in &originals {
                    let mut m = st.blank_message(dest, true, Some(me));
                    m.text = o.text.clone();
                    m.entities = o.entities.clone();
                    m.media = o.media.clone();
                    m.sticker = o.sticker.clone();
                    if !hide_sender {
                        let name = o.sender.and_then(|s| st.users.get(&s)).map_or_else(|| st.peer_title(from).unwrap_or_default(), User::display_name);
                        m.forwarded_from = Some(name);
                    }
                    let (m, d) = st.append(m);
                    events.push(BackendEvent::MessageNew(m));
                    events.push(BackendEvent::DialogUpserted(d));
                }
            }
        }
        events.into_iter().for_each(|e| self.inner.emit(e));
        Ok(())
    }

    async fn send_reaction(&self, peer: PeerRef, id: MsgId, emoji: Option<String>) -> BackendResult<()> {
        self.inner.gate().await?;
        let reactions = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            let m = st.find_mut(peer, id)?;
            if let Some(i) = m.reactions.iter().position(|r| r.mine) {
                m.reactions[i].count -= 1;
                m.reactions[i].mine = false;
                if m.reactions[i].count == 0 {
                    m.reactions.remove(i);
                }
            }
            if let Some(e) = emoji {
                match m.reactions.iter_mut().find(|r| r.emoji == e) {
                    Some(r) => {
                        r.count += 1;
                        r.mine = true;
                    }
                    None => m.reactions.push(ReactionCount { emoji: e, count: 1, mine: true }),
                }
            }
            m.reactions.clone()
        };
        self.inner.emit(BackendEvent::Reactions { peer, msg_id: id, reactions });
        Ok(())
    }

    async fn mark_read(&self, peer: PeerRef, max_id: MsgId) -> BackendResult<()> {
        self.inner.gate().await?;
        let d = {
            let mut st = self.inner.lock();
            st.ensure_peer(peer)?;
            let unread = st
                .messages
                .get(&peer)
                .map_or(0, |l| l.iter().filter(|m| !m.outgoing && m.id > max_id).count() as u32);
            let d = st.dialogs.get_mut(&peer).expect("comprobado");
            d.unread_count = d.unread_count.min(unread);
            d.read_inbox_max_id = d.read_inbox_max_id.max(max_id);
            d.unread_mark = false;
            d.clone()
        };
        self.inner.emit(BackendEvent::ReadInbox { peer, max_id });
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(())
    }

    async fn set_typing(&self, peer: PeerRef, _typing: bool) -> BackendResult<()> {
        self.inner.gate().await?;
        self.inner.lock().ensure_peer(peer)
    }

    async fn pin_message(&self, peer: PeerRef, id: MsgId, pinned: bool) -> BackendResult<()> {
        self.act_pin_message(peer, id, pinned).await
    }
}

#[async_trait]
impl MediaApi for MockBackend {
    /// Con progreso simulado por trozos y cancelable (ver `transfers.rs`); los mensajes se crean al
    /// terminar la «subida».
    async fn send_media(&self, peer: PeerRef, media: OutgoingMedia) -> BackendResult<Vec<Message>> {
        self.inner.gate().await?;
        if media.items.is_empty() || media.items.len() != media.random_ids.len() {
            return Err(BackendError::InvalidInput("items"));
        }
        self.inner.lock().writable(peer)?;
        let upload = self.simulate_upload(peer, &media).await?;
        let r = self.commit_media(peer, &media);
        upload.finish(r.as_ref().map(|_| ()).map_err(Clone::clone));
        r
    }

    async fn download_media_to(&self, peer: PeerRef, msg: MsgId, file: FileRef, variant: MediaVariant, dest: std::path::PathBuf) -> BackendResult<TransferId> {
        self.download_to(peer, msg, file, variant, dest).await
    }

    async fn cancel_transfer(&self, id: TransferId) -> BackendResult<()> {
        self.cancel(id);
        Ok(())
    }

    /// PNG sintético (cuadrado de 160 o 640 px) si `photo` es la foto vigente del chat.
    async fn download_profile_photo(&self, peer: PeerRef, photo: ProfilePhoto, size: PhotoSize) -> BackendResult<Vec<u8>> {
        self.inner.gate().await?;
        if self.inner.lock().peer_photo(peer) != Some(photo) {
            return Err(BackendError::NotFound);
        }
        let side = images::profile_side(size);
        // Codificar el PNG cuesta unos ms: fuera del hilo del runtime si lo hay.
        Ok(off_thread(move || images::png(photo.id, side, side)).await)
    }

    /// PNG sintético con las proporciones del medio (vista previa ≤ 800 px, completa ≤ 1600 px); los
    /// documentos devuelven bytes de relleno en `Full` y no tienen vista previa.
    async fn download_media(&self, peer: PeerRef, msg: MsgId, file: FileRef, variant: MediaVariant) -> BackendResult<Vec<u8>> {
        self.inner.gate().await?;
        // GIFs de muestra: se descargan igual desde el panel (`MsgId(0)`) que desde un mensaje.
        if let Some(bytes) = off_thread({
            let file = file.clone();
            move || gifs::download(&file, variant)
        })
        .await
        {
            return Ok(bytes);
        }
        let (w, h, voice) = {
            let st = self.inner.lock();
            let m = st.messages.get(&peer).and_then(|l| l.iter().find(|m| m.id == msg)).ok_or(BackendError::NotFound)?;
            let md = m.media.as_ref().filter(|md| md.file.as_ref().is_some_and(|f| f.id == file.id)).ok_or(BackendError::NotFound)?;
            let voice = (md.kind == MediaKind::Voice && md.local_path.is_none()).then(|| md.duration_secs.unwrap_or(5));
            (md.width, md.height, voice)
        };
        // Notas de voz generadas: un WAV de su duración (las enviadas desde disco no tienen bytes).
        if let (Some(secs), MediaVariant::Full) = (voice, variant) {
            return Ok(off_thread(move || audio::voice_wav(file.id, secs)).await);
        }
        match (file.kind, variant) {
            (FileKind::Photo, v) => {
                let (w, h) = images::variant_dims(w, h, v);
                Ok(off_thread(move || images::png(file.id, w, h)).await)
            }
            (FileKind::Document, MediaVariant::Full) => Ok(images::document(file.id, file.size_bytes)),
            (FileKind::Document, MediaVariant::Thumb) => Err(BackendError::NotFound),
        }
    }
}

impl MockBackend {
    /// Crea los mensajes de un `send_media` ya «subido» y emite sus `MessageSent`.
    fn commit_media(&self, peer: PeerRef, media: &OutgoingMedia) -> BackendResult<Vec<Message>> {
        let mut out = Vec::new();
        let mut events = Vec::new();
        {
            let mut st = self.inner.lock();
            st.writable(peer)?;
            let me = st.me.id;
            for (i, (item, rid)) in media.items.iter().zip(&media.random_ids).enumerate() {
                let mut m = st.blank_message(peer, true, Some(me));
                m.media = Some(Media {
                    id: 90_000 + st.clock + i as i64,
                    kind: item.kind,
                    file_name: Some(item.file_name.clone()),
                    size_bytes: item.size_bytes,
                    width: item.width,
                    height: item.height,
                    duration_secs: None,
                    local_path: Some(item.path.clone()),
                    file: None,
                    audio: (item.kind == MediaKind::Voice).then(|| AudioInfo { voice: true, ..Default::default() }),
                });
                if let Some(md) = m.media.as_mut() {
                    md.file = Some(images::file_ref(md.kind, md.id, md.size_bytes));
                }
                if i == 0 {
                    m.text = media.caption.clone();
                    m.reply_to = media.reply_to;
                }
                m.random_id = Some(*rid);
                let (m, d) = st.append(m);
                events.push(BackendEvent::MessageSent { random_id: *rid, msg: m.clone() });
                events.push(BackendEvent::DialogUpserted(d));
                out.push(m);
            }
        }
        events.into_iter().for_each(|e| self.inner.emit(e));
        Ok(out)
    }
}

/// Ejecuta `f` en el pool bloqueante de tokio (o aquí mismo sin runtime).
async fn off_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(h) => match h.spawn_blocking(f).await {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        },
        Err(_) => f(),
    }
}

#[async_trait]
impl StickersApi for MockBackend {
    async fn installed_sticker_sets(&self) -> BackendResult<Vec<StickerSet>> {
        self.inner.gate().await?;
        Ok(self.inner.lock().sets.clone())
    }

    async fn send_sticker(&self, peer: PeerRef, sticker: StickerId, reply_to: Option<MsgId>, random_id: RandomId) -> BackendResult<Message> {
        self.inner.gate().await?;
        let (m, d) = {
            let mut st = self.inner.lock();
            st.writable(peer)?;
            let s = st.sets.iter().flat_map(|s| s.stickers.iter()).find(|s| s.id == sticker).cloned().ok_or(BackendError::NotFound)?;
            let me = st.me.id;
            let mut m = st.blank_message(peer, true, Some(me));
            m.sticker = Some(s);
            m.reply_to = reply_to;
            m.random_id = Some(random_id);
            st.append(m)
        };
        self.inner.emit(BackendEvent::MessageSent { random_id, msg: m.clone() });
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(m)
    }

    async fn saved_gifs(&self) -> BackendResult<Vec<Gif>> {
        self.inner.gate().await?;
        Ok(gifs::saved())
    }

    async fn search_gifs(&self, query: String, offset: String) -> BackendResult<GifPage> {
        self.inner.gate().await?;
        Ok(gifs::search(&query, &offset))
    }

    /// Mensaje con el documento del GIF (como hace la red: un `MediaKind::Gif`).
    async fn send_gif(&self, peer: PeerRef, gif: Gif, reply_to: Option<MsgId>, random_id: RandomId) -> BackendResult<Message> {
        self.inner.gate().await?;
        let gif = gifs::by_id(gif.id).ok_or(BackendError::NotFound)?;
        let (m, d) = {
            let mut st = self.inner.lock();
            st.writable(peer)?;
            let me = st.me.id;
            let mut m = st.blank_message(peer, true, Some(me));
            let ext = if gif.is_real_gif() { "gif" } else { "mp4" };
            m.media = Some(Media {
                id: gif.id,
                kind: MediaKind::Gif,
                file_name: Some(format!("{}.{ext}", gif.title.replace(' ', "_"))),
                size_bytes: gif.file.as_ref().map_or(0, |f| f.size_bytes),
                width: gif.width,
                height: gif.height,
                duration_secs: gif.duration_secs,
                local_path: None,
                file: gif.file,
                audio: None,
            });
            m.reply_to = reply_to;
            m.random_id = Some(random_id);
            st.append(m)
        };
        self.inner.emit(BackendEvent::MessageSent { random_id, msg: m.clone() });
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(m)
    }

    async fn emoji_usage(&self) -> BackendResult<Vec<EmojiUse>> {
        let st = self.inner.lock();
        let mut v: Vec<EmojiUse> = st.emoji.iter().map(|(e, (n, at))| EmojiUse { emoji: e.clone(), count: *n, last_used: Timestamp(*at) }).collect();
        v.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(b.count.cmp(&a.count)).then(a.emoji.cmp(&b.emoji)));
        Ok(v)
    }

    async fn record_emoji_use(&self, emoji: String, at: Timestamp) -> BackendResult<()> {
        let mut st = self.inner.lock();
        let e = st.emoji.entry(emoji).or_insert((0, at.0));
        e.0 += 1;
        e.1 = e.1.max(at.0);
        Ok(())
    }
}

#[async_trait]
impl SecretChatsApi for MockBackend {
    async fn secret_chats(&self) -> BackendResult<Vec<SecretChat>> {
        self.inner.gate().await?;
        Ok(self.inner.lock().secrets.values().cloned().collect())
    }

    async fn request_secret_chat(&self, user: UserId) -> BackendResult<SecretChat> {
        self.inner.gate().await?;
        let (chat, d) = {
            let mut st = self.inner.lock();
            let title = st.users.get(&user).map(User::display_name).ok_or(BackendError::NotFound)?;
            let id = SecretChatId(st.next_secret);
            st.next_secret += 1;
            let chat = SecretChat { id, user, state: SecretChatState::Waiting, outgoing: true, ttl_secs: None };
            st.secrets.insert(id, chat.clone());
            let peer = PeerRef::Secret(id);
            let activity = st.tick();
            let d = Dialog {
                peer,
                title,
                last_message: None,
                unread_count: 0,
                unread_mentions: 0,
                pinned_order: None,
                archived: false,
                muted: false,
                draft: None,
                activity,
                read_outbox_max_id: MsgId(0),
                read_inbox_max_id: MsgId(0),
                photo: st.users.get(&user).and_then(|u| u.photo),
                unread_mark: false,
            };
            st.dialogs.insert(peer, d.clone());
            st.messages.insert(peer, Vec::new());
            (chat, d)
        };
        self.inner.emit(BackendEvent::SecretChat(chat.clone()));
        self.inner.emit(BackendEvent::DialogUpserted(d));
        // La otra parte acepta tras un breve retraso.
        let inner = Arc::clone(&self.inner);
        let delay = inner.cfg.secret_accept_delay;
        let id = chat.id;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let updated = {
                let mut st = inner.lock();
                match st.secrets.get_mut(&id) {
                    Some(c) if c.state == SecretChatState::Waiting => {
                        c.state = SecretChatState::Accepted;
                        Some(c.clone())
                    }
                    _ => None,
                }
            };
            if let Some(c) = updated {
                inner.emit(BackendEvent::SecretChat(c));
            }
        });
        Ok(chat)
    }

    async fn accept_secret_chat(&self, id: SecretChatId) -> BackendResult<SecretChat> {
        self.inner.gate().await?;
        let chat = {
            let mut st = self.inner.lock();
            let c = st.secrets.get_mut(&id).ok_or(BackendError::NotFound)?;
            if c.state == SecretChatState::Discarded {
                return Err(BackendError::Forbidden("el chat secreto fue descartado".into()));
            }
            c.state = SecretChatState::Accepted;
            c.clone()
        };
        self.inner.emit(BackendEvent::SecretChat(chat.clone()));
        Ok(chat)
    }

    async fn discard_secret_chat(&self, id: SecretChatId) -> BackendResult<()> {
        self.inner.gate().await?;
        let chat = {
            let mut st = self.inner.lock();
            let c = st.secrets.get_mut(&id).ok_or(BackendError::NotFound)?;
            c.state = SecretChatState::Discarded;
            let c = c.clone();
            st.messages.insert(PeerRef::Secret(id), Vec::new());
            c
        };
        let d = self.inner.lock().refresh_last(PeerRef::Secret(id));
        self.inner.emit(BackendEvent::SecretChat(chat));
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(())
    }

    async fn set_secret_ttl(&self, id: SecretChatId, ttl_secs: Option<u32>) -> BackendResult<()> {
        self.inner.gate().await?;
        let chat = {
            let mut st = self.inner.lock();
            let c = st.secrets.get_mut(&id).ok_or(BackendError::NotFound)?;
            c.ttl_secs = ttl_secs;
            c.clone()
        };
        self.inner.emit(BackendEvent::SecretChat(chat));
        Ok(())
    }

    async fn secret_key_visual(&self, id: SecretChatId) -> BackendResult<KeyVisual> {
        self.inner.gate().await?;
        if !self.inner.lock().secrets.contains_key(&id) {
            return Err(BackendError::NotFound);
        }
        // Ilustrativa: determinista por id, sin relación con ninguna clave real.
        let mut r = Lcg::new(id.0 as u64 + 777);
        const EMOJI: &[&str] = &["🌵", "🦊", "🍋", "🎈", "🔔", "🐢", "🌙", "🧭", "🍄", "🪁", "🎲", "🦉"];
        let emoji = (0..4).map(|_| EMOJI[r.below(EMOJI.len())].to_string()).collect();
        let fingerprint = (0..8).map(|_| format!("{:04x}", r.next_u32() & 0xffff)).collect::<Vec<_>>().join(" ");
        Ok(KeyVisual { fingerprint, emoji })
    }
}

/// Código de inicio de sesión simulado (valor de prueba del mock, nunca una credencial real).
pub const MOCK_LOGIN_CODE: &str = "12345";
/// Contraseña 2FA simulada (valor de prueba del mock).
pub const MOCK_2FA_PASSWORD: &str = "prueba-2fa";
/// Espera simulada por límite de intentos (teléfonos que terminan en `9`).
pub const MOCK_FLOOD_SECS: u32 = 45;

impl Inner {
    fn set_auth(&self, st: AuthState) {
        self.lock().auth = st.clone();
        let _ = self.auth_tx.send(st);
    }

    /// Reglas del login simulado: un teléfono que termina en `0` no tiene cuenta, uno que
    /// termina en `2` tiene 2FA, uno que termina en `9` recibe `FloodWait(MOCK_FLOOD_SECS)` al
    /// pedir el código y el resto entra directamente con `MOCK_LOGIN_CODE`.
    fn mock_code(phone: &str) -> CodeRequest {
        CodeRequest { phone: phone.to_string(), kind: CodeKind::App, length: Some(5), next: Some(CodeKind::Sms), timeout_secs: Some(60) }
    }
}

#[async_trait]
impl AuthApi for MockBackend {
    async fn auth_state(&self) -> BackendResult<AuthState> {
        Ok(self.inner.lock().auth.clone())
    }

    async fn request_login_code(&self, phone: String) -> BackendResult<CodeRequest> {
        self.inner.gate().await?;
        let phone = phone.trim().to_string();
        if phone.len() < 5 || !phone.trim_start_matches('+').chars().all(|c| c.is_ascii_digit()) {
            return Err(BackendError::InvalidInput("phone"));
        }
        if phone.ends_with('9') {
            return Err(BackendError::FloodWait(MOCK_FLOOD_SECS));
        }
        let req = Inner::mock_code(&phone);
        self.inner.lock().auth_phone = Some(phone);
        self.inner.set_auth(AuthState::WaitingCode(req.clone()));
        Ok(req)
    }

    async fn resend_code(&self) -> BackendResult<CodeRequest> {
        self.inner.gate().await?;
        let phone = self.inner.lock().auth_phone.clone().ok_or(BackendError::InvalidInput("phone"))?;
        let req = CodeRequest { kind: CodeKind::Sms, next: None, ..Inner::mock_code(&phone) };
        self.inner.set_auth(AuthState::WaitingCode(req.clone()));
        Ok(req)
    }

    async fn sign_in(&self, code: String) -> BackendResult<SignInResult> {
        self.inner.gate().await?;
        let phone = self.inner.lock().auth_phone.clone().ok_or(BackendError::InvalidInput("phone"))?;
        if code.trim() != MOCK_LOGIN_CODE {
            return Err(BackendError::InvalidInput("code"));
        }
        if phone.ends_with('0') {
            self.inner.set_auth(AuthState::SignUpRequired);
            return Ok(SignInResult::SignUpNeeded);
        }
        if phone.ends_with('2') {
            let hint = Some("pista de prueba".to_string());
            self.inner.set_auth(AuthState::WaitingPassword { hint: hint.clone() });
            return Ok(SignInResult::PasswordNeeded { hint });
        }
        let me = self.inner.lock().me.clone();
        self.inner.set_auth(AuthState::LoggedIn(me.clone()));
        Ok(SignInResult::LoggedIn(me))
    }

    async fn check_password(&self, password: String) -> BackendResult<User> {
        self.inner.gate().await?;
        if !matches!(self.inner.lock().auth, AuthState::WaitingPassword { .. }) {
            return Err(BackendError::InvalidInput("password"));
        }
        if password != MOCK_2FA_PASSWORD {
            return Err(BackendError::InvalidInput("password"));
        }
        let me = self.inner.lock().me.clone();
        self.inner.set_auth(AuthState::LoggedIn(me.clone()));
        Ok(me)
    }

    async fn qr_login_start(&self) -> BackendResult<QrToken> {
        self.inner.gate().await?;
        let (token, me) = {
            let st = self.inner.lock();
            let token = QrToken { url: format!("tg://login?token=bW9jay1xci17fQ{}", st.clock), expires: Timestamp(st.clock + 30) };
            (token, st.me.clone())
        };
        self.inner.set_auth(AuthState::WaitingQr(token.clone()));
        // «Otro dispositivo» escanea el código tras un retraso.
        let inner = Arc::clone(&self.inner);
        let delay = inner.cfg.qr_accept_delay;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            if matches!(inner.lock().auth, AuthState::WaitingQr(_)) {
                inner.set_auth(AuthState::LoggedIn(me));
            }
        });
        Ok(token)
    }

    async fn log_out(&self) -> BackendResult<()> {
        self.inner.gate().await?;
        self.inner.lock().auth_phone = None;
        self.inner.set_auth(AuthState::LoggedOut);
        Ok(())
    }

    fn auth_events(&self) -> BoxStream<'static, AuthState> {
        let rx = self.inner.auth_tx.subscribe();
        stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => return Some((ev, rx)),
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return None,
                }
            }
        })
        .boxed()
    }
}

impl ChatBackend for MockBackend {
    fn events(&self) -> BoxStream<'static, BackendEvent> {
        let rx = self.inner.tx.subscribe();
        stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => return Some((ev, rx)),
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return None,
                }
            }
        })
        .boxed()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod folders_tests {
    use super::*;

    #[tokio::test]
    async fn mock_serves_three_folders() {
        let f = MockBackend::default().folders().await.unwrap();
        assert_eq!(f.len(), 3);
        let mut ids: Vec<i32> = f.iter().map(|x| x.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), 3, "ids distintos");
        assert!(f.iter().any(|x| !x.include_peers.is_empty()));
        assert!(f.iter().any(|x| x.exclude_muted));
    }
}
