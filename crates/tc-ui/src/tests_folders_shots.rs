//! Captura sin ventana del raíl con carpetas de la cuenta (ADR-0015, `iced_test`).
//!
//! Ignorada por defecto (depende de las fuentes del sistema y escribe PNG):
//! `TC_FOLDER_SHOTS=$PWD/docs/design/screens cargo test -p tc-ui capturas_de_carpetas -- --ignored`

use std::path::PathBuf;
use std::sync::Arc;

use iced::Settings;
use tc_core::*;
use tc_mock::{MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::{App, Backend, Flags, Folder, Msg};

#[tokio::test]
#[ignore = "escribe PNG; depende de las fuentes del sistema"]
async fn capturas_de_carpetas() {
    let dir = PathBuf::from(std::env::var("TC_FOLDER_SHOTS").expect("TC_FOLDER_SHOTS"));
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(1_762_430_400), ..Default::default() }));
    let backend: Backend = mock.clone();
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    app.tz = jiff::tz::TimeZone::UTC;
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    let _ = app.update(Msg::FoldersLoaded(backend.folders().await));
    let _ = app.update(Msg::SetFolder(Folder::Account(2)));
    let settings = Settings {
        fonts: tc_theme::fonts::BUNDLED.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect(),
        default_font: crate::style::ui_font(),
        ..Settings::default()
    };
    let mut sim = iced_test::Simulator::with_size(settings, (1240.0, 800.0), app.view());
    let snap = sim.snapshot(&app.theme()).expect("captura");
    let name = "s38-carpetas-raiz.png";
    assert!(snap.matches_image(dir.join(name)).expect("PNG escrito"));
    let stem = name.trim_end_matches(".png");
    let written = std::fs::read_dir(&dir).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with(&format!("{stem}-"))).expect("PNG escrito").path();
    std::fs::rename(written, dir.join(name)).unwrap();
}
