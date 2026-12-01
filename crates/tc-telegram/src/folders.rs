//! Carpetas de la cuenta (filtros de diálogos): `messages.getDialogFilters` sobre TL en crudo.
//!
//! - Se ignora el filtro por defecto («Todos los chats»); una carpeta compartida (`chatlist`) se lee
//!   como carpeta con solo chats incluidos y fijados.
//! - Un peer que no se puede convertir (vacío, sin soporte) se omite.
//! - Tiempo real: `updateDialogFilter`, `updateDialogFilterOrder` y `updateDialogFilters` dan un
//!   único `FoldersChanged` por lote (la UI vuelve a pedir la lista).
//!
//! Sin probar contra los servidores reales (solo con el transporte falso de las pruebas).
use grammers_tl_types as tl;
use tc_core::*;

use crate::GrammersBackend;
use crate::ids::{channel_group, chat_group};

fn peer_of(p: &tl::enums::InputPeer, me: Option<UserId>) -> Option<PeerRef> {
    use tl::enums::InputPeer as I;
    match p {
        I::PeerSelf => me.map(PeerRef::User),
        I::User(u) => Some(PeerRef::User(UserId(u.user_id))),
        I::Chat(c) => Some(PeerRef::Group(chat_group(c.chat_id))),
        I::Channel(c) => Some(PeerRef::Group(channel_group(c.channel_id))),
        _ => None,
    }
}

fn peers(v: &[tl::enums::InputPeer], me: Option<UserId>) -> Vec<PeerRef> {
    v.iter().filter_map(|p| peer_of(p, me)).collect()
}

fn title_of(t: &tl::enums::TextWithEntities) -> String {
    let tl::enums::TextWithEntities::Entities(t) = t;
    t.text.clone()
}

pub(crate) fn folder_from_tl(f: &tl::enums::DialogFilter, me: Option<UserId>) -> Option<ChatFolder> {
    use tl::enums::DialogFilter as F;
    match f {
        F::Default => None,
        F::Filter(f) => Some(ChatFolder {
            id: f.id,
            title: title_of(&f.title),
            emoticon: f.emoticon.clone(),
            include_contacts: f.contacts,
            include_non_contacts: f.non_contacts,
            include_groups: f.groups,
            include_broadcasts: f.broadcasts,
            include_bots: f.bots,
            exclude_muted: f.exclude_muted,
            exclude_read: f.exclude_read,
            exclude_archived: f.exclude_archived,
            include_peers: peers(&f.include_peers, me),
            exclude_peers: peers(&f.exclude_peers, me),
            pinned_peers: peers(&f.pinned_peers, me),
        }),
        F::Chatlist(f) => Some(ChatFolder {
            id: f.id,
            title: title_of(&f.title),
            emoticon: f.emoticon.clone(),
            include_peers: peers(&f.include_peers, me),
            pinned_peers: peers(&f.pinned_peers, me),
            ..ChatFolder::default()
        }),
    }
}

impl GrammersBackend {
    pub(crate) async fn folders_impl(&self) -> BackendResult<Vec<ChatFolder>> {
        let tl::enums::messages::DialogFilters::Filters(r) = self.inner.rpc(&tl::functions::messages::GetDialogFilters {}).await?;
        let me = self.inner.me();
        Ok(r.filters.iter().filter_map(|f| folder_from_tl(f, me)).collect())
    }
}
