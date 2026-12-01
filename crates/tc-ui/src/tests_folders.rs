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

// --- carga, evento y raíl ---

async fn booted() -> (App, Arc<MockBackend>) {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(1_762_430_400), ..Default::default() }));
    let backend: Backend = mock.clone();
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    (app, mock)
}

#[tokio::test]
async fn folders_are_requested_after_the_dialogs_and_loaded() {
    let (mut app, mock) = booted().await;
    assert_eq!(app.folders_requests, 1, "se piden al cargar la lista de chats");
    let _ = app.update(Msg::FoldersLoaded(mock.folders().await));
    assert_eq!(app.account_folders.len(), 3);
}

#[tokio::test]
async fn active_folder_removed_falls_back_to_all() {
    let (mut app, mock) = booted().await;
    let _ = app.update(Msg::FoldersLoaded(mock.folders().await));
    let _ = app.update(Msg::SetFolder(Folder::Account(3)));
    assert_eq!(app.folder, Folder::Account(3));
    let mut left = mock.folders().await.unwrap();
    left.retain(|f| f.id != 3);
    let _ = app.update(Msg::FoldersLoaded(Ok(left)));
    assert_eq!(app.folder, Folder::All, "la carpeta activa ya no existe");
}

#[tokio::test]
async fn folders_error_keeps_the_list_and_shows_no_toast() {
    let (mut app, mock) = booted().await;
    let _ = app.update(Msg::FoldersLoaded(mock.folders().await));
    let _ = app.update(Msg::FoldersLoaded(Err(BackendError::Network)));
    assert_eq!(app.account_folders.len(), 3);
    assert!(app.toasts.is_empty());
}

#[tokio::test]
async fn folders_changed_event_requests_them_again() {
    let (mut app, _) = booted().await;
    let before = app.folders_requests;
    let _ = app.update(Msg::Backend(BackendEvent::FoldersChanged));
    assert_eq!(app.folders_requests, before + 1);
}

#[tokio::test]
async fn rail_lists_fixed_then_account_folders() {
    let (mut app, mock) = booted().await;
    let _ = app.update(Msg::FoldersLoaded(mock.folders().await));
    assert_eq!(
        app.rail_folders(),
        [Folder::All, Folder::Unread, Folder::Personal, Folder::Groups, Folder::Channels, Folder::Account(2), Folder::Account(3), Folder::Account(4)]
    );
}

// --- correcciones de la revisión final ---

#[test]
fn users_of_unknown_dialogs_are_requested_when_folders_arrive() {
    let mut app = app();
    dialog(&mut app, PeerRef::User(UserId(555)), |_| {});
    let _ = app.update(Msg::FoldersLoaded(Ok(vec![folder(|c| c.include_bots = true)])));
    assert!(app.requested_users.contains(&UserId(555)), "sin su ficha no se sabe si es bot o contacto");
    let mut none = self::app();
    dialog(&mut none, PeerRef::User(UserId(556)), |_| {});
    let _ = none.update(Msg::FoldersLoaded(Ok(Vec::new())));
    assert!(!none.requested_users.contains(&UserId(556)), "sin carpetas no se pide nada");
}

#[test]
fn archived_chats_follow_the_folder_rules_in_the_main_view() {
    let mut app = app();
    let (inc, typed, plain) = (user(&mut app, 1, true, false), user(&mut app, 2, true, false), user(&mut app, 3, true, false));
    for p in [inc, typed, plain] {
        dialog(&mut app, p, |d| d.archived = true);
    }
    let live = user(&mut app, 4, true, false);
    dialog(&mut app, live, |_| {});
    app.account_folders = vec![folder(|c| {
        c.include_contacts = true;
        c.include_peers = vec![inc];
        c.exclude_peers = vec![plain];
    })];
    app.folder = Folder::Account(9);
    let shown: Vec<PeerRef> = app.visible_dialogs().iter().map(|d| d.peer).collect();
    assert!(shown.contains(&inc) && shown.contains(&typed), "los archivados que la carpeta admite salen en ella");
    assert!(!shown.contains(&plain), "el excluido a mano no");
    app.account_folders[0].exclude_archived = true;
    let shown: Vec<PeerRef> = app.visible_dialogs().iter().map(|d| d.peer).collect();
    assert!(shown.contains(&inc) && !shown.contains(&typed), "«excluir archivados» solo vale para los admitidos por tipo");
}
