//! Carpetas de la cuenta (`messages.getDialogFilters`) contra el servidor falso, y sus avisos.
use grammers_tl_types as tl;
use tc_core::*;

use super::fixtures::*;
use super::flows::restored;
use super::*;
use crate::events::{Cache, apply_batch};

fn title(s: &str) -> tl::enums::TextWithEntities {
    tl::types::TextWithEntities { text: s.into(), entities: vec![] }.into()
}

fn input_user(id: i64) -> tl::enums::InputPeer {
    tl::types::InputPeerUser { user_id: id, access_hash: 1 }.into()
}

fn full(id: i32) -> tl::types::DialogFilter {
    tl::types::DialogFilter {
        contacts: true,
        non_contacts: true,
        groups: true,
        broadcasts: true,
        bots: true,
        exclude_muted: true,
        exclude_read: true,
        exclude_archived: true,
        title_noanimate: false,
        id,
        title: title("Todo"),
        emoticon: Some("📁".into()),
        color: None,
        pinned_peers: vec![input_user(10)],
        include_peers: vec![
            input_user(11),
            tl::types::InputPeerChat { chat_id: 7 }.into(),
            tl::types::InputPeerChannel { channel_id: 20, access_hash: 2 }.into(),
            tl::enums::InputPeer::PeerSelf,
            tl::enums::InputPeer::Empty,
        ],
        exclude_peers: vec![input_user(12)],
    }
}

async fn folders_of(filters: Vec<tl::enums::DialogFilter>) -> Vec<ChatFolder> {
    let (b, _, _) = restored(
        move |_, id, _| {
            assert_eq!(id, cid::<tl::functions::messages::GetDialogFilters>(), "llamada inesperada {}", tl::name_for_id(id));
            ok(tl::enums::messages::DialogFilters::from(tl::types::messages::DialogFilters { tags_enabled: false, filters: filters.clone() }))
        },
        None,
    )
    .await;
    b.folders().await.unwrap()
}

#[tokio::test]
async fn todas_las_banderas_y_los_tres_tipos_de_peer_pasan_al_dominio() {
    let me = UserId(77);
    let f = folders_of(vec![full(5).into()]).await;
    assert_eq!(f.len(), 1);
    let f = &f[0];
    assert_eq!((f.id, f.title.as_str(), f.emoticon.as_deref()), (5, "Todo", Some("📁")));
    assert!([f.include_contacts, f.include_non_contacts, f.include_groups, f.include_broadcasts, f.include_bots, f.exclude_muted, f.exclude_read, f.exclude_archived].iter().all(|b| *b));
    assert_eq!(f.pinned_peers, [PeerRef::User(UserId(10))]);
    assert_eq!(f.exclude_peers, [PeerRef::User(UserId(12))]);
    assert_eq!(
        f.include_peers,
        [PeerRef::User(UserId(11)), PeerRef::Group(crate::ids::chat_group(7)), PeerRef::Group(crate::ids::channel_group(20)), PeerRef::User(me)],
        "PeerSelf es el usuario propio y el peer vacío se omite"
    );
}

#[tokio::test]
async fn default_se_descarta_y_chatlist_da_carpeta_solo_con_peers() {
    let chatlist = tl::types::DialogFilterChatlist {
        has_my_invites: false,
        title_noanimate: false,
        id: 9,
        title: title("Compartida"),
        emoticon: None,
        color: None,
        pinned_peers: vec![input_user(10)],
        include_peers: vec![input_user(11)],
    };
    let f = folders_of(vec![tl::enums::DialogFilter::Default, chatlist.into()]).await;
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].id, f[0].include_peers.clone(), f[0].pinned_peers.clone()), (9, vec![PeerRef::User(UserId(11))], vec![PeerRef::User(UserId(10))]));
    assert!(!f[0].include_groups && !f[0].exclude_muted);
}

#[test]
fn los_updates_de_carpetas_dan_un_solo_aviso() {
    let mut cache = Cache::default();
    let ups: Vec<tl::enums::Update> = vec![
        tl::types::UpdateDialogFilters {}.into(),
        tl::types::UpdateDialogFilterOrder { order: vec![2, 1] }.into(),
        tl::types::UpdateDialogFilter { id: 2, filter: None }.into(),
    ];
    let (a, _) = apply_batch(&mut cache, &ups, &[], &[], 0);
    assert_eq!(a.events.iter().filter(|e| matches!(e, BackendEvent::FoldersChanged)).count(), 1);
}
