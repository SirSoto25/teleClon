//! B-03: insignia de un grupo foro en la lista de chats. En Telegram, el `unread_count` del diálogo
//! de un foro no es la suma de sus temas (la lectura va por tema y no avanza el leído del grupo; no
//! descuenta temas silenciados), así que puede quedarse en «99+» con todos los temas leídos. La
//! insignia sale de los temas en cuanto su primera página está cargada (en segundo plano tras la
//! lista de chats). Como en el resto de pruebas, las `Task` no se ejecutan: la prueba entrega los
//! resultados como lo haría iced.

use std::sync::Arc;

use futures::{FutureExt, StreamExt};
use tc_core::*;
use tc_mock::{FORUM_CHAT, FORUM_GROUP, MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::chat_actions::ChatMsg;
use crate::app::forum::{ChatBadge, ForumMsg, PREFETCH_PAGE};
use crate::app::{App, Backend, Flags, Folder, LoadState, Msg};

const NOW: i64 = 1_762_430_400;
/// Lo que da el servidor en el caso real: «99+».
const SERVER_UNREAD: u32 = 150;

/// Lista de chats cargada y la fila del foro tal como la da el servidor (`SERVER_UNREAD`,
/// silenciado o no). El grupo (que dice que es foro) llega después, como en la app.
async fn boot(muted: bool) -> (App, Arc<MockBackend>) {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(NOW), ..Default::default() }));
    let backend: Backend = mock.clone();
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    let _ = app.update(Msg::Me(backend.me().await));
    let mut list = backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await.unwrap();
    let d = list.iter_mut().find(|d| d.peer == FORUM_CHAT).unwrap();
    d.unread_count = SERVER_UNREAD;
    d.muted = muted;
    let _ = app.update(Msg::DialogsLoaded(Ok(list)));
    let _ = app.update(Msg::GroupLoaded(backend.group(FORUM_GROUP).await));
    (app, mock)
}

fn forum_badge(app: &App) -> ChatBadge {
    let d = app.dialog(FORUM_CHAT).unwrap().clone();
    app.chat_badge(&d)
}

/// Primera página de temas del mock, retocada por `f`, entregada como la carga en segundo plano.
async fn prefetched(app: &mut App, mock: &MockBackend, f: impl Fn(&mut ForumTopic)) {
    let mut page = mock.forum_topics(FORUM_GROUP, TopicsQuery::first(PREFETCH_PAGE)).await.unwrap();
    page.topics.iter_mut().for_each(f);
    let _ = app.update(Msg::Forum(ForumMsg::Prefetched { group: FORUM_GROUP, result: Ok(page) }));
}

fn pump(app: &mut App, ev: &mut futures::stream::BoxStream<'static, BackendEvent>) {
    while let Some(Some(e)) = ev.next().now_or_never() {
        let _ = app.update(Msg::Backend(e));
    }
}

fn read_all(t: &mut ForumTopic) {
    t.unread_count = 0;
    t.unread_mentions = 0;
}

#[tokio::test]
async fn foro_silenciado_con_99_del_servidor_y_temas_leidos_no_muestra_numero() {
    let (mut app, mock) = boot(true).await;
    // Antes de tener los temas: el contador del servidor, en apagado y sin contar en el raíl.
    assert_eq!(forum_badge(&app), ChatBadge { count: SERVER_UNREAD, muted: true, dot: false, mentions: 0 });
    let groups_before = app.folder_unread(Folder::Groups);
    // La lista de chats pidió en segundo plano los temas del foro (llegó su grupo: es foro).
    assert_eq!(app.forum.prefetching, Some(FORUM_GROUP));
    prefetched(&mut app, &mock, read_all).await;
    assert_eq!(app.forum.prefetching, None);
    assert_eq!(app.forum.topics[&FORUM_GROUP].state, LoadState::Ready);
    // Todos los temas leídos: nada que pintar aunque el servidor siga diciendo 150.
    assert_eq!(app.dialog(FORUM_CHAT).unwrap().unread_count, SERVER_UNREAD);
    let b = forum_badge(&app);
    assert_eq!((b.count, b.dot, b.mentions), (0, false, 0));
    assert!(!b.unread());
    assert!(!app.in_folder(app.dialog(FORUM_CHAT).unwrap(), Folder::Unread), "fuera de «No leídos»");
    assert_eq!(app.folder_unread(Folder::Groups), groups_before, "silenciado: nunca contó en el raíl");
}

#[tokio::test]
async fn foro_con_avisos_cuenta_la_suma_de_sus_temas_y_no_el_servidor() {
    let (mut app, mock) = boot(false).await;
    let groups_before = app.folder_unread(Folder::Groups);
    assert_eq!(forum_badge(&app).count, SERVER_UNREAD, "sin temas, el del servidor");
    // Con más temas de los de una página (`next`), basta la primera para la insignia.
    let mut page = mock.forum_topics(FORUM_GROUP, TopicsQuery::first(PREFETCH_PAGE)).await.unwrap();
    let sum: u32 = page.topics.iter().map(|t| t.unread_count).sum();
    assert!(sum > 0 && sum < SERVER_UNREAD);
    page.next = Some(TopicsOffset { date: Timestamp(1), msg_id: MsgId(1), topic: MsgId(1) });
    let _ = app.update(Msg::Forum(ForumMsg::Prefetched { group: FORUM_GROUP, result: Ok(page) }));
    assert_eq!(forum_badge(&app), ChatBadge { count: sum, muted: false, dot: false, mentions: 0 });
    assert_eq!(app.folder_unread(Folder::Groups), groups_before, "sigue contando una vez");

    // Leer todo el foro desde el menú: a cero, fuera del contador del raíl.
    let _ = app.update(Msg::Chat(ChatMsg::MarkRead(FORUM_CHAT)));
    assert_eq!(forum_badge(&app).count, 0);
    assert_eq!(app.folder_unread(Folder::Groups), groups_before - 1);
}

#[tokio::test]
async fn foro_silenciado_con_temas_sin_leer_suma_todo_en_apagado() {
    let (mut app, mock) = boot(true).await;
    prefetched(&mut app, &mock, |_| {}).await;
    let sum: u32 = app.forum.topics[&FORUM_GROUP].items.iter().map(|t| t.unread_count).sum();
    assert_eq!(forum_badge(&app), ChatBadge { count: sum, muted: true, dot: false, mentions: 0 });
    assert!(!forum_badge(&app).counts());
}

#[tokio::test]
async fn temas_silenciados_uno_a_uno_no_dan_numero_y_un_entrante_con_avisos_si() {
    let (mut app, mock) = boot(false).await;
    let mut ev = mock.events();
    let groups_before = app.folder_unread(Folder::Groups);
    // Los temas con no leídos están silenciados uno a uno (en el móvil); los demás, a cero.
    prefetched(&mut app, &mock, |t| {
        if t.unread_count > 0 {
            t.muted = Some(true);
            t.unread_mentions = 0;
        }
    })
    .await;
    let b = forum_badge(&app);
    assert_eq!((b.count, b.muted, b.dot), (0, true, true), "sin número: un punto apagado");
    assert!(b.unread() && !b.counts());
    assert_eq!(app.folder_unread(Folder::Groups), groups_before - 1);
    // Un entrante en un tema con avisos (hereda los del foro): ese sí da número.
    let quiet = app.forum.topics[&FORUM_GROUP].items.iter().find(|t| t.unread_count == 0 && t.muted.is_none()).cloned().unwrap();
    mock.inject_topic_incoming(quiet.thread(), "hola").unwrap();
    pump(&mut app, &mut ev);
    assert_eq!(forum_badge(&app), ChatBadge { count: 1, muted: false, dot: false, mentions: 0 });
    assert_eq!(app.folder_unread(Folder::Groups), groups_before);
    // Leído ese tema desde su menú: vuelve el punto apagado.
    let _ = app.update(Msg::Forum(ForumMsg::MarkRead(quiet.thread())));
    assert_eq!(forum_badge(&app).count, 0);
    // El aviso de escritorio respeta el silencio del tema (manda sobre el del foro).
    let muted_topic = app.forum.topics[&FORUM_GROUP].items.iter().find(|t| t.muted == Some(true)).cloned().unwrap();
    assert!(app.notify_chat_info(FORUM_CHAT, Some(muted_topic.id)).muted);
    assert!(!app.notify_chat_info(FORUM_CHAT, Some(quiet.id)).muted);
}

#[tokio::test]
async fn menciones_por_tema_y_marca_manual() {
    let (mut app, mock) = boot(false).await;
    prefetched(&mut app, &mock, |t| {
        read_all(t);
        if t.is_general() {
            t.unread_mentions = 2;
            t.muted = Some(true);
        }
    })
    .await;
    // La mención se ve aunque el tema esté silenciado (como en el móvil).
    assert_eq!(forum_badge(&app).mentions, 2);
    // Marca manual de «no leído» en el foro: punto con avisos.
    if let Some(d) = app.dialogs.iter_mut().find(|d| d.peer == FORUM_CHAT) {
        d.unread_mark = true;
    }
    let b = forum_badge(&app);
    assert_eq!((b.count, b.muted, b.dot), (0, false, true));
    assert!(b.counts());
}

#[tokio::test]
async fn la_carga_en_segundo_plano_va_de_una_en_una_y_para_ante_flood_wait() {
    let (mut app, mock) = boot(false).await;
    assert_eq!(app.forum.prefetching, Some(FORUM_GROUP));
    // Otros dos foros a la cola: no salen hasta que acabe el que está en vuelo.
    let (a, b) = (GroupId(91_001), GroupId(91_002));
    let _ = app.forum_prefetch([a, b, FORUM_GROUP]);
    assert_eq!(app.forum.prefetching, Some(FORUM_GROUP));
    assert_eq!(app.forum.prefetch.iter().copied().collect::<Vec<_>>(), [a, b], "sin repetidos");
    prefetched(&mut app, &mock, read_all).await;
    assert_eq!(app.forum.prefetching, Some(a));
    // `FLOOD_WAIT`: se deja de pedir (esos foros siguen con el contador del servidor).
    let _ = app.update(Msg::Forum(ForumMsg::Prefetched { group: a, result: Err(BackendError::FloodWait(30)) }));
    assert_eq!(app.forum.prefetching, None);
    assert!(app.forum.prefetch.is_empty());
    assert!(!app.forum.topics.contains_key(&a), "sin lista «fallida» que esconda el contador");
}

#[tokio::test]
async fn un_tema_fuera_de_la_lista_se_pide_suelto_y_cuenta() {
    let (mut app, mock) = boot(false).await;
    // Primera página cargada sin «Riego automático» (como si estuviera más allá de los 100).
    let mut page = mock.forum_topics(FORUM_GROUP, TopicsQuery::first(PREFETCH_PAGE)).await.unwrap();
    let riego = page.topics.iter().find(|t| t.title == "Riego automático").cloned().unwrap();
    page.topics.retain(|t| t.id != riego.id);
    page.topics.iter_mut().for_each(read_all);
    let _ = app.update(Msg::Forum(ForumMsg::Prefetched { group: FORUM_GROUP, result: Ok(page) }));
    assert_eq!(forum_badge(&app).count, 0);
    // Llega un mensaje suyo: se pide ese tema por id (una vez) y su contador entra en la insignia.
    let msg = mock.inject_topic_incoming(riego.thread(), "sin pilas otra vez").unwrap();
    let ev = BackendEvent::TopicMessageNew { topic: riego.id, msg };
    let _ = app.update(Msg::Backend(ev.clone()));
    let _ = app.update(Msg::Backend(ev));
    assert!(app.forum.by_id.contains(&riego.thread()), "pedido una sola vez");
    // Otros cambios de la lista no la tiran (seguiría el 150 del servidor) ni la recargan entera.
    let _ = app.update(Msg::Backend(BackendEvent::ForumTopicsChanged { group: FORUM_GROUP }));
    assert_eq!(app.forum.topics[&FORUM_GROUP].state, LoadState::Ready);
    assert_eq!(app.forum.prefetching, None);
    let result = mock.forum_topics_by_id(FORUM_GROUP, vec![riego.id]).await;
    let n = result.as_ref().unwrap()[0].unread_count;
    assert!(n > 0);
    let _ = app.update(Msg::Forum(ForumMsg::ById { group: FORUM_GROUP, ids: vec![riego.id], result }));
    assert!(app.forum.by_id.is_empty());
    assert_eq!(forum_badge(&app).count, n);
}
