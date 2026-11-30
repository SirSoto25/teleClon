//! Búsqueda global (ADR-0014) contra el mock: espera al teclear, consulta vacía, respuestas
//! obsoletas, paginación sin repetidos, FloodWait y chats desconocidos. Las `Task` no se ejecutan:
//! la prueba entrega los resultados como lo haría iced.
use std::sync::Arc;
use std::time::{Duration, Instant};

use tc_core::*;
use tc_mock::{MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::global_search::{GlobalMsg, GlobalState};
use crate::app::{App, Backend, Flags, Msg};

const NOW: i64 = 1_762_430_400;

async fn boot() -> (App, Arc<MockBackend>) {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(NOW), ..Default::default() }));
    let backend: Backend = mock.clone();
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    (app, mock)
}

/// Escribe en la caja y deja vencer la espera.
fn type_query(app: &mut App, text: &str) {
    let _ = app.update(Msg::SearchChanged(text.into()));
    let _ = app.update(Msg::Global(GlobalMsg::Tick(Instant::now() + Duration::from_secs(2))));
}

/// Responde a la consulta en curso por el backend de la UI.
async fn deliver(app: &mut App, append: bool) {
    let (seq, term) = (app.global.seq(), app.global.term.clone());
    let mut q = GlobalSearchQuery::new(term, crate::app::global_search::GLOBAL_PAGE);
    if append {
        q = q.after(app.global.next.clone().expect("hay página siguiente"));
    }
    let result = app.scoped_backend().unwrap().search_global(q).await;
    let _ = app.update(Msg::Global(GlobalMsg::Results { seq, append, result }));
}

#[tokio::test]
async fn typing_debounces_one_request() {
    let (mut app, _) = boot().await;
    let _ = app.update(Msg::SearchChanged("a".into()));
    assert!(app.global.debouncing(), "esperando antes de preguntar");
    assert_eq!(app.global.state, GlobalState::Idle);
    let _ = app.update(Msg::Global(GlobalMsg::Tick(Instant::now())));
    assert_eq!(app.global.state, GlobalState::Idle, "aún no ha vencido la espera");
    let _ = app.update(Msg::Global(GlobalMsg::Tick(Instant::now() + Duration::from_secs(2))));
    assert_eq!(app.global.state, GlobalState::Loading);
    assert!(!app.global.debouncing());
    let seq = app.global.seq();
    let _ = app.update(Msg::Global(GlobalMsg::Tick(Instant::now() + Duration::from_secs(3))));
    assert_eq!(app.global.seq(), seq, "un segundo tick no lanza otra petición");
}

#[tokio::test]
async fn blank_query_clears_and_cancels() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    deliver(&mut app, false).await;
    assert!(!app.global.hits.is_empty());
    let before = app.global.seq();
    let _ = app.update(Msg::SearchChanged("   ".into()));
    assert!(app.global.hits.is_empty() && !app.global.debouncing());
    assert_eq!(app.global.state, GlobalState::Idle);
    assert!(app.global.seq() > before, "invalida lo que estuviera en vuelo");
}

#[tokio::test]
async fn stale_response_is_discarded() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    let old = app.global.seq();
    type_query(&mut app, "ab");
    let page = GlobalSearchPage::default();
    let _ = app.update(Msg::Global(GlobalMsg::Results { seq: old, append: false, result: Ok(page) }));
    assert_eq!(app.global.state, GlobalState::Loading, "la respuesta vieja no pisa la consulta actual");
}

#[tokio::test]
async fn more_appends_without_duplicates() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    deliver(&mut app, false).await;
    let first = app.global.hits.len();
    assert!(app.global.has_more(), "el mock tiene más de una página para «a»");
    let _ = app.update(Msg::Global(GlobalMsg::More));
    assert!(app.global.loading_more);
    deliver(&mut app, true).await;
    assert!(app.global.hits.len() > first);
    let mut keys: Vec<_> = app.global.hits.iter().map(|h| (h.message.peer, h.message.id)).collect();
    let n = keys.len();
    keys.sort_by_key(|k| format!("{k:?}"));
    keys.dedup();
    assert_eq!(keys.len(), n, "sin repetidos");
}

#[tokio::test]
async fn floodwait_sets_failed_with_wait_text_and_retry_requests_again() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    let seq = app.global.seq();
    let _ = app.update(Msg::Global(GlobalMsg::Results { seq, append: false, result: Err(BackendError::FloodWait(9)) }));
    assert_eq!(app.global.state, GlobalState::Failed("Telegram pide esperar 9 s antes de buscar de nuevo.".into()));
    let _ = app.update(Msg::Global(GlobalMsg::Retry));
    assert_eq!(app.global.state, GlobalState::Loading);
    assert!(app.global.seq() > seq);
}

#[tokio::test]
async fn unknown_peer_requests_user_or_group() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    let seq = app.global.seq();
    let stranger = UserId(987_654);
    let mut hit = GlobalHit {
        message: Message {
            id: MsgId(5),
            peer: PeerRef::User(stranger),
            sender: Some(stranger),
            date: Timestamp(NOW),
            edit_date: None,
            outgoing: false,
            text: "hola".into(),
            entities: vec![],
            reply_to: None,
            forwarded_from: None,
            media: None,
            sticker: None,
            reactions: vec![],
            random_id: None,
            state: SendState::Sent,
            ttl_secs: None,
        },
        topic: None,
    };
    hit.message.peer = PeerRef::User(stranger);
    let _ = app.update(Msg::Global(GlobalMsg::Results { seq, append: false, result: Ok(GlobalSearchPage { hits: vec![hit], next: None }) }));
    assert!(app.requested_users.contains(&stranger), "se pide el usuario para poder mostrar su nombre");
}
