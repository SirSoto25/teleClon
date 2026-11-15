//! Sincronización de lo leído con otros dispositivos (bug «contadores de no leídos que no se
//! sincronizan», 2026-11-15): reproducciones con updates inyectados y el servidor falso.
//!
//! - Al arrancar, `getDifference` entrega otra vez mensajes que ya se leyeron en otro sitio (y antes
//!   su `updateReadHistoryInbox`): no deben volver a subir el contador.
//! - Una lectura antigua repetida no pisa un contador más nuevo.
//! - Lectura de un chat que no está en la caché del backend: se pide su fila (`getPeerDialogs`).
//! - Marca «no leído» quitada en otro dispositivo (`updateDialogUnreadMark`).
//! - Menciones leídas en otro dispositivo (`update(Channel)ReadMessagesContents`): se refresca la fila.
//! - Tema de foro leído en otro dispositivo: se refrescan el tema y la fila del grupo.
//! - Leer hasta el final desde Parlo limpia las menciones en el servidor (`messages.readMentions`).
//! - El estado de updates (pts/qts/canales) se guarda en la sesión tras cada lote.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use grammers_tl_types as tl;
use tc_core::*;
use tokio::sync::mpsc;

use super::fixtures::*;
use super::flows::restored;
use super::*;
use crate::convert::{DialogCtx, dialog_from_tl};
use crate::events::{Cache, apply_batch};
use crate::ids::channel_group;

const ANA: i64 = 10;
const CH: i64 = 20;

fn ana() -> PeerRef {
    PeerRef::User(UserId(ANA))
}

fn grupo() -> PeerRef {
    PeerRef::Group(channel_group(CH))
}

fn supergroup(forum: bool) -> tl::enums::Chat {
    let mut c = channel(CH, "Huertos", false, 200);
    if let tl::enums::Chat::Channel(ch) = &mut c {
        ch.forum = forum;
    }
    c
}

fn tl_dialog(peer: tl::enums::Peer, top: i32, unread: i32, read_in: i32, mentions: i32) -> tl::types::Dialog {
    let mut d = dialog(peer, top, unread, false, None);
    d.read_inbox_max_id = read_in;
    d.unread_mentions_count = mentions;
    d
}

/// Fila del diálogo como la dejaría `getDialogs`.
fn loaded(c: &Cache, d: &tl::types::Dialog, last: tl::enums::Message) -> Dialog {
    let ctx = DialogCtx { peers: &c.peers, me: c.me, now: 0 };
    let last = crate::convert::message_from_tl(&last, c.me, &c.peers);
    dialog_from_tl(d, last, None, false, &ctx)
}

fn cache() -> Cache {
    let mut c = Cache::default();
    c.me = Some(UserId(ME_ID));
    let _ = apply_batch(&mut c, &[], &[user_enum(ANA, "Ana", 100, false)], &[supergroup(false)], 0);
    c
}

fn new_msg(id: i32) -> tl::enums::Update {
    tl::types::UpdateNewMessage { message: msg_enum(id, peer_user(ANA), "hola", false, 1_000 + id), pts: id, pts_count: 1 }.into()
}

fn read_inbox(max_id: i32, still: i32) -> tl::enums::Update {
    tl::types::UpdateReadHistoryInbox { folder_id: None, peer: peer_user(ANA), top_msg_id: None, max_id, still_unread_count: still, pts: 1, pts_count: 1 }.into()
}

fn last_dialog(evs: &[BackendEvent], peer: PeerRef) -> Option<Dialog> {
    evs.iter().rev().find_map(|e| match e {
        BackendEvent::DialogUpserted(d) if d.peer == peer => Some(d.clone()),
        _ => None,
    })
}

/// Caso real (chat privado con 23 «no leídos» que vuelven al reabrir): la lista ya trae la fila
/// leída del servidor y `getDifference` repite los mensajes (con su lectura delante).
#[test]
fn la_diferencia_repetida_no_vuelve_a_subir_el_contador() {
    let mut c = cache();
    let d = loaded(&c, &tl_dialog(peer_user(ANA), 40, 0, 40, 0), msg_enum(40, peer_user(ANA), "hola", false, 1_040));
    c.dialogs.insert(ana(), d);
    // Diferencia: primero la lectura (other_updates) y luego los mensajes (new_messages).
    let mut batch = vec![read_inbox(40, 0)];
    batch.extend((18..=40).map(new_msg));
    let (a, _) = apply_batch(&mut c, &batch, &[], &[], 0);
    assert_eq!(last_dialog(&a.events, ana()).unwrap().unread_count, 0, "los 23 mensajes ya estaban leídos");
    // Y sin la lectura en el lote (estado de updates viejo): tampoco.
    let (a, _) = apply_batch(&mut c, &(30..=40).map(new_msg).collect::<Vec<_>>(), &[], &[], 0);
    assert_eq!(last_dialog(&a.events, ana()).unwrap().unread_count, 0);
    // Un mensaje de verdad nuevo sí cuenta.
    let (a, _) = apply_batch(&mut c, &[new_msg(41)], &[], &[], 0);
    assert_eq!(last_dialog(&a.events, ana()).unwrap().unread_count, 1);
}

#[test]
fn una_lectura_antigua_repetida_no_pisa_un_contador_mas_nuevo() {
    let mut c = cache();
    let d = loaded(&c, &tl_dialog(peer_user(ANA), 52, 2, 50, 0), msg_enum(52, peer_user(ANA), "hola", false, 1_052));
    c.dialogs.insert(ana(), d);
    let (a, _) = apply_batch(&mut c, &[read_inbox(40, 12)], &[], &[], 0);
    let d = last_dialog(&a.events, ana()).unwrap_or_else(|| c.dialogs[&ana()].clone());
    assert_eq!((d.unread_count, d.read_inbox_max_id), (2, MsgId(50)));
    // Una más nueva sí manda.
    let (a, _) = apply_batch(&mut c, &[read_inbox(52, 0)], &[], &[], 0);
    assert_eq!(last_dialog(&a.events, ana()).unwrap().unread_count, 0);
}

#[test]
fn marca_de_no_leido_quitada_en_otro_dispositivo() {
    let mut c = cache();
    let mut d = loaded(&c, &tl_dialog(peer_user(ANA), 40, 0, 40, 0), msg_enum(40, peer_user(ANA), "hola", false, 1_040));
    d.unread_mark = true;
    c.dialogs.insert(ana(), d);
    let u: tl::enums::Update =
        tl::types::UpdateDialogUnreadMark { unread: false, peer: tl::types::DialogPeer { peer: peer_user(ANA) }.into(), saved_peer_id: None }.into();
    let (a, _) = apply_batch(&mut c, &[u], &[], &[], 0);
    let d = last_dialog(&a.events, ana()).expect("la fila cambia");
    assert!(!d.unread_mark && !d.looks_unread());
}

// ---- con el servidor falso y una fuente de updates controlada -------------------------------

/// Fuente de updates que entrega lo que la prueba mande, cuando lo mande; cuenta las veces que se
/// le pide guardar el estado.
struct ChanSource {
    rx: mpsc::UnboundedReceiver<crate::UpdateBatch>,
    synced: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl UpdateSource for ChanSource {
    async fn next_batch(&mut self) -> Result<crate::UpdateBatch, grammers_client::InvocationError> {
        match self.rx.recv().await {
            Some(b) => Ok(b),
            None => futures::future::pending().await,
        }
    }
    async fn sync_state(&mut self) {
        self.synced.fetch_add(1, Ordering::SeqCst);
    }
}

fn chan_source() -> (mpsc::UnboundedSender<crate::UpdateBatch>, Arc<AtomicUsize>, Box<dyn UpdateSource>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let synced = Arc::new(AtomicUsize::new(0));
    (tx, synced.clone(), Box::new(ChanSource { rx, synced }))
}

/// Espera (tiempo real, 3 s como mucho) el primer evento que cumpla `pred`.
async fn until(ev: &mut BoxStream<'static, BackendEvent>, pred: impl Fn(&BackendEvent) -> bool) -> BackendEvent {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let e = ev.next().await.expect("el stream sigue vivo");
            if pred(&e) {
                return e;
            }
        }
    })
    .await
    .expect("no llegó el evento esperado")
}

fn peer_dialogs(d: tl::types::Dialog, last: tl::enums::Message, chats: Vec<tl::enums::Chat>) -> Reply {
    ok(tl::enums::messages::PeerDialogs::from(tl::types::messages::PeerDialogs {
        dialogs: vec![d.into()],
        messages: vec![last],
        chats,
        users: vec![user_enum(ANA, "Ana", 100, false)],
        state: state(),
    }))
}

/// Lectura (o cualquier cambio de no leídos) de un chat que el backend no tiene cargado: antes solo
/// salía `ReadInbox` (que la UI no aplica a la lista); ahora se trae la fila del servidor.
#[tokio::test]
async fn lectura_de_un_chat_sin_cargar_trae_su_fila_del_servidor() {
    let (tx, _, src) = chan_source();
    let (b, fake, _) = restored(
        |_, id, body| match id {
            x if x == cid::<tl::functions::messages::GetPeerDialogs>() => {
                let req: tl::functions::messages::GetPeerDialogs = decode(body);
                assert_eq!(req.peers.len(), 1);
                peer_dialogs(tl_dialog(peer_user(ANA), 40, 0, 40, 0), msg_enum(40, peer_user(ANA), "hola", false, 1_040), vec![])
            }
            other => panic!("llamada inesperada {}", tl::name_for_id(other)),
        },
        Some(src),
    )
    .await;
    b.inner.ingest(&[user_enum(ANA, "Ana", 100, false)], &[]);
    let mut ev = b.events();
    tx.send((vec![read_inbox(40, 0)], vec![], vec![])).unwrap();
    let e = until(&mut ev, |e| matches!(e, BackendEvent::DialogUpserted(d) if d.peer == ana())).await;
    let BackendEvent::DialogUpserted(d) = e else { unreachable!() };
    assert_eq!((d.unread_count, d.read_inbox_max_id, d.title.as_str()), (0, MsgId(40), "Ana"));
    assert_eq!(d.last_message.map(|m| m.id), Some(MsgId(40)));
    assert_eq!(fake.count("messages.getPeerDialogs"), 1);
}

/// Menciones leídas en otro dispositivo: llegan como «contenido leído» y la fila se refresca.
#[tokio::test]
async fn menciones_leidas_en_otro_dispositivo_refrescan_la_fila() {
    let (tx, _, src) = chan_source();
    let (b, _, _) = restored(
        |_, id, body| match id {
            x if x == cid::<tl::functions::messages::GetPeerDialogs>() => {
                let req: tl::functions::messages::GetPeerDialogs = decode(body);
                let tl::enums::InputDialogPeer::Peer(p) = &req.peers[0] else { panic!() };
                match &p.peer {
                    tl::enums::InputPeer::Channel(_) => {
                        peer_dialogs(tl_dialog(peer_channel(CH), 9, 0, 9, 0), msg_enum(9, peer_channel(CH), "@yo mira", false, 1_009), vec![supergroup(false)])
                    }
                    _ => peer_dialogs(tl_dialog(peer_user(ANA), 40, 0, 40, 0), msg_enum(40, peer_user(ANA), "hola", false, 1_040), vec![]),
                }
            }
            other => panic!("llamada inesperada {}", tl::name_for_id(other)),
        },
        Some(src),
    )
    .await;
    b.inner.ingest(&[user_enum(ANA, "Ana", 100, false)], &[supergroup(false)]);
    {
        let mut c = b.inner.cache();
        let mut d = loaded(&c, &tl_dialog(peer_channel(CH), 9, 0, 9, 2), msg_enum(9, peer_channel(CH), "@yo mira", false, 1_009));
        d.unread_mentions = 2;
        c.dialogs.insert(grupo(), d);
        let m = crate::convert::message_from_tl(&msg_enum(40, peer_user(ANA), "@yo", false, 1_040), c.me, &c.peers).unwrap();
        c.remember(&m);
        let mut d = loaded(&c, &tl_dialog(peer_user(ANA), 40, 0, 40, 1), msg_enum(40, peer_user(ANA), "@yo", false, 1_040));
        d.unread_mentions = 1;
        c.dialogs.insert(ana(), d);
    }
    let mut ev = b.events();
    let ch: tl::enums::Update = tl::types::UpdateChannelReadMessagesContents { channel_id: CH, top_msg_id: None, saved_peer_id: None, messages: vec![7, 9] }.into();
    tx.send((vec![ch], vec![], vec![])).unwrap();
    let e = until(&mut ev, |e| matches!(e, BackendEvent::DialogUpserted(d) if d.peer == grupo())).await;
    assert!(matches!(e, BackendEvent::DialogUpserted(d) if d.unread_mentions == 0));
    let pv: tl::enums::Update = tl::types::UpdateReadMessagesContents { messages: vec![40], pts: 2, pts_count: 1, date: None }.into();
    tx.send((vec![pv], vec![], vec![])).unwrap();
    let e = until(&mut ev, |e| matches!(e, BackendEvent::DialogUpserted(d) if d.peer == ana())).await;
    assert!(matches!(e, BackendEvent::DialogUpserted(d) if d.unread_mentions == 0));
}

/// Tema de un foro leído en otro dispositivo (a medias): el tema y la fila del grupo se piden al
/// servidor (antes, con lectura parcial no cambiaba nada y la fila del grupo nunca).
#[tokio::test]
async fn tema_leido_en_otro_dispositivo_refresca_tema_y_grupo() {
    let (tx, _, src) = chan_source();
    let (b, fake, _) = restored(
        |_, id, body| match id {
            x if x == cid::<tl::functions::messages::GetPeerDialogs>() => {
                peer_dialogs(tl_dialog(peer_channel(CH), 60, 1, 60, 0), msg_enum(60, peer_channel(CH), "último", false, 1_060), vec![supergroup(true)])
            }
            x if x == cid::<tl::functions::messages::GetForumTopicsById>() => {
                let req: tl::functions::messages::GetForumTopicsById = decode(body);
                assert_eq!(req.topics, vec![10]);
                let topic = tl::types::ForumTopic {
                    my: false,
                    closed: false,
                    pinned: false,
                    short: false,
                    hidden: false,
                    title_missing: false,
                    id: 10,
                    date: 500,
                    peer: peer_channel(CH),
                    title: "Riego".into(),
                    icon_color: 0,
                    icon_emoji_id: None,
                    top_message: 60,
                    read_inbox_max_id: 55,
                    read_outbox_max_id: 0,
                    unread_count: 1,
                    unread_mentions_count: 0,
                    unread_reactions_count: 0,
                    unread_poll_votes_count: 0,
                    from_id: peer_user(ANA),
                    notify_settings: notify(None),
                    draft: None,
                };
                ok(tl::enums::messages::ForumTopics::from(tl::types::messages::ForumTopics {
                    order_by_create_date: false,
                    count: 1,
                    topics: vec![topic.into()],
                    messages: vec![msg_enum(60, peer_channel(CH), "último", false, 1_060)],
                    chats: vec![supergroup(true)],
                    users: vec![user_enum(ANA, "Ana", 100, false)],
                    pts: 1,
                }))
            }
            other => panic!("llamada inesperada {}", tl::name_for_id(other)),
        },
        Some(src),
    )
    .await;
    b.inner.ingest(&[user_enum(ANA, "Ana", 100, false)], &[supergroup(true)]);
    let g = channel_group(CH);
    {
        let mut c = b.inner.cache();
        let d = loaded(&c, &tl_dialog(peer_channel(CH), 60, 5, 50, 1), msg_enum(60, peer_channel(CH), "último", false, 1_060));
        c.dialogs.insert(grupo(), d);
        let mut t = ForumTopic::new(g, MsgId(10), "Riego", 0);
        t.unread_count = 3;
        t.unread_mentions = 1;
        t.read_inbox_max_id = MsgId(50);
        t.last_message = crate::convert::message_from_tl(&msg_enum(60, peer_channel(CH), "último", false, 1_060), c.me, &c.peers);
        c.forums.entry(g).or_default().insert(10, t);
    }
    let mut ev = b.events();
    let read: tl::enums::Update =
        tl::types::UpdateReadChannelDiscussionInbox { channel_id: CH, top_msg_id: 10, read_max_id: 55, broadcast_id: None, broadcast_post: None }.into();
    tx.send((vec![read], vec![], vec![])).unwrap();
    let e = until(&mut ev, |e| matches!(e, BackendEvent::ForumTopicUpserted(t) if t.id == MsgId(10) && t.unread_count == 1)).await;
    assert!(matches!(e, BackendEvent::ForumTopicUpserted(t) if t.read_inbox_max_id == MsgId(55) && t.unread_mentions == 0));
    let e = until(&mut ev, |e| matches!(e, BackendEvent::DialogUpserted(d) if d.peer == grupo())).await;
    assert!(matches!(e, BackendEvent::DialogUpserted(d) if d.unread_count == 1 && d.unread_mentions == 0));
    assert!(fake.count("messages.getForumTopicsByID") >= 1);
}

/// Leer hasta el final desde Parlo limpia también las menciones en el servidor: sin esto vuelven
/// con el siguiente `getDialogs` («@» que no se va nunca).
#[tokio::test]
async fn leer_hasta_el_final_limpia_las_menciones_en_el_servidor() {
    use tl::functions::{channels, messages};
    let (b, fake, _) = restored(
        |_, id, body| match id {
            x if x == cid::<channels::ReadHistory>() => ok(true),
            x if x == cid::<messages::ReadHistory>() => ok(tl::enums::messages::AffectedMessages::from(tl::types::messages::AffectedMessages { pts: 1, pts_count: 1 })),
            x if x == cid::<messages::ReadMentions>() => {
                let req: messages::ReadMentions = decode(body);
                assert_eq!(req.top_msg_id, None);
                ok(tl::enums::messages::AffectedHistory::from(tl::types::messages::AffectedHistory { pts: 2, pts_count: 1, offset: 0 }))
            }
            other => panic!("llamada inesperada {}", tl::name_for_id(other)),
        },
        None,
    )
    .await;
    b.inner.ingest(&[user_enum(ANA, "Ana", 100, false)], &[supergroup(false)]);
    {
        let mut c = b.inner.cache();
        let mut d = loaded(&c, &tl_dialog(peer_channel(CH), 9, 3, 6, 2), msg_enum(9, peer_channel(CH), "@yo", false, 1_009));
        d.unread_mentions = 2;
        c.dialogs.insert(grupo(), d);
    }
    // A medias: no se tocan las menciones (no se sabe cuáles quedan por ver).
    b.mark_read(grupo(), MsgId(7)).await.unwrap();
    assert_eq!(fake.count("messages.readMentions"), 0);
    b.mark_read(grupo(), MsgId(9)).await.unwrap();
    assert_eq!(fake.count("messages.readMentions"), 1);
    let d = b.inner.cache().dialogs[&grupo()].clone();
    assert_eq!((d.unread_count, d.unread_mentions), (0, 0));
}

/// El estado de updates se guarda en la sesión tras cada lote. Sin esto `catch_up` arranca siempre
/// desde el estado del primer inicio de sesión y repite todo lo ya visto.
#[tokio::test]
async fn el_estado_de_updates_se_guarda_tras_cada_lote() {
    let (tx, synced, src) = chan_source();
    let (b, _, _) = restored(|_, id, _| panic!("llamada inesperada {}", tl::name_for_id(id)), Some(src)).await;
    b.inner.ingest(&[user_enum(ANA, "Ana", 100, false)], &[]);
    let mut ev = b.events();
    let msg = new_msg(5);
    tx.send((vec![msg], vec![], vec![])).unwrap();
    until(&mut ev, |e| matches!(e, BackendEvent::MessageNew(_))).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while synced.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("se guarda el estado tras el lote");
}
