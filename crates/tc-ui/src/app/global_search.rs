//! Búsqueda global de mensajes desde la caja del lateral (ADR-0014).
//!
//! - Al teclear se espera `GLOBAL_DEBOUNCE` sin cambios antes de preguntar al servidor; una consulta
//!   vacía (o solo espacios) no pregunta y vacía los resultados.
//! - Cada consulta lleva un `seq`: una respuesta de una consulta anterior se descarta.
//! - Se pagina con el cursor opaco del backend (`GLOBAL_PAGE` por página).
//! - FloodWait: se muestra el aviso con «Reintentar»; no hay reintento automático.
use std::ops::Range;
use std::time::{Duration, Instant};

use iced::Task;
use tc_core::*;

use crate::app::{App, Msg, error_text};
use crate::conv::PAGE;

pub const GLOBAL_DEBOUNCE: Duration = Duration::from_millis(400);
pub const GLOBAL_TICK: Duration = Duration::from_millis(100);
pub const GLOBAL_PAGE: usize = 20;
/// Caracteres del fragmento de cada resultado.
pub const GLOBAL_SNIPPET: usize = 90;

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
    /// Abre el resultado `i` de la lista: el chat (o el tema) centrado en el mensaje.
    Open(usize),
    /// Scroll de la lista de resultados: al llegar abajo, pide la página siguiente.
    Scrolled(iced::widget::scrollable::Viewport),
    /// Ventana de historial alrededor de un resultado cuyo chat ya estaba abierto.
    Window { peer: PeerRef, target: MsgId, result: BackendResult<Vec<Message>> },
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
    /// La última página pedida falló: el scroll no la repite; se pide con «Reintentar».
    pub more_failed: bool,
    /// Último resultado abierto: su mensaje lleva la frase resaltada.
    pub opened: Option<(PeerRef, MsgId)>,
}

impl GlobalSearch {
    pub fn debouncing(&self) -> bool {
        self.due.is_some()
    }
    /// Resultados que se enseñan: mientras se espera la consulta nueva, los de la anterior no.
    pub fn visible_hits(&self) -> &[GlobalHit] {
        if self.debouncing() { &[] } else { &self.hits }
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
        self.more_failed = false;
        self.opened = None;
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
            GlobalMsg::Open(i) => self.global_open(i),
            GlobalMsg::Scrolled(v) => {
                self.list_from_top = v.absolute_offset().y;
                self.list_viewport = v.bounds().height;
                if self.search.trim().is_empty() || v.relative_offset().y < 0.85 { Task::none() } else { self.global_near_end() }
            }
            GlobalMsg::Window { peer, target, result } => self.on_global_window(peer, target, result),
        }
    }

    /// Frase a resaltar en el mensaje `id` de `peer` (el resultado recién abierto).
    pub fn global_highlight(&self, peer: PeerRef, id: MsgId) -> Option<&str> {
        (self.global.opened == Some((peer, id))).then_some(self.global.term.as_str())
    }

    fn global_open(&mut self, i: usize) -> Task<Msg> {
        let Some(h) = self.global.hits.get(i).cloned() else { return Task::none() };
        let (peer, id) = (h.message.peer, h.message.id);
        self.global.opened = Some((peer, id));
        self.global_scroll = None;
        let thread = match (peer, h.topic) {
            (PeerRef::Group(group), Some(topic)) if self.is_forum(peer) => Some(ThreadRef { group, topic }),
            _ => None,
        };
        let same_chat = self.conv.as_ref().is_some_and(|c| c.peer == peer) && (thread.is_none() || self.open_thread() == thread);
        if same_chat {
            // La conversación aún carga su primera página (de otro resultado): manda el último clic.
            if let Some(c) = self.conv.as_mut().filter(|c| c.loading) {
                c.reading.global_target = Some(id);
                return Task::none();
            }
            return self.global_jump_in_place(peer, id);
        }
        self.global_target = Some((peer, id));
        match thread {
            Some(th) => self.open_topic(th),
            None => self.open_chat_for_global(peer),
        }
    }

    fn open_chat_for_global(&mut self, peer: PeerRef) -> Task<Msg> {
        self.open(peer)
    }

    /// El chat ya está abierto: desplaza si el mensaje está en memoria; si no, pide su ventana.
    fn global_jump_in_place(&mut self, peer: PeerRef, id: MsgId) -> Task<Msg> {
        if self.conv.as_ref().is_some_and(|c| c.find(id).is_some()) {
            return self.find_scroll(id);
        }
        self.call(
            move |b| async move { b.history(peer, Anchor::Around(id), PAGE).await },
            move |result| Msg::Global(GlobalMsg::Window { peer, target: id, result }),
        )
    }

    fn on_global_window(&mut self, peer: PeerRef, target: MsgId, result: BackendResult<Vec<Message>>) -> Task<Msg> {
        if self.global.opened != Some((peer, target)) {
            return Task::none();
        }
        match result {
            Ok(page) if page.iter().any(|m| m.id == target) => self.replace_window(peer, target, page),
            Ok(_) => self.global_target_gone(peer, target),
            Err(e) => {
                self.toast(global_error_text(&e), true);
                Task::none()
            }
        }
    }

    /// Tras la primera página del chat abierto desde un resultado: coloca la vista en el mensaje.
    pub(crate) fn global_reach_target(&mut self) -> Task<Msg> {
        let Some((peer, id)) = self.conv.as_mut().and_then(|c| c.reading.global_target.take().map(|id| (c.peer, id))) else { return Task::none() };
        // Si la ventana de la primera página no lo trae (otro clic mientras cargaba), se pide la suya.
        self.global_jump_in_place(peer, id)
    }

    /// El mensaje ya no existe (borrado entre la búsqueda y la apertura).
    fn global_target_gone(&mut self, peer: PeerRef, id: MsgId) -> Task<Msg> {
        self.global.hits.retain(|h| (h.message.peer, h.message.id) != (peer, id));
        self.global.opened = None;
        self.toast("Ese mensaje ya no existe.".into(), false);
        Task::none()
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

    /// Se llegó al final de la lista: pide la página siguiente, salvo que la anterior haya fallado.
    pub(crate) fn global_near_end(&mut self) -> Task<Msg> {
        if self.global.more_failed { Task::none() } else { self.global_more() }
    }

    fn global_more(&mut self) -> Task<Msg> {
        self.global.more_failed = false;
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
                    self.global.more_failed = true;
                    self.toast(text, true);
                } else {
                    self.global.state = GlobalState::Failed(text);
                }
                return Task::none();
            }
        };
        self.global.state = GlobalState::Ready;
        self.global.loading_more = false;
        self.global.more_failed = false;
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

/// Fragmento de una línea del mensaje para la fila de resultados: ventana de `max_chars` que
/// empieza algo antes de la primera coincidencia (con «…» delante si se recortó) y los tramos
/// (en bytes del fragmento) que hay que resaltar.
pub fn snippet(text: &str, ranges: &[Range<usize>], max_chars: usize) -> (String, Vec<Range<usize>>) {
    const BEFORE: usize = 18;
    let flat: String = text.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
    let first_byte = ranges.first().map_or(0, |r| r.start.min(flat.len()));
    let first_char = flat[..first_byte].chars().count();
    // Solo se recorta por delante lo que no cabe: un texto corto se muestra entero.
    let skip = if flat.chars().count() <= max_chars { 0 } else { first_char.saturating_sub(BEFORE) };
    let start = flat.char_indices().nth(skip).map_or(flat.len(), |(i, _)| i);
    let body: String = flat[start..].chars().take(max_chars).collect();
    let prefix = if skip > 0 { "…" } else { "" };
    let shift = prefix.len();
    let marks = ranges
        .iter()
        .filter(|r| r.end > start && r.start < start + body.len())
        .map(|r| (r.start.max(start) - start + shift)..(r.end.min(start + body.len()) - start + shift))
        .collect();
    (format!("{prefix}{body}"), marks)
}

/// Ajusta el fragmento a `avail` px (una línea, con `style`): si no cabe, empieza algo antes de la
/// primera coincidencia —para que se vea entera— y termina en «…». Los tramos van en bytes del
/// resultado y solo incluyen lo que queda a la vista.
pub fn fit_snippet(body: &str, marks: &[Range<usize>], avail: f32, style: tc_theme::TextStyle) -> (String, Vec<Range<usize>>) {
    use crate::measure::{ellipsize_to, text_width};
    if text_width(body, style) <= avail {
        return (body.to_string(), marks.to_vec());
    }
    let first_end = marks.first().map_or(0, |r| r.end.min(body.len()));
    // Más pronto posible sin perder la coincidencia: solo se quita por delante lo que hace falta
    // para que la primera coincidencia quepa con algo de margen por detrás.
    let starts: Vec<usize> = body.char_indices().map(|(i, _)| i).filter(|i| *i <= first_end).collect();
    let fits = |at: usize| {
        let lead = if at == 0 { "" } else { "…" };
        text_width(&format!("{lead}{}", &body[at..first_end]), style) <= avail * 0.85
    };
    // 1.º quitar por delante lo mínimo para que quepa todo el resto (sin elipsis final): el ancho
    // baja al aumentar el inicio, así que sirve la búsqueda binaria.
    let whole = |at: usize| text_width(&format!("{}{}", if at == 0 { "" } else { "…" }, &body[at..]), style) <= avail;
    let start = if starts.last().is_some_and(|i| whole(*i)) {
        let (mut lo, mut hi) = (0, starts.len() - 1);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if whole(starts[mid]) { hi = mid } else { lo = mid + 1 }
        }
        starts[lo]
    } else {
        // 2.º no cabe aunque se quite hasta la coincidencia: coincidencia a la vista y elipsis final.
        starts.iter().copied().find(|i| fits(*i)).unwrap_or(first_end)
    };
    let lead = if start == 0 { "" } else { "…" };
    let out = ellipsize_to(&format!("{lead}{}", &body[start..]), style, avail);
    let kept = if out.ends_with('…') { out.len() - '…'.len_utf8() } else { out.len() };
    let shift = lead.len();
    let marks = marks
        .iter()
        .filter(|r| r.end > start)
        .map(|r| (r.start.max(start) - start + shift)..(r.end - start + shift).min(kept))
        .filter(|r| r.start < r.end)
        .collect();
    (out, marks)
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn snippet_keeps_short_text_whole() {
        let (s, r) = snippet("la reserva del hotel", &[3..10], 80);
        assert_eq!((s.as_str(), r), ("la reserva del hotel", vec![3..10]));
    }

    #[test]
    fn snippet_does_not_cut_a_short_text_with_a_late_match() {
        let text = "¿Quedamos el sábado para ir al mercadillo?";
        let at = text.find("mercadillo").unwrap();
        let (s, r) = snippet(text, &[at..at + 10], 90);
        assert!(!s.starts_with('…'));
        assert_eq!(&s[r[0].clone()], "mercadillo");
    }

    #[test]
    fn snippet_centres_a_late_match_with_ellipsis() {
        let text = format!("{} la reserva del hotel de Roma", "palabra ".repeat(30));
        let at = text.find("reserva").unwrap();
        let (s, r) = snippet(&text, &[at..at + 7], 60);
        assert!(s.starts_with('…'));
        assert_eq!(&s[r[0].clone()], "reserva", "el tramo sigue señalando la coincidencia");
        assert!(s.chars().count() <= 61);
    }

    #[test]
    fn snippet_flattens_newlines_and_is_char_safe() {
        let (s, r) = snippet("línea uno\nniño mañana ñandú", &[11..16], 80);
        assert!(!s.contains('\n'));
        assert_eq!(&s[r[0].clone()], "niño");
    }

    #[test]
    fn fit_snippet_keeps_the_match_visible_and_adds_ellipsis() {
        use crate::measure::text_width;
        let style = tc_theme::tokens::text::META;
        let text = "Porque si es así los morados o azules de todo el mundo son siempre mucho más bonitos que los de verdad";
        let at = text.find("azules").unwrap();
        let avail = 230.0;
        let (s, r) = fit_snippet(text, &[at..at + 6], avail, style);
        assert!(text_width(&s, style) <= avail + 0.5, "cabe en el ancho: {s}");
        assert!(s.ends_with('…'), "se corta con elipsis: {s}");
        assert_eq!(&s[r[0].clone()], "azules", "la coincidencia se ve entera");
        // Una coincidencia lejos del principio hace empezar con «…».
        let late = text.find("verdad").unwrap();
        let (s2, r2) = fit_snippet(text, &[late..late + 6], avail, style);
        assert!(s2.starts_with('…'), "{s2}");
        assert_eq!(&s2[r2[0].clone()], "verdad");
        // Un texto que casi cabe pierde lo mínimo por delante y no lleva elipsis final.
        let near = "¿Quedamos el sábado para ir al mercadillo del barrio?";
        let m = near.find("mercadillo").unwrap();
        let (s3, r3) = fit_snippet(near, &[m..m + 10], text_width(near, style) - 20.0, style);
        assert!(s3.starts_with('…') && !s3.ends_with('…'), "{s3}");
        assert_eq!(&s3[r3[0].clone()], "mercadillo");
        // Lo que cabe no se toca.
        assert_eq!(fit_snippet("corto", &[0..2], avail, style), ("corto".to_string(), vec![0..2]));
    }
}
