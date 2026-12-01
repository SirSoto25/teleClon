//! Carpetas de la cuenta (ADR-0015): regla de pertenencia sobre los diálogos cargados, orden de
//! los fijados, etiqueta y contador. Los diálogos se montan a mano para fijar cada caso.
use std::sync::Arc;

use tc_core::*;
use tc_mock::{MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::{App, Backend, Flags, Folder, Msg};

fn app() -> App {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(1_762_430_400), ..Default::default() }));
    let backend: Backend = mock;
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend) });
    app.dialogs.clear();
    app
}

fn user(app: &mut App, id: i64, contact: bool, bot: bool) -> PeerRef {
    let u = UserId(id);
    app.users.insert(u, User { id: u, first_name: format!("U{id}"), last_name: String::new(), username: None, status: UserStatus::Recently, is_contact: contact, is_bot: bot, photo: None });
    PeerRef::User(u)
}

fn group(app: &mut App, id: i64, kind: GroupKind) -> PeerRef {
    let g = GroupId(id);
    app.groups.insert(g, Group { id: g, kind, title: format!("G{id}"), username: None, member_count: 3, photo: None, is_forum: false });
    PeerRef::Group(g)
}

fn dialog(app: &mut App, peer: PeerRef, f: impl FnOnce(&mut Dialog)) {
    let mut d = Dialog {
        peer,
        title: "x".into(),
        last_message: None,
        unread_count: 0,
        unread_mentions: 0,
        pinned_order: None,
        archived: false,
        muted: false,
        draft: None,
        activity: Timestamp(1),
        read_outbox_max_id: MsgId(0),
        read_inbox_max_id: MsgId(0),
        photo: None,
        unread_mark: false,
    };
    f(&mut d);
    app.dialogs.push(d);
}

fn folder(f: impl FnOnce(&mut ChatFolder)) -> ChatFolder {
    let mut c = ChatFolder { id: 9, title: "T".into(), ..Default::default() };
    f(&mut c);
    c
}

fn inside(app: &App, c: &ChatFolder, peer: PeerRef) -> bool {
    app.in_account_folder(app.dialog(peer).unwrap(), c)
}

#[test]
fn types_follow_the_include_flags() {
    let mut app = app();
    let (contact, stranger, bot) = (user(&mut app, 1, true, false), user(&mut app, 2, false, false), user(&mut app, 3, false, true));
    let (grp, chan) = (group(&mut app, -10, GroupKind::Super), group(&mut app, -11, GroupKind::Channel));
    for p in [contact, stranger, bot, grp, chan] {
        dialog(&mut app, p, |_| {});
    }
    let only = |f: fn(&mut ChatFolder)| folder(f);
    let c = only(|c| c.include_contacts = true);
    assert_eq!([contact, stranger, bot, grp, chan].map(|p| inside(&app, &c, p)), [true, false, false, false, false]);
    let c = only(|c| c.include_non_contacts = true);
    assert_eq!([contact, stranger, bot, grp, chan].map(|p| inside(&app, &c, p)), [false, true, false, false, false]);
    let c = only(|c| c.include_bots = true);
    assert_eq!([contact, stranger, bot, grp, chan].map(|p| inside(&app, &c, p)), [false, false, true, false, false]);
    let c = only(|c| c.include_groups = true);
    assert_eq!([contact, stranger, bot, grp, chan].map(|p| inside(&app, &c, p)), [false, false, false, true, false]);
    let c = only(|c| c.include_broadcasts = true);
    assert_eq!([contact, stranger, bot, grp, chan].map(|p| inside(&app, &c, p)), [false, false, false, false, true]);
}

#[test]
fn exclusion_beats_inclusion_and_explicit_include_skips_the_filters() {
    let mut app = app();
    let a = user(&mut app, 1, true, false);
    let b = user(&mut app, 2, true, false);
    dialog(&mut app, a, |d| d.muted = true);
    dialog(&mut app, b, |d| d.muted = true);
    let c = folder(|c| {
        c.include_contacts = true;
        c.exclude_muted = true;
        c.exclude_peers = vec![a];
        c.include_peers = vec![a, b];
    });
    assert!(!inside(&app, &c, a), "excluido gana a incluido");
    assert!(inside(&app, &c, b), "un chat incluido a mano ignora «excluir silenciados»");
    let c = folder(|c| {
        c.include_contacts = true;
        c.exclude_muted = true;
    });
    assert!(!inside(&app, &c, a), "por tipo sí se aplica el filtro");
}

#[test]
fn read_and_archived_filters() {
    let mut app = app();
    let (a, b, z) = (user(&mut app, 1, true, false), user(&mut app, 2, true, false), user(&mut app, 3, true, false));
    dialog(&mut app, a, |d| d.unread_count = 2);
    dialog(&mut app, b, |_| {});
    dialog(&mut app, z, |d| d.archived = true);
    let c = folder(|c| {
        c.include_contacts = true;
        c.exclude_read = true;
        c.exclude_archived = true;
    });
    assert_eq!([a, b, z].map(|p| inside(&app, &c, p)), [true, false, false]);
}

#[test]
fn pinned_peers_come_first_in_their_order() {
    let mut app = app();
    let ps: Vec<PeerRef> = (1..=4).map(|i| user(&mut app, i, true, false)).collect();
    for p in &ps {
        dialog(&mut app, *p, |_| {});
    }
    app.account_folders = vec![folder(|c| {
        c.include_contacts = true;
        c.pinned_peers = vec![ps[2], ps[0]];
    })];
    app.folder = Folder::Account(9);
    let order: Vec<PeerRef> = app.visible_dialogs().iter().map(|d| d.peer).collect();
    assert_eq!(&order[..2], &[ps[2], ps[0]]);
    assert_eq!(order.len(), 4);
}

#[test]
fn empty_title_gets_a_generic_label() {
    let mut app = app();
    app.account_folders = vec![folder(|c| c.title.clear()), ChatFolder { id: 4, title: "Trabajo".into(), ..Default::default() }];
    assert_eq!(app.folder_label(Folder::Account(9)), "Carpeta");
    assert_eq!(app.folder_label(Folder::Account(4)), "Trabajo");
    assert_eq!(app.folder_label(Folder::Groups), "Grupos");
}

#[test]
fn counter_matches_the_chat_badge() {
    let mut app = app();
    let (a, b, m) = (user(&mut app, 1, true, false), user(&mut app, 2, true, false), user(&mut app, 3, true, false));
    dialog(&mut app, a, |d| d.unread_count = 3);
    dialog(&mut app, b, |_| {});
    dialog(&mut app, m, |d| {
        d.unread_count = 5;
        d.muted = true;
    });
    app.account_folders = vec![folder(|c| c.include_contacts = true)];
    assert_eq!(app.folder_unread(Folder::Account(9)), 1, "solo los no leídos con avisos");
    let _ = Msg::SetFolder(Folder::Account(9));
}
