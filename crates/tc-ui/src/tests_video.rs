//! Visor de vídeo (ADR-0016): apertura con descarga, fases, errores con salida, control y exclusión
//! con el audio. El reproductor usa una salida muda; las `Task` no se ejecutan: la prueba entrega
//! `Loaded`/`Opened` como lo haría iced, y abre el reproductor con `video::open_player`.
use std::sync::Arc;
use std::time::{Duration, Instant};

use tc_audio::{AudioError, NullOutput, Output, Player};
use tc_core::*;
use tc_mock::{MockBackend, MockConfig};
use tc_theme::ThemeKind;

use crate::app::video::{MAX_VIDEO_BYTES, Phase, VideoBytes, VideoFail, VideoMsg, fail_from_backend, open_player};
use crate::app::{App, Backend, Flags, Msg, Overlay};
use crate::audio::AudioState;
use crate::conv::PAGE;

const NOW: i64 = 1_762_430_400;
/// Equipo sin tarjeta de sonido: el audio no arranca y el vídeo sigue al reloj de pared.
struct NoDevice;

impl Output for NoDevice {
    fn start(&mut self, _: tc_audio::player::Track, _: f32, _: bool) -> Result<(), AudioError> {
        Err(AudioError::NoDevice("no hay dispositivos".into()))
    }
    fn set_paused(&mut self, _: bool) {}
    fn set_speed(&mut self, _: f32) {}
    fn stop(&mut self) {}
}

const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/video_aac_64x48.mp4");

fn media(file: i64, size: u64) -> Media {
    Media {
        id: file,
        kind: MediaKind::Video,
        file_name: None,
        size_bytes: size,
        width: 64,
        height: 48,
        duration_secs: Some(1),
        local_path: None,
        file: Some(FileRef { kind: FileKind::Document, id: file, access_hash: 1, file_reference: vec![], dc_id: 2, size_bytes: size, thumb: None, full: None }),
        audio: None,
    }
}

/// App con un chat abierto cuyos primeros mensajes son vídeos de los tamaños dados.
async fn boot(sizes: &[u64]) -> (App, PeerRef, Vec<Message>) {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(NOW), ..Default::default() }));
    let backend: Backend = mock;
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    app.audio = AudioState::with_player(Player::with_output(|| Box::new(NoDevice)));
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    let peer = app.dialogs.iter().map(|d| d.peer).find(|p| matches!(p, PeerRef::User(_))).unwrap();
    let mut h = backend.history(peer, Anchor::Latest, PAGE).await.unwrap();
    let mut videos = Vec::new();
    for (i, size) in sizes.iter().enumerate() {
        h[i].media = Some(media(7000 + i as i64, *size));
        h[i].text.clear();
        videos.push(h[i].clone());
    }
    let _ = app.update(Msg::Open(peer));
    let _ = app.update(Msg::History { peer, older: false, result: Ok(h) });
    (app, peer, videos)
}

fn file_of(m: &Message) -> i64 {
    m.media.as_ref().and_then(|md| md.file.as_ref()).map(|f| f.id).unwrap()
}

fn phase(app: &App) -> Option<&Phase> {
    app.video.session.as_ref().map(|s| &s.phase)
}

fn tick_until(app: &mut App, what: impl Fn(&App) -> bool) {
    let t = Instant::now();
    while !what(app) {
        assert!(t.elapsed() < Duration::from_secs(5), "tiempo agotado: {:?}", app.video.session.as_ref().map(|s| (s.frame.is_some(), s.status)));
        std::thread::sleep(Duration::from_millis(10));
        let _ = app.update(Msg::Video(VideoMsg::Tick));
    }
}

/// Abre el vídeo con el MP4 de prueba y lo deja reproduciendo.
fn playing(app: &mut App, peer: PeerRef, m: &Message) {
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: m.id }));
    let file = file_of(m);
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file, result: Ok(VideoBytes(Arc::from(FIXTURE))) }));
    let r = open_player(Arc::from(FIXTURE), app.audio.player.clone(), file as u64);
    let _ = app.update(Msg::Video(VideoMsg::Opened { file, result: r }));
    assert_eq!(phase(app), Some(&Phase::Playing));
}

#[tokio::test]
async fn open_shows_the_viewer_and_starts_downloading() {
    let (mut app, peer, v) = boot(&[1000]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    assert!(matches!(app.overlay, Some(Overlay::Video { .. })));
    assert_eq!(phase(&app), Some(&Phase::Downloading));
}

#[tokio::test]
async fn loaded_then_opened_reaches_playing_with_frames_and_audio_clock() {
    let (mut app, peer, v) = boot(&[1000]).await;
    let file = file_of(&v[0]);
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file, result: Ok(VideoBytes(Arc::from(FIXTURE))) }));
    assert_eq!(phase(&app), Some(&Phase::Opening));
    let r = open_player(Arc::from(FIXTURE), app.audio.player.clone(), file as u64);
    assert!(r.is_ok(), "el MP4 con H.264 + AAC se abre");
    let _ = app.update(Msg::Video(VideoMsg::Opened { file, result: r }));
    assert_eq!(phase(&app), Some(&Phase::Playing));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.frame.is_some()));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.status.position_ms > 0));
}

#[tokio::test]
async fn the_fixture_has_audio_that_symphonia_can_open() {
    let info = tc_video::VideoStream::open(Arc::from(FIXTURE), 64).unwrap().info();
    assert!(info.has_audio && info.duration_ms >= 900);
    let a = tc_audio::decode::open(Arc::from(FIXTURE), Some("video/mp4")).expect("symphonia elige la pista de audio");
    assert!(a.duration().is_some_and(|d| d >= Duration::from_millis(900)));
}

#[tokio::test]
async fn close_in_every_phase_and_late_results_are_ignored() {
    let (mut app, peer, v) = boot(&[1000]).await;
    let file = file_of(&v[0]);
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::Close));
    assert!(app.overlay.is_none() && app.video.session.is_none());
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file, result: Ok(VideoBytes(Arc::from(FIXTURE))) }));
    let r = open_player(Arc::from(FIXTURE), app.audio.player.clone(), file as u64);
    let _ = app.update(Msg::Video(VideoMsg::Opened { file, result: r }));
    assert!(app.video.session.is_none() && app.overlay.is_none(), "lo que llega tarde no abre nada");
    playing(&mut app, peer, &v[0]);
    let _ = app.update(Msg::Video(VideoMsg::Close));
    assert!(app.video.session.is_none());
}

#[tokio::test]
async fn a_second_open_replaces_the_first() {
    let (mut app, peer, v) = boot(&[1000, 2000]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[1].id }));
    assert_eq!(app.video.session.as_ref().map(|s| s.msg), Some(v[1].id));
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file: file_of(&v[0]), result: Ok(VideoBytes(Arc::from(FIXTURE))) }));
    assert_eq!(phase(&app), Some(&Phase::Downloading), "la respuesta del primero se descarta");
}

#[tokio::test]
async fn too_big_goes_straight_to_the_external_exit() {
    let (mut app, peer, v) = boot(&[MAX_VIDEO_BYTES + 1]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    assert!(matches!(phase(&app), Some(Phase::Failed { external: true, .. })));
}

#[tokio::test]
async fn unsupported_or_broken_files_offer_the_external_exit() {
    assert!(matches!(open_player(Arc::from(&b"basura"[..]), Player::with_output(|| Box::new(NullOutput::default())), 1), Err(f) if f.external));
    let (mut app, peer, v) = boot(&[1000]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file: file_of(&v[0]), result: Ok(VideoBytes(Arc::from(&b"basura"[..]))) }));
    let fail = open_player(Arc::from(&b"basura"[..]), app.audio.player.clone(), 1).err().unwrap();
    let _ = app.update(Msg::Video(VideoMsg::Opened { file: file_of(&v[0]), result: Err(fail) }));
    match phase(&app) {
        Some(Phase::Failed { text, external: true }) => assert!(text.contains("formato"), "{text}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn download_failure_can_be_retried() {
    let (mut app, peer, v) = boot(&[1000]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file: file_of(&v[0]), result: Err(VideoFail { text: "Sin conexión".into(), external: false }) }));
    assert!(matches!(phase(&app), Some(Phase::Failed { external: false, text }) if text == "Sin conexión"));
    let _ = app.update(Msg::Video(VideoMsg::Retry));
    assert_eq!(phase(&app), Some(&Phase::Downloading));
}

#[tokio::test]
async fn pause_seek_and_step_reach_the_player() {
    let (mut app, peer, v) = boot(&[1000]).await;
    playing(&mut app, peer, &v[0]);
    let _ = app.update(Msg::Video(VideoMsg::TogglePause));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.status.state == tc_video::PlayState::Paused));
    let _ = app.update(Msg::Video(VideoMsg::Seek(0.5)));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| (400..=600).contains(&s.status.position_ms)));
    assert!((app.video_fraction() - 0.5).abs() < 0.1);
    let _ = app.update(Msg::Video(VideoMsg::Seek(7.0)));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.status.position_ms >= 900));
    let _ = app.update(Msg::Video(VideoMsg::SeekBy(-5)));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.status.position_ms <= 50));
    // Reanudar desde pausa, y al final «play» vuelve a empezar.
    let _ = app.update(Msg::Video(VideoMsg::TogglePause));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.status.state == tc_video::PlayState::Ended));
    let _ = app.update(Msg::Video(VideoMsg::TogglePause));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.status.state == tc_video::PlayState::Playing));
}

#[tokio::test]
async fn external_closes_the_viewer() {
    let (mut app, peer, v) = boot(&[MAX_VIDEO_BYTES + 1]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::External));
    assert!(app.overlay.is_none() && app.video.session.is_none());
}

#[tokio::test]
async fn escape_closes_the_viewer() {
    let (mut app, peer, v) = boot(&[1000]).await;
    playing(&mut app, peer, &v[0]);
    let _ = app.update(Msg::Escape);
    assert!(app.overlay.is_none() && app.video.session.is_none());
}

#[tokio::test]
async fn opening_a_video_stops_the_audio_in_progress() {
    let (mut app, peer, v) = boot(&[1000]).await;
    app.audio.current = Some((peer, v[0].id, 1));
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    assert!(app.audio.current.is_none());
}

// --- vista ---

#[tokio::test]
async fn clicking_a_media_opens_the_right_viewer() {
    use crate::view::conversation::viewer_msg;
    let (_, peer, v) = boot(&[1000]).await;
    assert!(matches!(viewer_msg(peer, &v[0]), Some(Msg::Video(VideoMsg::Open { .. }))));
    let mut photo = v[0].clone();
    photo.media.as_mut().unwrap().kind = MediaKind::Photo;
    assert!(matches!(viewer_msg(peer, &photo), Some(Msg::OpenPhoto { .. })));
    let mut gif = v[0].clone();
    gif.media.as_mut().unwrap().kind = MediaKind::Gif;
    assert!(viewer_msg(peer, &gif).is_none());
    let mut nofile = v[0].clone();
    nofile.media.as_mut().unwrap().file = None;
    assert!(viewer_msg(peer, &nofile).is_none());
    let mut local = v[0].clone();
    local.id = MsgId(-5); // los envíos aún sin confirmar llevan un id local (<= 0)
    assert!(viewer_msg(peer, &local).is_none());
}

#[test]
fn clock_formats_minutes_and_hours() {
    use crate::view::video::format_clock;
    assert_eq!(format_clock(0), "0:00");
    assert_eq!(format_clock(59_999), "0:59");
    assert_eq!(format_clock(61_000), "1:01");
    assert_eq!(format_clock(3_600_000), "1:00:00");
}

#[tokio::test]
async fn every_phase_builds_its_view() {
    let (mut app, peer, v) = boot(&[1000, MAX_VIDEO_BYTES + 1]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.view(); // descargando
    let file = file_of(&v[0]);
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file, result: Ok(VideoBytes(Arc::from(FIXTURE))) }));
    let _ = app.view(); // abriendo
    let r = open_player(Arc::from(FIXTURE), app.audio.player.clone(), file as u64);
    let _ = app.update(Msg::Video(VideoMsg::Opened { file, result: r }));
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.frame.is_some()));
    let _ = app.view(); // reproduciendo
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[1].id }));
    let _ = app.view(); // error con salida externa
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file, result: Err(VideoFail { text: "Sin conexión".into(), external: false }) }));
    let _ = app.view(); // error con reintento
}


// --- correcciones de la revisión final ---

#[test]
fn the_size_limit_matches_the_backend_and_backend_refusals_offer_the_external_exit() {
    assert_eq!(MAX_VIDEO_BYTES, 128 * 1024 * 1024, "el backend no baja documentos de más de 128 MB a memoria");
    assert!(fail_from_backend(&BackendError::InvalidInput("media")).external);
    assert!(!fail_from_backend(&BackendError::Network).external);
}

#[tokio::test]
async fn a_download_refused_by_the_backend_goes_to_the_external_exit() {
    let (mut app, peer, v) = boot(&[1000]).await;
    let _ = app.update(Msg::Video(VideoMsg::Open { peer, msg: v[0].id }));
    let _ = app.update(Msg::Video(VideoMsg::Loaded { file: file_of(&v[0]), result: Err(fail_from_backend(&BackendError::InvalidInput("media"))) }));
    assert!(matches!(phase(&app), Some(Phase::Failed { external: true, .. })));
}

#[tokio::test]
async fn logging_out_stops_the_video() {
    let (mut app, peer, v) = boot(&[1000]).await;
    playing(&mut app, peer, &v[0]);
    let _ = app.back_to_login();
    assert!(app.video.session.is_none() && app.overlay.is_none());
}

#[tokio::test]
async fn clicking_the_picture_does_not_close_the_viewer_but_the_backdrop_does() {
    use iced::Point;
    let (mut app, peer, v) = boot(&[1000]).await;
    playing(&mut app, peer, &v[0]);
    tick_until(&mut app, |a| a.video.session.as_ref().is_some_and(|s| s.frame.is_some()));
    let _ = app.update(Msg::Frame(Instant::now()));
    for i in 1..=120u64 {
        let _ = app.update(Msg::Frame(Instant::now() + Duration::from_millis(16 * i)));
    }
    let click_at = |app: &App, p: Point| -> Vec<Msg> {
        let settings = iced::Settings {
            fonts: tc_theme::fonts::BUNDLED.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect(),
            default_font: crate::style::ui_font(),
            ..iced::Settings::default()
        };
        let mut sim = iced_test::Simulator::with_size(settings, (1240.0, 800.0), app.view());
        sim.point_at(p);
        let _ = sim.simulate(iced_test::simulator::click());
        sim.into_messages().collect()
    };
    let closes = |m: &[Msg]| m.iter().any(|m| matches!(m, Msg::CloseOverlay));
    assert!(!closes(&click_at(&app, Point::new(620.0, 400.0))), "clic en el fotograma");
    assert!(!closes(&click_at(&app, Point::new(620.0, 748.0))), "clic en la barra de controles");
    assert!(closes(&click_at(&app, Point::new(60.0, 300.0))), "clic en el fondo");
}
