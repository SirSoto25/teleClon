//! Crear chats nuevos (S36) con funciones TL en crudo:
//!
//! | operación | TL |
//! | --- | --- |
//! | buscar `@usuario` / enlace `t.me` | `contacts.resolveUsername` |
//! | buscar por teléfono | `contacts.resolvePhone` |
//! | crear grupo básico | `messages.createChat` (`messages.invitedUsers` con `missing_invitees`) |
//!
//! El chat privado no necesita llamada propia: basta con tener el usuario (y su `access_hash`) en
//! caché, cosa que hacen `contacts.getContacts` y `resolveUsername`; la conversación nace con el
//! primer mensaje.
use grammers_tl_types as tl;
use tc_core::*;

use crate::events::flatten_updates;
use crate::ids::{chat_group, peer_from_tl};
use crate::{Inner, now_secs};

impl Inner {
    pub(crate) async fn act_resolve(&self, query: &str) -> BackendResult<Option<User>> {
        let res = match parse_lookup(query) {
            None => return Ok(None),
            Some(Lookup::Username(username)) => self.rpc(&tl::functions::contacts::ResolveUsername { username, referer: None }).await,
            Some(Lookup::Phone(phone)) => self.rpc(&tl::functions::contacts::ResolvePhone { phone }).await,
        };
        let tl::enums::contacts::ResolvedPeer::Peer(r) = match res {
            Ok(r) => r,
            // Nadie con ese nombre o número (o mal formado para la red): no es un fallo.
            Err(BackendError::NotFound | BackendError::InvalidInput("phone")) => return Ok(None),
            Err(e) => return Err(e),
        };
        self.ingest(&r.users, &r.chats);
        match peer_from_tl(&r.peer) {
            PeerRef::User(u) if Some(u) != self.me() => Ok(self.cache().peers.users.get(&u).cloned()),
            // Uno mismo, un canal o un grupo público: aquí solo se buscan personas.
            _ => Ok(None),
        }
    }

    pub(crate) async fn act_create_group(&self, title: String, users: Vec<UserId>) -> BackendResult<NewGroup> {
        let title: String = title.trim().chars().take(GROUP_TITLE_MAX_CHARS).collect();
        if title.is_empty() {
            return Err(BackendError::InvalidInput("title"));
        }
        let me = self.me();
        let mut invited: Vec<UserId> = Vec::new();
        for u in users.into_iter().filter(|u| Some(*u) != me) {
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
        let inputs = {
            let c = self.cache();
            invited.iter().map(|u| c.peers.input_user(*u, c.me, &self.net.session)).collect::<BackendResult<Vec<_>>>()?
        };
        let tl::enums::messages::InvitedUsers::Users(r) = self.rpc(&tl::functions::messages::CreateChat { users: inputs, title, ttl_period: None }).await?;
        let not_added = r
            .missing_invitees
            .iter()
            .map(|m| {
                let tl::enums::MissingInvitee::Invitee(m) = m;
                UserId(m.user_id)
            })
            .collect();
        let (ups, users, chats, _) = flatten_updates(r.updates);
        let group = chats
            .iter()
            .find_map(|c| match c {
                tl::enums::Chat::Chat(c) => Some(chat_group(c.id)),
                _ => None,
            })
            .ok_or(BackendError::Internal)?;
        let peer = PeerRef::Group(group);
        let applied = self.apply_response(ups, users, chats);
        let announced = applied.events.iter().any(|e| matches!(e, BackendEvent::DialogUpserted(d) if d.peer == peer));
        self.emit_all(applied.events);
        if !announced {
            // Sin mensaje de servicio en la respuesta: fila mínima para que el grupo salga en la lista.
            let d = {
                let mut c = self.cache();
                let stub = crate::convert::dialog_stub(peer, &c.ctx(now_secs()));
                c.dialogs.entry(peer).or_insert(stub).clone()
            };
            self.emit(BackendEvent::DialogUpserted(d));
        }
        Ok(NewGroup { group, not_added })
    }
}
