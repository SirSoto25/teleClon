//! «Nuevo chat» (S36): diálogo con dos pestañas.
//!
//! - **Mensaje**: buscador de contactos (sin acentos ni mayúsculas, también por `@usuario`). Elegir
//!   a alguien abre su conversación privada sin enviar nada. Lo que parezca un `@usuario`, un enlace
//!   `t.me/…` o un teléfono se puede buscar fuera de los contactos (`ProfileApi::resolve_username`),
//!   solo al pedirlo (fila «Buscar … en Telegram» o Enter): nada sale a la red mientras se teclea.
//! - **Grupo**: nombre + uno o más contactos (o el encontrado por `@`) → `DialogsApi::create_group`;
//!   al terminar se abre el grupo. Quien no se deja añadir se avisa con un toast.
//!
//! Vista en `view/new_chat.rs`.

use iced::Task;
use iced::widget::{Id, operation};
use tc_core::*;

use crate::app::{App, Msg, Overlay, error_text};
use crate::format;

/// Id del buscador del diálogo (recibe el foco al abrirlo).
pub const FILTER_ID: &str = "new-chat-filter";
/// Id del campo del nombre del grupo.
pub const TITLE_ID: &str = "new-chat-title";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NewChatTab {
    #[default]
    Message,
    Group,
}

/// Estado de la búsqueda en la red de lo escrito.
#[derive(Clone, Debug, PartialEq)]
pub enum Remote {
    Searching,
    Found(UserId),
    /// Nadie con ese usuario o número.
    Missing,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct NewChat {
    pub tab: NewChatTab,
    pub query: String,
    /// Búsqueda en la red: la consulta (tal cual se escribió) y su estado.
    pub remote: Option<(String, Remote)>,
    /// Nombre del grupo.
    pub title: String,
    /// Elegidos para el grupo, en el orden en que se marcaron.
    pub selected: Vec<UserId>,
    /// Creando el grupo.
    pub busy: bool,
    /// Error del grupo (validación o de la red), ya en español.
    pub error: Option<String>,
}

impl NewChat {
    /// Resultado de la búsqueda en la red si corresponde a lo que hay escrito ahora.
    pub fn remote_now(&self) -> Option<&Remote> {
        self.remote.as_ref().filter(|(q, _)| q.trim() == self.query.trim()).map(|(_, r)| r)
    }

    /// ¿Lo escrito se puede buscar en la red?
    pub fn lookup(&self) -> Option<Lookup> {
        parse_lookup(&self.query)
    }
}

#[derive(Debug, Clone)]
pub enum NewChatMsg {
    /// Abrir el diálogo (botón junto al buscador de la lista).
    Open,
    Tab(NewChatTab),
    Query(String),
    /// Buscar lo escrito en la red (`@usuario`, `t.me/…` o teléfono).
    Lookup,
    Resolved { query: String, result: BackendResult<Option<User>> },
    /// Mensaje: abrir su chat. Grupo: marcar o desmarcar.
    Pick(UserId),
    Title(String),
    Create,
    Created(BackendResult<NewGroup>),
    /// Enter en el diálogo.
    Submit,
}

/// Texto para un error al crear el grupo.
pub fn group_error_text(e: &BackendError) -> String {
    match e {
        BackendError::InvalidInput("title") => "Escribe un nombre para el grupo.".into(),
        BackendError::InvalidInput("users") => "Elige al menos a una persona.".into(),
        BackendError::Forbidden(r) => match r.as_str() {
            "USER_PRIVACY_RESTRICTED" => "Su privacidad no permite añadir a estas personas a un grupo. Elige a otras.".into(),
            "USERS_TOO_MUCH" => format!("Un grupo básico admite como mucho {BASIC_GROUP_MAX_MEMBERS} miembros, contándote a ti."),
            "USER_NOT_MUTUAL_CONTACT" => "Solo puedes añadir a quien también te tenga entre sus contactos.".into(),
            "PEER_FLOOD" | "USER_RESTRICTED" => "Telegram ha limitado tu cuenta por ahora: no puedes crear grupos.".into(),
            "USER_BOT" | "BOT_GROUPS_BLOCKED" => "Ese bot no se puede añadir a grupos.".into(),
            "USER_KICKED" => "Alguien de la lista fue expulsado y no puede volver a entrar.".into(),
            UNSUPPORTED => "Esta conexión no permite crear grupos.".into(),
            _ => error_text(e),
        },
        _ => error_text(e),
    }
}

/// Texto para un error al buscar fuera de los contactos.
pub fn lookup_error_text(e: &BackendError) -> String {
    match e {
        BackendError::Forbidden(r) if r == UNSUPPORTED => "Esta conexión no permite buscar fuera de tus contactos.".into(),
        BackendError::Network => "Sin conexión: no se puede buscar ahora.".into(),
        _ => error_text(e),
    }
}

impl App {
    pub(crate) fn new_chat(&self) -> Option<&NewChat> {
        match &self.overlay {
            Some(Overlay::NewChat(n)) => Some(n),
            _ => None,
        }
    }

    fn new_chat_mut(&mut self) -> Option<&mut NewChat> {
        match &mut self.overlay {
            Some(Overlay::NewChat(n)) => Some(n),
            _ => None,
        }
    }

    /// Contactos que coinciden con `query` (nombre o `@usuario`, sin acentos ni mayúsculas), por nombre.
    pub fn new_chat_candidates(&self, query: &str) -> Vec<&User> {
        let q = format::fold(query.trim());
        let handle = q.trim_start_matches('@');
        let me = self.me_id();
        let mut v: Vec<&User> = self
            .users
            .values()
            .filter(|u| u.is_contact && Some(u.id) != me)
            .filter(|u| format::matches(&u.display_name(), &q) || u.username.as_deref().is_some_and(|n| !handle.is_empty() && format::fold(n).contains(handle)))
            .collect();
        v.sort_by_key(|u| format::fold(&u.display_name()));
        v
    }

    /// Usuario encontrado en la red para lo escrito ahora, si no está ya entre los candidatos.
    pub fn new_chat_found(&self) -> Option<&User> {
        let n = self.new_chat()?;
        let Some(Remote::Found(id)) = n.remote_now() else { return None };
        self.users.get(id)
    }

    pub(crate) fn on_new_chat(&mut self, m: NewChatMsg) -> Task<Msg> {
        match m {
            NewChatMsg::Open => {
                self.chat_actions.menu = None;
                self.overlay = Some(Overlay::NewChat(Box::default()));
                self.open_overlay_anim();
                operation::focus(Id::new(FILTER_ID))
            }
            NewChatMsg::Tab(tab) => {
                let Some(n) = self.new_chat_mut() else { return Task::none() };
                n.tab = tab;
                n.error = None;
                operation::focus(Id::new(if tab == NewChatTab::Group { TITLE_ID } else { FILTER_ID }))
            }
            NewChatMsg::Query(q) => {
                if let Some(n) = self.new_chat_mut() {
                    n.query = q;
                }
                Task::none()
            }
            NewChatMsg::Lookup => self.new_chat_lookup(),
            NewChatMsg::Resolved { query, result } => {
                let Some(n) = self.new_chat() else { return Task::none() };
                // Respuesta de una consulta anterior: se descarta.
                if !matches!(&n.remote, Some((q, Remote::Searching)) if *q == query) {
                    return Task::none();
                }
                let state = match result {
                    Ok(Some(u)) => {
                        let id = u.id;
                        self.users.insert(id, u);
                        Remote::Found(id)
                    }
                    Ok(None) => Remote::Missing,
                    Err(e) => Remote::Failed(lookup_error_text(&e)),
                };
                if let Some(n) = self.new_chat_mut() {
                    n.remote = Some((query, state));
                }
                Task::none()
            }
            NewChatMsg::Pick(id) => self.new_chat_pick(id),
            NewChatMsg::Title(t) => {
                if let Some(n) = self.new_chat_mut() {
                    n.title = t.chars().take(GROUP_TITLE_MAX_CHARS).collect();
                    n.error = None;
                }
                Task::none()
            }
            NewChatMsg::Create => self.new_chat_create(),
            NewChatMsg::Created(r) => self.new_chat_created(r),
            NewChatMsg::Submit => self.new_chat_submit(),
        }
    }

    fn new_chat_lookup(&mut self) -> Task<Msg> {
        let Some(n) = self.new_chat() else { return Task::none() };
        if n.lookup().is_none() || matches!(n.remote_now(), Some(Remote::Searching)) {
            return Task::none();
        }
        let query = n.query.trim().to_string();
        if let Some(n) = self.new_chat_mut() {
            n.remote = Some((query.clone(), Remote::Searching));
        }
        self.call(
            {
                let query = query.clone();
                move |b| async move { b.resolve_username(&query).await }
            },
            move |result| Msg::NewChat(NewChatMsg::Resolved { query, result }),
        )
    }

    fn new_chat_pick(&mut self, id: UserId) -> Task<Msg> {
        let Some(n) = self.new_chat_mut() else { return Task::none() };
        match n.tab {
            NewChatTab::Message => {
                self.overlay = None;
                self.update(Msg::Open(PeerRef::User(id)))
            }
            NewChatTab::Group => {
                n.error = None;
                if let Some(i) = n.selected.iter().position(|u| *u == id) {
                    n.selected.remove(i);
                } else if n.selected.len() + 1 >= BASIC_GROUP_MAX_MEMBERS {
                    n.error = Some(group_error_text(&BackendError::Forbidden("USERS_TOO_MUCH".into())));
                } else {
                    n.selected.push(id);
                }
                Task::none()
            }
        }
    }

    fn new_chat_create(&mut self) -> Task<Msg> {
        let Some(n) = self.new_chat_mut() else { return Task::none() };
        if n.busy || n.tab != NewChatTab::Group {
            return Task::none();
        }
        let title = n.title.trim().to_string();
        let problem = if n.selected.is_empty() {
            Some(BackendError::InvalidInput("users"))
        } else if title.is_empty() {
            Some(BackendError::InvalidInput("title"))
        } else {
            None
        };
        if let Some(e) = problem {
            n.error = Some(group_error_text(&e));
            return Task::none();
        }
        n.busy = true;
        n.error = None;
        let users = n.selected.clone();
        self.call(move |b| async move { b.create_group(title, users).await }, |r| Msg::NewChat(NewChatMsg::Created(r)))
    }

    fn new_chat_created(&mut self, r: BackendResult<NewGroup>) -> Task<Msg> {
        match r {
            Ok(g) => {
                let (title, members) = match self.new_chat() {
                    Some(n) => (n.title.trim().to_string(), n.selected.len() - g.not_added.len().min(n.selected.len())),
                    None => (String::new(), 0),
                };
                if self.new_chat().is_some() {
                    self.overlay = None;
                }
                // Datos del grupo ya conocidos (la fila llega con `DialogUpserted`).
                self.groups.entry(g.group).or_insert(Group {
                    id: g.group,
                    kind: GroupKind::Basic,
                    title,
                    username: None,
                    member_count: u32::try_from(members + 1).unwrap_or(u32::MAX),
                    photo: None,
                    is_forum: false,
                });
                if !g.not_added.is_empty() {
                    let names: Vec<String> = g.not_added.iter().map(|u| self.user_name(*u)).collect();
                    self.toast(format!("Grupo creado. No se pudo añadir a {}: su privacidad no lo permite.", names.join(", ")), true);
                }
                self.update(Msg::Open(PeerRef::Group(g.group)))
            }
            Err(e) => {
                if let Some(n) = self.new_chat_mut() {
                    n.busy = false;
                    n.error = Some(group_error_text(&e));
                }
                Task::none()
            }
        }
    }

    /// Enter: en «Mensaje», abre lo encontrado o el único contacto que coincide, o busca en la red;
    /// en «Grupo», crea el grupo.
    fn new_chat_submit(&mut self) -> Task<Msg> {
        let Some(n) = self.new_chat() else { return Task::none() };
        if n.tab == NewChatTab::Group {
            return self.new_chat_create();
        }
        if let Some(u) = self.new_chat_found() {
            return self.new_chat_pick(u.id);
        }
        let only = match self.new_chat_candidates(&n.query).as_slice() {
            [u] => Some(u.id),
            _ => None,
        };
        match only {
            Some(id) => self.new_chat_pick(id),
            None => self.new_chat_lookup(),
        }
    }
}
