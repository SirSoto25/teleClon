//! Lo leído en otro dispositivo llega a la lista (bug 2026-11-15, ver replica/bugs.md):
//! `ReadInbox` se aplica a la fila aunque no venga detrás un `DialogUpserted`, y tras una caída de
//! red la lista (y los temas de foro) se vuelven a pedir al servidor.

use std::sync::Arc;

use tc_core::*;
use tc_mock::{FORUM_CHAT, FORUM_GROUP, MockBackend, MockConfig, UNREAD_CHAT};
use tc_theme::ThemeKind;

use crate::app::{App, Backend, Flags, LoadState, Msg};
use crate::app::forum::ForumMsg;

const NOW: i64 = 1_762_430_400;

async fn boot() -> (App, Backend) {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(NOW), ..Default::default() }));
    let backend: Backend = mock;
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    (app, backend)
}

#[tokio::test]
async fn read_inbox_de_otro_dispositivo_baja_la_insignia_sin_dialog_upserted() {
    let (mut app, _) = boot().await;
    let d = app.dialog(UNREAD_CHAT).cloned().unwrap();
    assert!(d.unread_count > 0);
    let last = d.last_message.as_ref().unwrap().id;
    let before = app.folder_unread(crate::app::Folder::All);
    // A medias: el contador no se puede saber (lo traerá la fila); solo avanza lo leído.
    let mid = MsgId(d.read_inbox_max_id.0 + 1);
    let _ = app.update(Msg::Backend(BackendEvent::ReadInbox { peer: UNREAD_CHAT, max_id: mid }));
    let now = app.dialog(UNREAD_CHAT).unwrap();
    assert_eq!((now.unread_count, now.read_inbox_max_id), (d.unread_count, mid));
    // Hasta el final: a cero, y la insignia del raíl baja.
    let _ = app.update(Msg::Backend(BackendEvent::ReadInbox { peer: UNREAD_CHAT, max_id: last }));
    let now = app.dialog(UNREAD_CHAT).unwrap();
    assert_eq!((now.unread_count, now.read_inbox_max_id), (0, last));
    assert_eq!(app.folder_unread(crate::app::Folder::All), before - 1);
    // Una lectura vieja repetida no hace retroceder lo leído.
    let _ = app.update(Msg::Backend(BackendEvent::ReadInbox { peer: UNREAD_CHAT, max_id: mid }));
    assert_eq!(app.dialog(UNREAD_CHAT).unwrap().read_inbox_max_id, last);
}

#[tokio::test]
async fn read_inbox_en_un_foro_no_pone_a_cero_todo_el_grupo() {
    let (mut app, backend) = boot().await;
    let _ = app.update(Msg::GroupLoaded(backend.group(FORUM_GROUP).await));
    let d = app.dialog(FORUM_CHAT).cloned().unwrap();
    assert!(d.unread_count > 0, "el foro del mock trae no leídos");
    let last = d.last_message.as_ref().unwrap().id;
    // En un foro `ReadInbox` es solo el General: el total lo trae `DialogUpserted`.
    let _ = app.update(Msg::Backend(BackendEvent::ReadInbox { peer: FORUM_CHAT, max_id: last }));
    assert_eq!(app.dialog(FORUM_CHAT).unwrap().unread_count, d.unread_count);
}

#[tokio::test]
async fn al_volver_la_red_se_vuelve_a_pedir_la_lista_y_los_temas_en_segundo_plano() {
    let (mut app, backend) = boot().await;
    let _ = app.update(Msg::GroupLoaded(backend.group(FORUM_GROUP).await));
    let page = backend.forum_topics(FORUM_GROUP, TopicsQuery::first(50)).await;
    let _ = app.update(Msg::Forum(ForumMsg::Loaded { group: FORUM_GROUP, append: false, query: None, result: page }));
    assert_eq!(app.forum.topics[&FORUM_GROUP].state, LoadState::Ready);
    let n = app.resyncs;
    // Un tropiezo sin pasar por «sin red» no recarga nada.
    let _ = app.update(Msg::Backend(BackendEvent::Connection(ConnectionState::Connecting)));
    let _ = app.update(Msg::Backend(BackendEvent::Connection(ConnectionState::Online)));
    assert_eq!(app.resyncs, n);
    // Caída de verdad: al volver, recarga.
    let _ = app.update(Msg::Backend(BackendEvent::Connection(ConnectionState::Offline)));
    let _ = app.update(Msg::Backend(BackendEvent::Connection(ConnectionState::Connecting)));
    let _ = app.update(Msg::Backend(BackendEvent::Connection(ConnectionState::Online)));
    assert_eq!(app.resyncs, n + 1, "lista de chats pedida otra vez");
    // Temas no a la vista: se piden otra vez en segundo plano y, mientras, la insignia sigue con
    // la suma de los temas que había (no vuelve al contador del servidor, que en un foro engaña).
    assert_eq!(app.forum.topics[&FORUM_GROUP].state, LoadState::Ready);
    assert_eq!(app.forum.prefetching, Some(FORUM_GROUP));
    let d = app.dialog(FORUM_CHAT).cloned().unwrap();
    let sum: u32 = app.forum.topics[&FORUM_GROUP].items.iter().map(|t| t.unread_count).sum();
    assert_eq!(app.chat_badge(&d).count, sum);
}
