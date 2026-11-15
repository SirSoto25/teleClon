//! Crear chats nuevos (S36) contra el servidor falso: `contacts.resolveUsername`,
//! `contacts.resolvePhone` y `messages.createChat` con las peticiones TL exactas, invitados que no
//! se dejan añadir, validación previa (sin llamada) y errores de la red.
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use grammers_tl_types as tl;
use tc_core::*;

use super::fixtures::*;
use super::flows::restored;
use super::*;
use crate::ids::chat_group;

fn resolved(peer: tl::enums::Peer, users: Vec<tl::enums::User>, chats: Vec<tl::enums::Chat>) -> Reply {
    ok(tl::enums::contacts::ResolvedPeer::from(tl::types::contacts::ResolvedPeer { peer, chats, users }))
}

#[tokio::test]
async fn resolve_by_username_link_and_phone() {
    use tl::functions::contacts;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a2 = asked.clone();
    let (b, fake, _) = restored(
        move |_, id, body| match id {
            x if x == cid::<contacts::ResolveUsername>() => {
                let req: contacts::ResolveUsername = decode(body);
                a2.lock().unwrap().push(req.username.clone());
                match req.username.as_str() {
                    "carmen_vidal" => resolved(peer_user(50), vec![user_enum(50, "Carmen", 500, false)], vec![]),
                    "noticias_barrio" => resolved(peer_channel(21), vec![], vec![channel(21, "Noticias", true, 210)]),
                    "yo_mismo" => resolved(peer_user(ME_ID), vec![user_enum(ME_ID, "Yo", 1, true)], vec![]),
                    _ => rpc_err(400, "USERNAME_NOT_OCCUPIED", None),
                }
            }
            x if x == cid::<contacts::ResolvePhone>() => {
                let req: contacts::ResolvePhone = decode(body);
                a2.lock().unwrap().push(req.phone.clone());
                if req.phone == "34600111222" { resolved(peer_user(51), vec![user_enum(51, "Hugo", 510, false)], vec![]) } else { rpc_err(400, "PHONE_NOT_OCCUPIED", None) }
            }
            other => panic!("llamada inesperada {}", tl::name_for_id(other)),
        },
        None,
    )
    .await;
    let u = b.resolve_username("@carmen_vidal").await.unwrap().expect("Carmen");
    assert_eq!((u.id, u.first_name.as_str()), (UserId(50), "Carmen"));
    // Queda en caché con su access_hash: ya se le puede escribir.
    assert!(matches!(b.inner.input_peer(PeerRef::User(UserId(50))).unwrap(), tl::enums::InputPeer::User(p) if p.access_hash == 500));
    assert_eq!(b.resolve_username("https://t.me/carmen_vidal").await.unwrap().map(|u| u.id), Some(UserId(50)));
    assert_eq!(b.resolve_username("+34 600 111 222").await.unwrap().map(|u| u.id), Some(UserId(51)));
    // Nadie, un canal o uno mismo: `None`, sin error.
    assert_eq!(b.resolve_username("@nadie_aqui").await, Ok(None));
    assert_eq!(b.resolve_username("+34 999 999 999").await, Ok(None));
    assert_eq!(b.resolve_username("@noticias_barrio").await, Ok(None));
    assert_eq!(b.resolve_username("@yo_mismo").await, Ok(None));
    // Lo que no es ni @ ni teléfono no sale a la red.
    let before = fake.names().len();
    assert_eq!(b.resolve_username("lucia").await, Ok(None));
    assert_eq!(fake.names().len(), before);
    assert_eq!(
        *asked.lock().unwrap(),
        ["carmen_vidal", "carmen_vidal", "34600111222", "nadie_aqui", "34999999999", "noticias_barrio", "yo_mismo"]
    );
}

#[tokio::test]
async fn resolve_propagates_network_and_flood_errors() {
    let (b, _, _) = restored(|_, _, _| rpc_err(420, "FLOOD_WAIT", Some(12)), None).await;
    assert_eq!(b.resolve_username("@carmen_vidal").await, Err(BackendError::FloodWait(12)));
}

fn invited(chat_id: i64, missing: &[i64]) -> Reply {
    let updates = updates(vec![], vec![user_enum(10, "Ana", 100, false)], vec![chat(chat_id, "Excursión")]);
    let missing_invitees = missing
        .iter()
        .map(|id| tl::types::MissingInvitee { premium_would_allow_invite: false, premium_required_for_pm: false, user_id: *id }.into())
        .collect();
    ok(tl::enums::messages::InvitedUsers::from(tl::types::messages::InvitedUsers { updates, missing_invitees }))
}

#[tokio::test]
async fn create_group_sends_create_chat_and_reports_missing_invitees() {
    use tl::functions::messages;
    let (b, fake, _) = restored(
        move |_, id, body| match id {
            x if x == cid::<messages::CreateChat>() => {
                let req: messages::CreateChat = decode(body);
                assert_eq!(req.title, "Excursión");
                let ids: Vec<(i64, i64)> = req
                    .users
                    .iter()
                    .map(|u| match u {
                        tl::enums::InputUser::User(u) => (u.user_id, u.access_hash),
                        other => panic!("usuario inesperado {other:?}"),
                    })
                    .collect();
                assert_eq!(ids, [(10, 100), (11, 110)], "sin repetidos ni yo mismo");
                invited(300, &[11])
            }
            other => panic!("llamada inesperada {}", tl::name_for_id(other)),
        },
        None,
    )
    .await;
    b.inner.ingest(&[user_enum(10, "Ana", 100, false), user_enum(11, "Berta", 110, false)], &[]);
    let mut ev = b.events();
    let r = b.create_group("  Excursión  ".into(), vec![UserId(10), UserId(11), UserId(10), UserId(ME_ID)]).await.unwrap();
    assert_eq!(r, NewGroup { group: chat_group(300), not_added: vec![UserId(11)] });
    let peer = PeerRef::Group(chat_group(300));
    // Sin mensaje de servicio en la respuesta: fila mínima anunciada igualmente.
    let d = loop {
        match ev.next().await {
            Some(BackendEvent::DialogUpserted(d)) if d.peer == peer => break d,
            Some(_) => continue,
            None => panic!("sin fila"),
        }
    };
    assert_eq!(d.title, "Excursión");
    assert_eq!(b.group(chat_group(300)).await.unwrap().kind, GroupKind::Basic);
    assert_eq!(fake.count("messages.createChat"), 1);
}

#[tokio::test]
async fn create_group_validates_before_calling_and_maps_errors() {
    use tl::functions::messages;
    let (b, fake, _) = restored(
        |_, id, _| match id {
            x if x == cid::<messages::CreateChat>() => rpc_err(400, "USER_PRIVACY_RESTRICTED", None),
            other => panic!("llamada inesperada {}", tl::name_for_id(other)),
        },
        None,
    )
    .await;
    b.inner.ingest(&[user_enum(10, "Ana", 100, false)], &[channel(20, "Charla", false, 200)]);
    let ana = vec![UserId(10)];
    assert_eq!(b.create_group("   ".into(), ana.clone()).await, Err(BackendError::InvalidInput("title")));
    assert_eq!(b.create_group("Solo yo".into(), vec![UserId(ME_ID)]).await, Err(BackendError::InvalidInput("users")));
    let many: Vec<UserId> = (0..BASIC_GROUP_MAX_MEMBERS as i64).map(|i| UserId(1000 + i)).collect();
    assert_eq!(b.create_group("Enorme".into(), many).await, Err(BackendError::Forbidden("USERS_TOO_MUCH".into())));
    // Alguien sin access_hash conocido no se puede invitar.
    assert!(b.create_group("Desconocido".into(), vec![UserId(999)]).await.is_err());
    assert_eq!(fake.count("messages.createChat"), 0, "nada de esto llega a la red");
    assert_eq!(b.create_group("Con Ana".into(), ana).await, Err(BackendError::Forbidden("USER_PRIVACY_RESTRICTED".into())));
}
