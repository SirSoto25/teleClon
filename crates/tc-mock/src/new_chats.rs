//! Crear chats nuevos en el mock (S36): gente que no está en los contactos y se encuentra por
//! `@usuario` o teléfono, conversación privada que nace con el primer mensaje y grupos básicos
//! (`messages.createChat`), con los mismos errores y eventos que la red real.

use std::collections::{BTreeMap, HashMap, HashSet};

use tc_core::*;

use crate::{MockBackend, State};

/// Fuera de los contactos: `@carmen_vidal`, teléfono +34 600 111 222.
pub const STRANGER: UserId = UserId(1900);
/// Fuera de los contactos y sin permitir que lo añadan a grupos: `@hugo_prieto`, +34 600 333 444.
pub const PRIVATE_STRANGER: UserId = UserId(1901);
/// Primer id de los grupos creados en el mock.
pub const FIRST_NEW_GROUP: GroupId = GroupId(6000);

/// Directorio del mock: teléfonos conocidos, quién no deja que lo añadan y siguiente grupo.
pub(crate) struct Directory {
    phones: HashMap<String, UserId>,
    no_groups: HashSet<UserId>,
    next_group: i64,
}

/// Añade a los desconocidos (después de generar los datos, para no cambiar la semilla del resto).
pub(crate) fn seed(users: &mut BTreeMap<UserId, User>) -> Directory {
    let people = [(STRANGER, "Carmen", "Vidal", "carmen_vidal", "34600111222"), (PRIVATE_STRANGER, "Hugo", "Prieto", "hugo_prieto", "34600333444")];
    let mut phones = HashMap::new();
    for (id, first, last, username, phone) in people {
        users.insert(
            id,
            User {
                id,
                first_name: first.into(),
                last_name: last.into(),
                username: Some(username.into()),
                status: UserStatus::Recently,
                is_contact: false,
                is_bot: false,
                photo: crate::images::profile_photo(id.0),
            },
        );
        phones.insert(phone.to_string(), id);
    }
    Directory { phones, no_groups: HashSet::from([PRIVATE_STRANGER]), next_group: FIRST_NEW_GROUP.0 }
}

impl State {
    /// Escribir a un usuario conocido sin conversación la crea (vacía); el primer mensaje la llena.
    pub(crate) fn writable(&mut self, peer: PeerRef) -> BackendResult<()> {
        if let PeerRef::User(u) = peer
            && !self.dialogs.contains_key(&peer)
            && u != self.me.id
            && let Some(user) = self.users.get(&u)
        {
            let d = blank_dialog(peer, user.display_name(), user.photo, Timestamp(self.clock));
            self.dialogs.insert(peer, d);
        }
        self.ensure_writable(peer)
    }

    /// Un usuario conocido aún sin conversación (su historial está vacío, no «no existe»).
    pub(crate) fn is_new_private(&self, peer: PeerRef) -> bool {
        matches!(peer, PeerRef::User(u) if !self.dialogs.contains_key(&peer) && self.users.contains_key(&u))
    }
}

fn blank_dialog(peer: PeerRef, title: String, photo: Option<ProfilePhoto>, activity: Timestamp) -> Dialog {
    Dialog {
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
        photo,
        unread_mark: false,
    }
}

impl MockBackend {
    pub(crate) async fn act_resolve(&self, query: &str) -> BackendResult<Option<User>> {
        self.inner.gate().await?;
        let st = self.inner.lock();
        let id = match parse_lookup(query) {
            Some(Lookup::Username(name)) => {
                let name = name.to_lowercase();
                st.users.values().find(|u| u.username.as_deref().is_some_and(|x| x.to_lowercase() == name)).map(|u| u.id)
            }
            Some(Lookup::Phone(digits)) => st.dir.phones.get(&digits).copied(),
            None => None,
        };
        Ok(id.filter(|id| *id != st.me.id).and_then(|id| st.users.get(&id).cloned()))
    }

    pub(crate) async fn act_create_group(&self, title: String, users: Vec<UserId>) -> BackendResult<NewGroup> {
        self.inner.gate().await?;
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err(BackendError::InvalidInput("title"));
        }
        let title: String = title.chars().take(GROUP_TITLE_MAX_CHARS).collect();
        let (d, r) = {
            let mut st = self.inner.lock();
            let me = st.me.id;
            let mut invited: Vec<UserId> = Vec::new();
            for u in users.into_iter().filter(|u| *u != me) {
                if !invited.contains(&u) {
                    invited.push(u);
                }
            }
            if invited.is_empty() {
                return Err(BackendError::InvalidInput("users"));
            }
            if invited.len() + 1 > BASIC_GROUP_MAX_MEMBERS {
                return Err(BackendError::Forbidden("USERS_TOO_MUCH".into()));
            }
            if invited.iter().any(|u| !st.users.contains_key(u)) {
                return Err(BackendError::NotFound);
            }
            let (not_added, added): (Vec<UserId>, Vec<UserId>) = invited.into_iter().partition(|u| st.dir.no_groups.contains(u));
            if added.is_empty() {
                return Err(BackendError::Forbidden("USER_PRIVACY_RESTRICTED".into()));
            }
            let id = GroupId(st.dir.next_group);
            st.dir.next_group += 1;
            let members = u32::try_from(added.len() + 1).unwrap_or(u32::MAX);
            st.groups.insert(id, Group { id, kind: GroupKind::Basic, title: title.clone(), username: None, member_count: members, photo: None, is_forum: false });
            let peer = PeerRef::Group(id);
            let now = st.tick();
            st.dialogs.insert(peer, blank_dialog(peer, title, None, now));
            st.messages.insert(peer, Vec::new());
            (st.dialogs[&peer].clone(), NewGroup { group: id, not_added })
        };
        self.inner.emit(BackendEvent::DialogUpserted(d));
        Ok(r)
    }
}
