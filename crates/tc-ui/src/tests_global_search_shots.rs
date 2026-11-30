//! Capturas sin ventana de la búsqueda global (ADR-0014, `iced_test`, renderizador headless):
//! resultados (oscuro), buscando, sin resultados y error de FloodWait (claro).
//!
//! Ignorada por defecto (depende de las fuentes del sistema y escribe PNG):
//! `TC_GLOBAL_SHOTS=$PWD/docs/design/screens cargo test -p tc-ui capturas_de_busqueda_global -- --ignored`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::Settings;
use tc_core::*;
use tc_mock::{BIG_CHAT, MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::global_search::GlobalMsg;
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

async fn app(theme: ThemeKind) -> App {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(NOW), ..Default::default() }));
    let backend: Backend = mock.clone();
    let (mut app, _) = App::new(Flags { theme, ..Flags::new(backend.clone()) });
    app.tz = jiff::tz::TimeZone::UTC;
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    let _ = app.update(Msg::Open(BIG_CHAT));
    let r = backend.history(BIG_CHAT, Anchor::Latest, crate::conv::PAGE).await;
    let _ = app.update(Msg::History { peer: BIG_CHAT, older: false, result: r });
    app
}

fn search(app: &mut App, text: &str) {
    let _ = app.update(Msg::SearchChanged(text.into()));
    let _ = app.update(Msg::Global(GlobalMsg::Tick(Instant::now() + Duration::from_secs(2))));
}

#[tokio::test]
#[ignore = "escribe capturas; depende de las fuentes del sistema"]
async fn capturas_de_busqueda_global() {
    let dir = PathBuf::from(std::env::var("TC_GLOBAL_SHOTS").unwrap_or_else(|_| std::env::temp_dir().join("parlo-global-shots").to_string_lossy().into_owned()));
    std::fs::create_dir_all(&dir).unwrap();

    let mut a = app(ThemeKind::Dark).await;
    search(&mut a, "mercadillo");
    shot(&a, &dir, "s37-busqueda-global-buscando.png");
    let (seq, term) = (a.global.seq(), a.global.term.clone());
    let result = a.scoped_backend().unwrap().search_global(GlobalSearchQuery::new(term, 20)).await;
    let _ = a.update(Msg::Global(GlobalMsg::Results { seq, append: false, result }));
    shot(&a, &dir, "s37-busqueda-global-resultados.png");

    let mut b = app(ThemeKind::Light).await;
    search(&mut b, "zzzqq");
    let (seq, term) = (b.global.seq(), b.global.term.clone());
    let result = b.scoped_backend().unwrap().search_global(GlobalSearchQuery::new(term, 20)).await;
    let _ = b.update(Msg::Global(GlobalMsg::Results { seq, append: false, result }));
    shot(&b, &dir, "s37-busqueda-global-vacia-claro.png");

    search(&mut b, "reserva");
    let seq = b.global.seq();
    let _ = b.update(Msg::Global(GlobalMsg::Results { seq, append: false, result: Err(BackendError::FloodWait(12)) }));
    shot(&b, &dir, "s37-busqueda-global-error-claro.png");
}
