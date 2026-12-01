//! Carpetas de la cuenta (ADR-0015): pertenencia de un chat a una carpeta y etiquetas.
//!
//! El servidor da las reglas de cada carpeta, no sus chats: se evalúan sobre los diálogos cargados.
//! Un chat está en la carpeta si, por este orden: no está excluido a mano; está incluido a mano
//! (y entonces ignora «excluir silenciados/leídos/archivados»); o su tipo está marcado y pasa los
//! tres filtros de exclusión.
use tc_core::*;

use iced::Task;

use super::{App, Folder, Msg};

impl App {
    pub fn account_folder(&self, id: i32) -> Option<&ChatFolder> {
        self.account_folders.iter().find(|f| f.id == id)
    }

    /// Texto del raíl para `f`: los fijos tal cual; una carpeta sin título, «Carpeta».
    pub fn folder_label(&self, f: Folder) -> String {
        match f {
            Folder::Account(id) => match self.account_folder(id) {
                Some(c) if !c.title.trim().is_empty() => c.title.clone(),
                _ => "Carpeta".into(),
            },
            other => other.label().into(),
        }
    }

    pub fn in_account_folder(&self, d: &Dialog, f: &ChatFolder) -> bool {
        if f.exclude_peers.contains(&d.peer) {
            return false;
        }
        if f.include_peers.contains(&d.peer) || f.pinned_peers.contains(&d.peer) {
            return true;
        }
        let by_type = match d.peer {
            PeerRef::User(u) => match self.users.get(&u) {
                Some(u) if u.is_bot => f.include_bots,
                Some(u) if u.is_contact => f.include_contacts,
                _ => f.include_non_contacts,
            },
            PeerRef::Secret(_) => f.include_non_contacts || f.include_contacts,
            PeerRef::Group(_) if self.is_channel(d.peer) => f.include_broadcasts,
            PeerRef::Group(_) => f.include_groups,
        };
        by_type && !(f.exclude_muted && d.muted) && !(f.exclude_read && !self.chat_badge(d).unread()) && !(f.exclude_archived && d.archived)
    }

    /// En una carpeta de la cuenta, sus chats fijados salen arriba y en su orden (estable para el resto).
    pub(crate) fn sort_pinned_of_folder(&self, list: &mut [&Dialog]) {
        let Folder::Account(id) = self.folder else { return };
        let Some(f) = self.account_folder(id).filter(|f| !f.pinned_peers.is_empty()) else { return };
        list.sort_by_key(|d| f.pinned_peers.iter().position(|p| *p == d.peer).unwrap_or(usize::MAX));
    }

    /// Fijos y, a continuación, las carpetas de la cuenta (orden del raíl).
    pub fn rail_folders(&self) -> Vec<Folder> {
        Folder::ALL.into_iter().chain(self.account_folders.iter().map(|f| Folder::Account(f.id))).collect()
    }

    pub(crate) fn load_folders(&mut self) -> Task<Msg> {
        self.folders_requests += 1;
        self.call(|b| async move { b.folders().await }, Msg::FoldersLoaded)
    }

    /// Un error (sin red, servidor sin soporte) conserva lo que hay y no avisa: las carpetas son un extra.
    /// Con carpetas, se piden las fichas de los usuarios con chat que aún no se conocen: sin ellas no se
    /// sabe si son bots o contactos (el servidor las sirve de su caché si ya las trajo).
    pub(crate) fn on_folders_loaded(&mut self, r: BackendResult<Vec<ChatFolder>>) -> Task<Msg> {
        let Ok(list) = r else { return Task::none() };
        self.account_folders = list;
        if let Folder::Account(id) = self.folder
            && self.account_folder(id).is_none()
        {
            self.folder = Folder::All;
        }
        if self.account_folders.is_empty() {
            return Task::none();
        }
        let users: Vec<UserId> = self.dialogs.iter().filter_map(|d| if let PeerRef::User(u) = d.peer { Some(u) } else { None }).collect();
        Task::batch(users.into_iter().map(|u| self.want_user(Some(u))).collect::<Vec<_>>())
    }
}
