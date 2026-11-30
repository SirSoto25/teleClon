//! Búsqueda global (ADR-0014) contra el mock: espera al teclear, consulta vacía, respuestas
//! obsoletas, paginación sin repetidos, FloodWait y chats desconocidos. Las `Task` no se ejecutan:
//! la prueba entrega los resultados como lo haría iced.
use std::sync::Arc;
use std::time::{Duration, Instant};

use tc_core::*;
use tc_mock::{FORUM_GROUP, MockBackend, MockConfig};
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

/// Medidas de una vista de 600 × 500 para que el salto se pueda calcular.
fn measure(app: &App) {
    let c = app.conv.as_ref().unwrap();
    c.last_col.set(600.0);
    c.last_viewport.set(500.0);
}

fn fake_hit(peer: PeerRef, id: i32, topic: Option<MsgId>) -> GlobalHit {
    GlobalHit {
        message: Message {
            id: MsgId(id),
            peer,
            sender: None,
            date: Timestamp(NOW - 100),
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
        topic,
    }
}

async fn first_hit_of_user_chat(app: &mut App) -> (usize, PeerRef, MsgId) {
    type_query(app, "a");
    deliver(app, false).await;
    let i = app.global.hits.iter().position(|h| matches!(h.message.peer, PeerRef::User(_))).expect("un resultado de un chat privado");
    let m = &app.global.hits[i].message;
    (i, m.peer, m.id)
}

#[tokio::test]
async fn open_result_opens_chat_and_jumps() {
    let (mut app, _) = boot().await;
    let (i, peer, id) = first_hit_of_user_chat(&mut app).await;
    let _ = app.update(Msg::Global(GlobalMsg::Open(i)));
    assert_eq!(app.conv.as_ref().map(|c| c.peer), Some(peer));
    assert_eq!(app.conv.as_ref().unwrap().reading.global_target, Some(id), "el destino vive con la conversación");
    assert_eq!(app.conv.as_ref().unwrap().reading.opened_at, Some(id), "la ventana se pide centrada en el resultado");
    // Llega la ventana alrededor del mensaje.
    let result = app.scoped_backend().unwrap().history(peer, Anchor::Around(id), PAGE_FOR_TEST).await;
    measure(&app);
    let _ = app.update(Msg::History { peer, older: false, result });
    assert!(app.conv.as_ref().unwrap().reading.global_target.is_none(), "consumido al llegar la primera página");
    assert!(app.conv.as_ref().unwrap().find(id).is_some(), "el mensaje está en la ventana");
    assert_eq!(app.global_highlight(peer, id), Some("a"), "su mensaje lleva la frase resaltada");
}

const PAGE_FOR_TEST: usize = crate::conv::PAGE;

#[tokio::test]
async fn open_result_in_forum_opens_topic() {
    let (mut app, _) = boot().await;
    let _ = app.update(Msg::GroupLoaded(app.scoped_backend().unwrap().group(FORUM_GROUP).await));
    type_query(&mut app, "a");
    deliver(&mut app, false).await;
    let i = app.global.hits.iter().position(|h| h.topic.is_some()).expect("un resultado del foro");
    let (group, topic) = (FORUM_GROUP, app.global.hits[i].topic.unwrap());
    let _ = app.update(Msg::Global(GlobalMsg::Open(i)));
    assert_eq!(app.open_thread(), Some(ThreadRef { group, topic }), "abre el tema, no la lista de temas");
}

#[tokio::test]
async fn deleted_target_toasts_and_removes_hit() {
    let (mut app, _) = boot().await;
    let (_, peer, _) = first_hit_of_user_chat(&mut app).await;
    let ghost = fake_hit(peer, 999_999, None);
    let seq = app.global.seq();
    let _ = app.update(Msg::Global(GlobalMsg::Results { seq, append: true, result: Ok(GlobalSearchPage { hits: vec![ghost], next: None }) }));
    let i = app.global.hits.iter().position(|h| h.message.id == MsgId(999_999)).unwrap();
    let before = app.global.hits.len();
    let _ = app.update(Msg::Global(GlobalMsg::Open(i)));
    let result = app.scoped_backend().unwrap().history(peer, Anchor::Around(MsgId(999_999)), PAGE_FOR_TEST).await;
    let _ = app.update(Msg::History { peer, older: false, result });
    // La primera página no lo trae: se pide su ventana y ahí se descubre que ya no existe.
    let result = app.scoped_backend().unwrap().history(peer, Anchor::Around(MsgId(999_999)), PAGE_FOR_TEST).await;
    let _ = app.update(Msg::Global(GlobalMsg::Window { peer, target: MsgId(999_999), result }));
    assert_eq!(app.global.hits.len(), before - 1, "el resultado inexistente sale de la lista");
    assert!(app.toasts.iter().any(|t| t.text == "Ese mensaje ya no existe."), "avisa de que ya no existe");
}

#[tokio::test]
async fn empty_search_keeps_the_normal_chat_list() {
    let (mut app, _) = boot().await;
    assert!(!crate::view::global_search::active(&app));
    let _ = app.update(Msg::SearchChanged("  ".into()));
    assert!(!crate::view::global_search::active(&app), "solo espacios no activa los resultados");
    let _ = app.update(Msg::SearchChanged("a".into()));
    assert!(crate::view::global_search::active(&app));
}

// --- correcciones de la revisión final ---

#[tokio::test]
async fn failed_page_is_not_retried_on_scroll() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    deliver(&mut app, false).await;
    let _ = app.update(Msg::Global(GlobalMsg::More));
    let seq = app.global.seq();
    let _ = app.update(Msg::Global(GlobalMsg::Results { seq, append: true, result: Err(BackendError::FloodWait(30)) }));
    assert!(!app.global.loading_more && app.global.next.is_some(), "el cursor se conserva para reintentar a mano");
    let _ = app.global_near_end();
    assert!(!app.global.loading_more, "el scroll no repite una página que falló");
    let _ = app.update(Msg::Global(GlobalMsg::More));
    assert!(app.global.loading_more, "«Reintentar» sí la pide de nuevo");
}

#[tokio::test]
async fn stale_target_does_not_hijack_a_later_open() {
    let (mut app, _) = boot().await;
    let (i, peer, id) = first_hit_of_user_chat(&mut app).await;
    let _ = app.update(Msg::Global(GlobalMsg::Open(i)));
    assert_eq!(app.conv.as_ref().unwrap().reading.global_target, Some(id));
    // El historial falla: el destino no debe sobrevivir a esa conversación.
    let _ = app.update(Msg::History { peer, older: false, result: Err(BackendError::Network) });
    let _ = app.update(Msg::CloseChat);
    let _ = app.update(Msg::Open(peer));
    let c = app.conv.as_ref().unwrap();
    assert_eq!((c.reading.global_target, c.reading.opened_at == Some(id)), (None, false), "abrir el chat de la lista no salta al resultado viejo");
    assert!(app.global_target.is_none());
}

#[tokio::test]
async fn second_click_in_same_chat_while_loading_wins() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    deliver(&mut app, false).await;
    let peer = app.global.hits.iter().find_map(|h| matches!(h.message.peer, PeerRef::User(_)).then_some(h.message.peer)).unwrap();
    let ids: Vec<usize> = app.global.hits.iter().enumerate().filter(|(_, h)| h.message.peer == peer).map(|(i, _)| i).collect();
    assert!(ids.len() >= 2, "el mock da dos resultados del mismo chat");
    let _ = app.update(Msg::Global(GlobalMsg::Open(ids[0])));
    let second = app.global.hits[ids[1]].message.id;
    let _ = app.update(Msg::Global(GlobalMsg::Open(ids[1])));
    assert_eq!(app.global.opened, Some((peer, second)));
    assert_eq!(app.conv.as_ref().unwrap().reading.global_target, Some(second), "manda el último clic, no el primero");
}

// --- menores de la revisión (M1–M3) ---

#[tokio::test]
async fn pending_scroll_of_another_chat_is_dropped() {
    let (mut app, _) = boot().await;
    let (i, peer, id) = first_hit_of_user_chat(&mut app).await;
    let _ = app.update(Msg::Global(GlobalMsg::Open(i)));
    let other = app.dialogs.iter().map(|d| d.peer).find(|p| *p != peer).unwrap();
    app.global_scroll = Some((other, id));
    let _ = app.find_on_scroll();
    assert_eq!(app.global_scroll, None, "un salto pendiente de otro chat no se arrastra");
}

#[tokio::test]
async fn escape_resets_the_global_search() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    deliver(&mut app, false).await;
    assert!(!app.global.hits.is_empty());
    let _ = app.update(Msg::Escape);
    assert!(app.search.is_empty());
    assert_eq!((app.global.state.clone(), app.global.hits.len(), app.global.opened), (GlobalState::Idle, 0, None));
}

#[tokio::test]
async fn old_results_are_hidden_while_the_new_query_waits() {
    let (mut app, _) = boot().await;
    type_query(&mut app, "a");
    deliver(&mut app, false).await;
    assert!(!app.global.visible_hits().is_empty());
    let _ = app.update(Msg::SearchChanged("ab".into()));
    assert!(app.global.visible_hits().is_empty(), "los de la frase anterior no se muestran mientras se espera");
}
