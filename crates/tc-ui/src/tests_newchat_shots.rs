//! Capturas sin ventana del diálogo «Nuevo chat» (S36, `iced_test`, renderizador headless):
//! pestaña «Mensaje» con un `@usuario` encontrado fuera de los contactos (oscuro) y pestaña «Grupo»
//! con nombre, dos personas elegidas y un error (claro).
//!
//! Ignorada por defecto (depende de las fuentes del sistema y escribe PNG):
//! `TC_NEWCHAT_SHOTS=$PWD/docs/design/screens cargo test -p tc-ui capturas_de_nuevo_chat -- --ignored`

use std::path::PathBuf;
use std::sync::Arc;

use iced::Settings;
use tc_core::*;
use tc_mock::{BIG_CHAT, MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::new_chat::{NewChatMsg, NewChatTab};
use crate::app::{App, Backend, Flags, Msg};

const NOW: i64 = 1_762_430_400;

fn settings() -> Settings {
    Settings {
        fonts: tc_theme::fonts::BUNDLED.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect(),
        default_font: crate::style::ui_font(),
        ..Settings::default()
    }
}

fn shot(app: &App, dir: &std::path::Path, name: &str) {
    let stem = name.trim_end_matches(".png");
    let ours = |e: &std::fs::DirEntry| e.file_name().to_string_lossy().starts_with(&format!("{stem}-"));
    for e in std::fs::read_dir(dir).unwrap().flatten().filter(ours) {
        let _ = std::fs::remove_file(e.path());
    }
    let mut sim = iced_test::Simulator::with_size(settings(), (1240.0, 800.0), app.view());
    let snap = sim.snapshot(&app.theme()).expect("captura");
    assert!(snap.matches_image(dir.join(name)).expect("PNG escrito"));
    let written = std::fs::read_dir(dir).unwrap().flatten().find(ours).expect("PNG escrito").path();
    std::fs::rename(written, dir.join(name)).unwrap();
}

async fn app(theme: ThemeKind) -> (App, Arc<MockBackend>) {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(NOW), ..Default::default() }));
    let backend: Backend = mock.clone();
    let (mut app, _) = App::new(Flags { theme, ..Flags::new(backend.clone()) });
    app.tz = jiff::tz::TimeZone::UTC;
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::Contacts(backend.contacts().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    let _ = app.update(Msg::Open(BIG_CHAT));
    let r = backend.history(BIG_CHAT, Anchor::Latest, crate::conv::PAGE).await;
    let _ = app.update(Msg::History { peer: BIG_CHAT, older: false, result: r });
    let _ = app.update(Msg::NewChat(NewChatMsg::Open));
    (app, mock)
}

fn settle(app: &mut App) {
    let t0 = std::time::Instant::now();
    for i in 1..=120u64 {
        let _ = app.update(Msg::Frame(t0 + std::time::Duration::from_millis(16 * i)));
    }
}

#[tokio::test]
#[ignore = "escribe capturas; depende de las fuentes del sistema"]
async fn capturas_de_nuevo_chat() {
    let dir = PathBuf::from(std::env::var("TC_NEWCHAT_SHOTS").unwrap_or_else(|_| std::env::temp_dir().join("parlo-newchat-shots").to_string_lossy().into_owned()));
    std::fs::create_dir_all(&dir).unwrap();

    let (mut a, mock) = app(ThemeKind::Dark).await;
    settle(&mut a);
    shot(&a, &dir, "s36-nuevo-chat.png");
    let q = "@carmen_vidal";
    let _ = a.update(Msg::NewChat(NewChatMsg::Query(q.into())));
    let _ = a.update(Msg::NewChat(NewChatMsg::Lookup));
    let result = mock.resolve_username(q).await;
    let _ = a.update(Msg::NewChat(NewChatMsg::Resolved { query: q.into(), result }));
    shot(&a, &dir, "s36-nuevo-chat-usuario.png");

    let (mut a, _) = app(ThemeKind::Light).await;
    let _ = a.update(Msg::NewChat(NewChatMsg::Tab(NewChatTab::Group)));
    let _ = a.update(Msg::NewChat(NewChatMsg::Title("Excursión al Moncayo".into())));
    for u in [UserId(1001), UserId(1004)] {
        let _ = a.update(Msg::NewChat(NewChatMsg::Pick(u)));
    }
    let _ = a.update(Msg::NewChat(NewChatMsg::Create));
    let _ = a.update(Msg::NewChat(NewChatMsg::Created(Err(BackendError::Forbidden("USER_NOT_MUTUAL_CONTACT".into())))));
    settle(&mut a);
    shot(&a, &dir, "s36-nuevo-grupo-claro.png");
}
