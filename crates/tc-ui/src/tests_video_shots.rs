//! Capturas sin ventana del visor de vídeo (ADR-0016, `iced_test`): reproduciendo, descargando y error.
//!
//! Ignorada por defecto (depende de las fuentes del sistema y escribe PNG):
//! `TC_VIDEO_SHOTS=$PWD/docs/design/screens cargo test -p tc-ui capturas_de_video -- --ignored`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::Settings;
use tc_audio::{AudioError, Output, Player};
use tc_core::*;
use tc_mock::{MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::video::{VideoBytes, VideoMsg, open_player};
use crate::app::{App, Backend, Flags, Msg};
use crate::conv::PAGE;

struct NoDevice;

impl Output for NoDevice {
    fn start(&mut self, _: tc_audio::player::Track, _: f32, _: bool) -> Result<(), AudioError> {
        Err(AudioError::NoDevice("sin salida".into()))
    }
    fn set_paused(&mut self, _: bool) {}
    fn set_speed(&mut self, _: f32) {}
    fn stop(&mut self) {}
}

fn shot(app: &mut App, dir: &std::path::Path, name: &str) {
    // La entrada del visor se anima: se deja correr para verlo ya abierto.
    let t0 = Instant::now();
    for i in 1..=120u64 {
        let _ = app.update(Msg::Frame(t0 + Duration::from_millis(16 * i)));
    }
    let settings = Settings {
        fonts: tc_theme::fonts::BUNDLED.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect(),
        default_font: crate::style::ui_font(),
        ..Settings::default()
    };
    let stem = name.trim_end_matches(".png");
    let ours = |e: &std::fs::DirEntry| e.file_name().to_string_lossy().starts_with(&format!("{stem}-"));
    for e in std::fs::read_dir(dir).unwrap().flatten().filter(ours) {
        let _ = std::fs::remove_file(e.path());
    }
    let mut sim = iced_test::Simulator::with_size(settings, (1240.0, 800.0), app.view());
    let snap = sim.snapshot(&app.theme()).expect("captura");
    assert!(snap.matches_image(dir.join(name)).expect("PNG escrito"));
    let written = std::fs::read_dir(dir).unwrap().flatten().find(ours).expect("PNG escrito").path();
    std::fs::rename(written, dir.join(name)).unwrap();
}

#[tokio::test]
#[ignore = "escribe PNG; depende de las fuentes del sistema"]
async fn capturas_de_video() {
    let dir = PathBuf::from(std::env::var("TC_VIDEO_SHOTS").expect("TC_VIDEO_SHOTS"));
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(1_762_430_400), ..Default::default() }));
    let backend: Backend = mock;
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    app.tz = jiff::tz::TimeZone::UTC;
    app.audio = crate::audio::AudioState::with_player(Player::with_output(|| Box::new(NoDevice)));
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    let peer = app.dialogs.iter().map(|d| d.peer).find(|p| matches!(p, PeerRef::User(_))).unwrap();
    let mut h = backend.history(peer, Anchor::Latest, PAGE).await.unwrap();
    h[0].media = Some(Media {
        id: 7000,
        kind: MediaKind::Video,
        file_name: None,
        size_bytes: 1000,
        width: 64,
        height: 48,
        duration_secs: Some(1),
        local_path: None,
        file: Some(FileRef { kind: FileKind::Document, id: 7000, access_hash: 1, file_reference: vec![], dc_id: 2, size_bytes: 1000, thumb: None, full: None }),
        audio: None,
    });
    let m = h[0].clone();
    let _ = app.update(Msg::Open(peer));
    let _ = app.update(Msg::History { peer, older: false, result: Ok(h) });
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: m.id }));
    app.downloads.insert(7000, (42, 100));
    shot(&mut app, &dir, "s39-video-descargando.png");

    let bytes: Arc<[u8]> = Arc::from(include_bytes!("../tests/fixtures/video_aac_64x48.mp4").as_slice());
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file: 7000, result: Ok(VideoBytes(bytes.clone())) }));
    let r = open_player(bytes, app.audio.player.clone(), 7000);
    let _ = app.update(Msg::Video(VideoMsg::Opened { file: 7000, result: r }));
    let t = Instant::now();
    while app.video.session.as_ref().is_none_or(|s| s.frame.is_none() || s.status.position_ms < 300) && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
        let _ = app.update(Msg::Video(VideoMsg::Tick));
    }
    let _ = app.update(Msg::Video(VideoMsg::TogglePause));
    let _ = app.update(Msg::Video(VideoMsg::Tick));
    shot(&mut app, &dir, "s39-video-reproduciendo.png");

    let _ = app.update(Msg::Video(VideoMsg::Close));
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: m.id }));
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file: 7000, result: Ok(VideoBytes(Arc::from(&b"basura"[..]))) }));
    let fail = open_player(Arc::from(&b"basura"[..]), app.audio.player.clone(), 7000).err().unwrap();
    let _ = app.update(Msg::Video(VideoMsg::Opened { file: 7000, result: Err(fail) }));
    shot(&mut app, &dir, "s39-video-error.png");
}
