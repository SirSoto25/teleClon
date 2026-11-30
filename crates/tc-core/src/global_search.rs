//! Búsqueda global de mensajes (ADR-0014): una frase en todos los chats de la cuenta.
//!
//! Telegram pagina esta búsqueda con `offset_rate` + `offset_peer` + `offset_id`, no con un id de
//! mensaje: por eso el cursor es **opaco** (cada backend decide qué guarda) y la UI solo lo devuelve.
//! Orden: del más reciente al más antiguo.
use crate::ids::MsgId;
use crate::model::Message;

/// Posición de la página siguiente; solo la interpreta el backend que la emitió.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalCursor(pub String);

/// Qué buscar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalSearchQuery {
    pub text: String,
    /// `None` = primera página.
    pub cursor: Option<GlobalCursor>,
    pub limit: usize,
}

impl GlobalSearchQuery {
    pub fn new(text: impl Into<String>, limit: usize) -> Self {
        Self { text: text.into(), cursor: None, limit }
    }
    pub fn after(mut self, cursor: GlobalCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }
    /// ¿Nada que buscar? (vacío o solo espacios).
    pub fn is_empty(&self) -> bool {
        self.text.split_whitespace().next().is_none()
    }
}

/// Un resultado: el mensaje (ya lleva su `peer`) y, en un foro, el tema al que pertenece.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalHit {
    pub message: Message,
    pub topic: Option<MsgId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GlobalSearchPage {
    pub hits: Vec<GlobalHit>,
    /// Cursor de la página siguiente; `None` si no hay más.
    pub next: Option<GlobalCursor>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_global_query_rules() {
        assert!(GlobalSearchQuery::new("  ", 20).is_empty());
        assert!(GlobalSearchQuery::new("", 20).is_empty());
        assert!(!GlobalSearchQuery::new("hola", 20).is_empty());
        let q = GlobalSearchQuery::new("hola", 20).after(GlobalCursor("7".into()));
        assert_eq!(q.cursor, Some(GlobalCursor("7".into())));
    }
}
