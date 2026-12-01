//! Carpetas de chats de la cuenta (filtros de Telegram): reglas de pertenencia, sin la lista de
//! chats —el servidor no la da—; la UI la evalúa sobre los diálogos cargados.
use crate::ids::PeerRef;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatFolder {
    pub id: i32,
    pub title: String,
    pub emoticon: Option<String>,
    pub include_contacts: bool,
    pub include_non_contacts: bool,
    pub include_groups: bool,
    pub include_broadcasts: bool,
    pub include_bots: bool,
    pub exclude_muted: bool,
    pub exclude_read: bool,
    pub exclude_archived: bool,
    pub include_peers: Vec<PeerRef>,
    pub exclude_peers: Vec<PeerRef>,
    pub pinned_peers: Vec<PeerRef>,
}
