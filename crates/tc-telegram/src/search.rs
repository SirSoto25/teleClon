//! Búsqueda dentro de un chat o tema (ADR-0012) con `messages.search`.
//!
//! - Filtros: `InputMessagesFilter{Empty,Photos,Video,Document,Url,Voice}` según [`SearchFilter`].
//! - Tema de foro: `top_msg_id` = id del tema (su mensaje superior).
//! - Paginación: `offset_id` = «mensajes con id menor»; sale de nuevo a viejo, como pide el contrato.
//! - Los usuarios y chats de la respuesta se ingieren y los mensajes se convierten con la misma
//!   caché que el historial. Los chats secretos no se buscan en el servidor (no soportado).
//!
//! Sin probar contra los servidores reales (solo con el transporte falso de las pruebas).
use async_trait::async_trait;
use grammers_tl_types as tl;
use tc_core::*;

use crate::GrammersBackend;
use crate::backend::MessagesApiSearch;

pub(crate) fn filter_to_tl(f: SearchFilter) -> tl::enums::MessagesFilter {
    match f {
        SearchFilter::All => tl::types::InputMessagesFilterEmpty {}.into(),
        SearchFilter::Photos => tl::types::InputMessagesFilterPhotos {}.into(),
        SearchFilter::Videos => tl::types::InputMessagesFilterVideo {}.into(),
        SearchFilter::Files => tl::types::InputMessagesFilterDocument {}.into(),
        SearchFilter::Links => tl::types::InputMessagesFilterUrl {}.into(),
        SearchFilter::Voice => tl::types::InputMessagesFilterVoice {}.into(),
    }
}

/// Total que declara el servidor (`count` de las páginas parciales).
fn total_of(r: &tl::enums::messages::Messages) -> Option<u32> {
    let n = match r {
        tl::enums::messages::Messages::Messages(m) => m.messages.len() as i64,
        tl::enums::messages::Messages::Slice(m) => i64::from(m.count),
        tl::enums::messages::Messages::ChannelMessages(m) => i64::from(m.count),
        tl::enums::messages::Messages::NotModified(_) => return None,
    };
    u32::try_from(n).ok()
}

#[async_trait]
impl MessagesApiSearch for GrammersBackend {
    async fn search_with(&self, peer: PeerRef, top: Option<MsgId>, query: SearchQuery) -> BackendResult<SearchPage> {
        if matches!(peer, PeerRef::Secret(_)) {
            return Err(unsupported());
        }
        if query.limit == 0 || query.is_empty() {
            return Ok(SearchPage::default());
        }
        let input = self.inner.input_peer(peer)?;
        let lim = query.limit.clamp(1, 100) as i32;
        let r = self
            .inner
            .rpc(&tl::functions::messages::Search {
                peer: input,
                q: query.text.clone(),
                from_id: None,
                saved_peer_id: None,
                saved_reaction: None,
                top_msg_id: top.map(|t| t.0),
                filter: filter_to_tl(query.filter),
                min_date: 0,
                max_date: 0,
                offset_id: query.offset.map_or(0, |o| o.0),
                add_offset: 0,
                limit: lim,
                max_id: 0,
                min_id: 0,
                hash: 0,
            })
            .await?;
        let total = total_of(&r);
        let (msgs, users, chats) = crate::backend::messages_of(r);
        self.inner.ingest(&users, &chats);
        let raw = msgs.len();
        let mut c = self.inner.cache();
        let mut hits: Vec<Message> = msgs.iter().filter_map(|m| c.message(m)).filter(|m| m.peer == peer).collect();
        hits.sort_by_key(|m| std::cmp::Reverse(m.id));
        hits.dedup_by_key(|m| m.id);
        // Más resultados si la página vino llena (y, si se conoce el total, aún queda por ver).
        let next = (raw >= lim as usize).then(|| hits.last().map(|m| m.id)).flatten();
        Ok(SearchPage { hits, total, next })
    }
}

/// Cursor de la búsqueda global: `fecha|tipo|id del chat|id del mensaje` del último resultado.
/// `tipo`: `u` usuario, `g` grupo. Los chats secretos no se buscan y no aparecen.
pub(crate) fn encode_cursor(rate: i32, peer: PeerRef, msg: MsgId) -> Option<GlobalCursor> {
    let (kind, id) = match peer {
        PeerRef::User(u) => ('u', u.0),
        PeerRef::Group(g) => ('g', g.0),
        PeerRef::Secret(_) => return None,
    };
    Some(GlobalCursor(format!("{rate}|{kind}|{id}|{}", msg.0)))
}

pub(crate) fn decode_cursor(c: &GlobalCursor) -> Option<(i32, PeerRef, MsgId)> {
    let mut it = c.0.split('|');
    let rate = it.next()?.parse().ok()?;
    let kind = it.next()?;
    let id: i64 = it.next()?.parse().ok()?;
    let msg = MsgId(it.next()?.parse().ok()?);
    let peer = match kind {
        "u" => PeerRef::User(UserId(id)),
        "g" => PeerRef::Group(GroupId(id)),
        _ => return None,
    };
    Some((rate, peer, msg))
}

impl GrammersBackend {
    /// `messages.searchGlobal` (ADR-0014): sin filtro, de más reciente a más antiguo.
    pub(crate) async fn search_global_impl(&self, query: GlobalSearchQuery) -> BackendResult<GlobalSearchPage> {
        if query.limit == 0 || query.is_empty() {
            return Ok(GlobalSearchPage::default());
        }
        let lim = query.limit.clamp(1, 100) as i32;
        let (offset_rate, offset_peer, offset_id) = match query.cursor.as_ref().map(decode_cursor) {
            Some(Some((rate, peer, msg))) => (rate, self.inner.input_peer(peer)?, msg.0),
            Some(None) => return Err(BackendError::InvalidInput("cursor")),
            None => (0, tl::enums::InputPeer::Empty, 0),
        };
        let r = self
            .inner
            .rpc(&tl::functions::messages::SearchGlobal {
                broadcasts_only: false,
                groups_only: false,
                users_only: false,
                folder_id: None,
                community: None,
                q: query.text.clone(),
                filter: filter_to_tl(SearchFilter::All),
                min_date: 0,
                max_date: 0,
                offset_rate,
                offset_peer,
                offset_id,
                limit: lim,
            })
            .await?;
        let next_rate = match &r {
            tl::enums::messages::Messages::Slice(m) => m.next_rate,
            _ => None,
        };
        let (msgs, users, chats) = crate::backend::messages_of(r);
        self.inner.ingest(&users, &chats);
        let raw = msgs.len();
        let mut c = self.inner.cache();
        let mut hits: Vec<GlobalHit> = msgs
            .iter()
            .filter_map(|m| {
                let message = c.message(m)?;
                let topic = match message.peer {
                    PeerRef::Group(g) if crate::forum::is_forum(&c, g) => Some(crate::forum::topic_of(m)),
                    _ => None,
                };
                (!matches!(message.peer, PeerRef::Secret(_))).then_some(GlobalHit { message, topic })
            })
            .collect();
        hits.dedup_by_key(|h| (h.message.peer, h.message.id));
        let last = hits.last().map(|h| (h.message.peer, h.message.id, h.message.date.0));
        let next = match last {
            Some((peer, id, date)) if raw >= lim as usize => encode_cursor(next_rate.unwrap_or(date as i32), peer, id),
            _ => None,
        };
        Ok(GlobalSearchPage { hits, next })
    }
}
