//! Búsqueda global de mensajes desde la caja del lateral (ADR-0014).
//!
//! - Al teclear se espera `GLOBAL_DEBOUNCE` sin cambios antes de preguntar al servidor; una consulta
//!   vacía (o solo espacios) no pregunta y vacía los resultados.
//! - Cada consulta lleva un `seq`: una respuesta de una consulta anterior se descarta.
//! - Se pagina con el cursor opaco del backend (`GLOBAL_PAGE` por página).
//! - FloodWait: se muestra el aviso con «Reintentar»; no hay reintento automático.
use std::time::{Duration, Instant};

use iced::Task;
use tc_core::*;

use crate::app::{App, Msg, error_text};

pub const GLOBAL_DEBOUNCE: Duration = Duration::from_millis(400);
pub const GLOBAL_TICK: Duration = Duration::from_millis(100);
pub const GLOBAL_PAGE: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GlobalState {
    /// Sin consulta.
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum GlobalMsg {
    /// Reloj de la espera.
    Tick(Instant),
    Results { seq: u64, append: bool, result: BackendResult<GlobalSearchPage> },
    /// Cargar la página siguiente.
    More,
    Retry,
}

#[derive(Debug, Default)]
pub struct GlobalSearch {
    seq: u64,
    due: Option<Instant>,
    /// Texto con el que se pidieron los resultados que se ven.
    pub term: String,
    pub hits: Vec<GlobalHit>,
    pub next: Option<GlobalCursor>,
    pub state: GlobalState,
    pub loading_more: bool,
}

impl GlobalSearch {
    pub fn debouncing(&self) -> bool {
        self.due.is_some()
    }
    pub fn seq(&self) -> u64 {
        self.seq
    }
    pub fn has_more(&self) -> bool {
        self.next.is_some() && !self.loading_more
    }
    fn reset(&mut self) {
        self.seq += 1;
        self.due = None;
        self.term.clear();
        self.hits.clear();
        self.next = None;
        self.state = GlobalState::Idle;
        self.loading_more = false;
    }
}

/// Texto del aviso de error de la búsqueda global.
pub fn global_error_text(e: &BackendError) -> String {
    match e {
        BackendError::Network => "Sin conexión: no se puede buscar ahora.".into(),
        BackendError::FloodWait(s) => format!("Telegram pide esperar {s} s antes de buscar de nuevo."),
        other => error_text(other),
    }
}

impl App {
    /// La caja del lateral cambió: reinicia la espera (o limpia si ya no hay nada que buscar).
    pub(crate) fn global_on_input(&mut self) {
        if self.search.trim().is_empty() {
            self.global.reset();
        } else {
            self.global.due = Some(Instant::now() + GLOBAL_DEBOUNCE);
        }
    }

    pub(crate) fn global_subscriptions(&self) -> Vec<iced::Subscription<Msg>> {
        if self.global.debouncing() { vec![iced::time::every(GLOBAL_TICK).map(|t| Msg::Global(GlobalMsg::Tick(t)))] } else { Vec::new() }
    }

    pub(crate) fn on_global(&mut self, m: GlobalMsg) -> Task<Msg> {
        match m {
            GlobalMsg::Tick(now) if self.global.due.is_some_and(|d| now >= d) => self.global_run(),
            GlobalMsg::Tick(_) => Task::none(),
            GlobalMsg::Retry => self.global_run(),
            GlobalMsg::More => self.global_more(),
            GlobalMsg::Results { seq, append, result } => self.on_global_results(seq, append, result),
        }
    }

    fn global_run(&mut self) -> Task<Msg> {
        self.global.reset();
        let text = self.search.trim().to_string();
        if text.is_empty() {
            return Task::none();
        }
        self.global.term = text.clone();
        self.global.state = GlobalState::Loading;
        let seq = self.global.seq;
        self.call(
            move |b| async move { b.search_global(GlobalSearchQuery::new(text, GLOBAL_PAGE)).await },
            move |result| Msg::Global(GlobalMsg::Results { seq, append: false, result }),
        )
    }

    fn global_more(&mut self) -> Task<Msg> {
        let Some(cursor) = self.global.next.clone().filter(|_| !self.global.loading_more) else { return Task::none() };
        self.global.loading_more = true;
        let (seq, text) = (self.global.seq, self.global.term.clone());
        self.call(
            move |b| async move { b.search_global(GlobalSearchQuery::new(text, GLOBAL_PAGE).after(cursor)).await },
            move |result| Msg::Global(GlobalMsg::Results { seq, append: true, result }),
        )
    }

    fn on_global_results(&mut self, seq: u64, append: bool, result: BackendResult<GlobalSearchPage>) -> Task<Msg> {
        if seq != self.global.seq {
            return Task::none();
        }
        let page = match result {
            Ok(p) => p,
            Err(e) => {
                let text = global_error_text(&e);
                if append {
                    self.global.loading_more = false;
                    self.toast(text, true);
                } else {
                    self.global.state = GlobalState::Failed(text);
                }
                return Task::none();
            }
        };
        self.global.state = GlobalState::Ready;
        self.global.loading_more = false;
        self.global.next = page.next;
        let mut tasks = Vec::new();
        for h in page.hits {
            let key = (h.message.peer, h.message.id);
            if self.global.hits.iter().any(|x| (x.message.peer, x.message.id) == key) {
                continue;
            }
            tasks.push(self.want_user(h.message.sender));
            tasks.push(match h.message.peer {
                PeerRef::User(u) => self.want_user(Some(u)),
                p => self.want_group(p),
            });
            self.global.hits.push(h);
        }
        Task::batch(tasks)
    }
}
