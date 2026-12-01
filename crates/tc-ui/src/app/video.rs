//! Visor de vídeo (ADR-0016): descarga entera con progreso, apertura del reproductor de `tc-video`
//! fuera del hilo de la UI y control (play/pausa, salto, ±5 s, cerrar). La imagen la saca un hilo de
//! `tc_video::VideoPlayer`; aquí solo se sondea con un reloj de 33 ms mientras el visor está abierto.
//! El sonido va por el `tc_audio::Player` de la app (un solo sonido a la vez).
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::Task;
use tc_audio::{PlaybackState, Player};
use tc_core::*;
use tc_video::{AudioSync, PlayState, PlayStatus, VideoError, VideoPlayer, VideoStream};

use crate::app::{App, Msg, Overlay, error_text};

/// Más grande que esto no se lee a memoria (es el límite del backend): se ofrece abrirlo con el sistema.
pub const MAX_VIDEO_BYTES: u64 = 128 * 1024 * 1024;
/// Lado mayor de los fotogramas que se piden al decodificador.
pub const MAX_SIDE: u32 = 1280;
/// Cada cuánto se sondea el reproductor.
pub const VIDEO_TICK: Duration = Duration::from_millis(33);
/// Segundos que saltan las flechas.
pub const STEP_SECS: i32 = 5;

/// Bytes del archivo. `Debug` no los vuelca.
#[derive(Clone)]
pub struct VideoBytes(pub Arc<[u8]>);

impl std::fmt::Debug for VideoBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VideoBytes({} B)", self.0.len())
    }
}

/// Reproductor recién abierto, de camino a la sesión (el mensaje debe ser `Clone`).
#[derive(Clone)]
pub struct VideoHandle(Arc<Mutex<Option<VideoPlayer>>>);

impl std::fmt::Debug for VideoHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VideoHandle")
    }
}

/// Por qué no se pudo abrir y si tiene sentido ofrecer «Abrir con el sistema».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFail {
    pub text: String,
    pub external: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Downloading,
    Opening,
    Playing,
    Failed { text: String, external: bool },
}

pub struct Session {
    pub peer: PeerRef,
    pub msg: MsgId,
    pub file: i64,
    pub phase: Phase,
    player: Option<VideoPlayer>,
    /// Último fotograma recibido.
    pub frame: Option<iced::widget::image::Handle>,
    pub frame_size: (u32, u32),
    pub status: PlayStatus,
}

#[derive(Default)]
pub struct VideoUi {
    pub session: Option<Session>,
}

#[derive(Debug, Clone)]
pub enum VideoMsg {
    Open { peer: PeerRef, msg: MsgId },
    Loaded { file: i64, result: Result<VideoBytes, VideoFail> },
    Opened { file: i64, result: Result<VideoHandle, VideoFail> },
    /// Reloj mientras el visor está abierto.
    Tick,
    TogglePause,
    /// Salto a una fracción (0..=1) de la duración.
    Seek(f32),
    /// Salto relativo, en segundos.
    SeekBy(i32),
    Close,
    /// «Abrir con el sistema»: descarga a la carpeta de descargas y la abre.
    External,
    Retry,
}

/// El audio del vídeo sale por el reproductor de la app; su posición manda en la imagen.
struct PlayerSync {
    player: Player,
    key: u64,
    bytes: Arc<[u8]>,
}

impl AudioSync for PlayerSync {
    fn start(&mut self, at: Duration) {
        self.player.play(self.key, self.bytes.clone(), Some("video/mp4".into()), at, 1.0);
    }
    fn set_paused(&mut self, paused: bool) {
        self.player.set_paused(paused);
    }
    fn position(&self) -> Option<Duration> {
        self.player.status().filter(|s| s.key == self.key && matches!(s.state, PlaybackState::Playing | PlaybackState::Paused)).map(|s| s.position)
    }
    fn stop(&mut self) {
        if self.player.status().is_some_and(|s| s.key == self.key) {
            self.player.stop();
        }
    }
}

/// Un fallo de descarga: si el backend se niega (archivo demasiado grande), mejor abrirlo fuera.
pub fn fail_from_backend(e: &BackendError) -> VideoFail {
    VideoFail { text: error_text(e), external: matches!(e, BackendError::InvalidInput(_)) }
}

fn fail_of(e: &VideoError) -> VideoFail {
    tracing::debug!(error = %e, "vídeo no reproducible");
    VideoFail { text: "Parlo no reproduce este formato todavía.".into(), external: true }
}

/// Abre el reproductor (bloqueante: llamar con `spawn_blocking`).
pub fn open_player(bytes: Arc<[u8]>, player: Player, key: u64) -> Result<VideoHandle, VideoFail> {
    let stream = VideoStream::open(bytes.clone(), MAX_SIDE).map_err(|e| fail_of(&e))?;
    let audio = stream.info().has_audio.then(|| Box::new(PlayerSync { player, key, bytes }) as Box<dyn AudioSync>);
    Ok(VideoHandle(Arc::new(Mutex::new(Some(VideoPlayer::spawn(stream, audio))))))
}

impl VideoUi {
    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }
    /// ¿Hay que sondear el reproductor (abriéndose o reproduciendo)?
    pub fn needs_tick(&self) -> bool {
        self.session.as_ref().is_some_and(|s| matches!(s.phase, Phase::Playing))
    }
}

impl App {
    /// Posición actual como fracción de la duración (0..=1).
    pub fn video_fraction(&self) -> f32 {
        self.video.session.as_ref().map_or(0.0, |s| if s.status.duration_ms == 0 { 0.0 } else { (s.status.position_ms as f32 / s.status.duration_ms as f32).clamp(0.0, 1.0) })
    }

    pub(crate) fn video_subscriptions(&self) -> Vec<iced::Subscription<Msg>> {
        if self.video.needs_tick() { vec![iced::time::every(VIDEO_TICK).map(|_| Msg::Video(VideoMsg::Tick))] } else { Vec::new() }
    }

    /// Cierra el visor y para imagen y sonido.
    pub(crate) fn video_close(&mut self) {
        if self.video.session.take().is_some() && matches!(self.overlay, Some(Overlay::Video { .. })) {
            self.overlay = None;
        }
    }

    fn video_message(&self, peer: PeerRef, msg: MsgId) -> Option<(&Media, &FileRef)> {
        let m = self.conv.as_ref().filter(|c| c.peer == peer)?.find(msg).filter(|m| !crate::conv::is_local(m))?;
        let md = m.media.as_ref().filter(|md| md.kind == MediaKind::Video)?;
        Some((md, md.file.as_ref()?))
    }

    pub(crate) fn on_video(&mut self, m: VideoMsg) -> Task<Msg> {
        match m {
            VideoMsg::Open { peer, msg } => self.video_open(peer, msg),
            VideoMsg::Retry => match self.video.session.as_ref().map(|s| (s.peer, s.msg)) {
                Some((peer, msg)) => self.video_open(peer, msg),
                None => Task::none(),
            },
            VideoMsg::Loaded { file, result } => {
                self.downloads.remove(&file);
                let Some(s) = self.video.session.as_mut().filter(|s| s.file == file && s.phase == Phase::Downloading) else { return Task::none() };
                match result {
                    Err(f) => {
                        s.phase = Phase::Failed { text: f.text, external: f.external };
                        Task::none()
                    }
                    Ok(VideoBytes(bytes)) => {
                        s.phase = Phase::Opening;
                        let player = self.audio.player.clone();
                        Task::perform(
                            async move {
                                match tokio::runtime::Handle::try_current() {
                                    Ok(h) => h.spawn_blocking(move || open_player(bytes, player, file as u64)).await.unwrap_or_else(|_| Err(VideoFail { text: "No se pudo abrir el vídeo.".into(), external: true })),
                                    Err(_) => Err(VideoFail { text: "No se pudo abrir el vídeo.".into(), external: true }),
                                }
                            },
                            move |result| Msg::Video(VideoMsg::Opened { file, result }),
                        )
                    }
                }
            }
            VideoMsg::Opened { file, result } => {
                let reduced = self.anim.pref.is_reduced();
                let Some(s) = self.video.session.as_mut().filter(|s| s.file == file && s.phase == Phase::Opening) else { return Task::none() };
                match result {
                    Err(f) => s.phase = Phase::Failed { text: f.text, external: f.external },
                    Ok(h) => {
                        let player = h.0.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(p) = &player {
                            if reduced {
                                p.set_paused(true);
                            }
                            s.status = p.status();
                        }
                        s.player = player;
                        s.phase = if s.player.is_some() { Phase::Playing } else { Phase::Failed { text: "No se pudo abrir el vídeo.".into(), external: true } };
                    }
                }
                Task::none()
            }
            VideoMsg::Tick => {
                if let Some(s) = self.video.session.as_mut()
                    && let Some(p) = &s.player
                {
                    s.status = p.status();
                    if let Some(f) = p.take_frame() {
                        s.frame_size = (f.width, f.height);
                        s.frame = Some(iced::widget::image::Handle::from_rgba(f.width, f.height, f.rgba));
                    }
                }
                Task::none()
            }
            VideoMsg::TogglePause => {
                if let Some(s) = self.video.session.as_mut()
                    && let Some(p) = &s.player
                {
                    match p.status().state {
                        PlayState::Playing => p.set_paused(true),
                        PlayState::Paused => p.set_paused(false),
                        PlayState::Ended => {
                            p.seek(0);
                            p.set_paused(false);
                        }
                    }
                    s.status = p.status();
                }
                Task::none()
            }
            VideoMsg::Seek(f) => {
                if let Some(s) = self.video.session.as_mut()
                    && let Some(p) = &s.player
                {
                    let ms = (f.clamp(0.0, 1.0) * s.status.duration_ms as f32) as u32;
                    p.seek(ms);
                    s.status.position_ms = ms;
                }
                Task::none()
            }
            VideoMsg::SeekBy(secs) => {
                if let Some(s) = self.video.session.as_ref().filter(|s| s.player.is_some()) {
                    let to = (i64::from(s.status.position_ms) + i64::from(secs) * 1000).clamp(0, i64::from(s.status.duration_ms));
                    let f = if s.status.duration_ms == 0 { 0.0 } else { to as f32 / s.status.duration_ms as f32 };
                    return self.on_video(VideoMsg::Seek(f));
                }
                Task::none()
            }
            VideoMsg::Close => {
                self.video_close();
                Task::none()
            }
            VideoMsg::External => {
                let Some(msg) = self.video.session.as_ref().map(|s| s.msg) else { return Task::none() };
                self.video_close();
                self.update(Msg::Dl(crate::app::downloads::DlMsg::Start(msg)))
            }
        }
    }

    fn video_open(&mut self, peer: PeerRef, msg: MsgId) -> Task<Msg> {
        if self.conv.as_ref().is_none_or(|c| c.peer != peer) {
            return Task::none();
        }
        let Some((md, file)) = self.video_message(peer, msg) else { return Task::none() };
        let (fref, id, size) = (file.clone(), file.id, md.size_bytes.max(file.size_bytes));
        // Un solo sonido a la vez: lo que sonara se para; la sesión anterior se suelta.
        self.audio.player.stop();
        self.audio.current = None;
        self.audio.clear_pending();
        self.video.session = None;
        self.overlay = Some(Overlay::Video { peer, msg });
        self.open_overlay_anim();
        let mut s = Session { peer, msg, file: id, phase: Phase::Downloading, player: None, frame: None, frame_size: (0, 0), status: PlayStatus { state: PlayState::Playing, position_ms: 0, duration_ms: 0 } };
        if size > MAX_VIDEO_BYTES {
            s.phase = Phase::Failed { text: "Este vídeo es demasiado grande para reproducirlo aquí.".into(), external: true };
            self.video.session = Some(s);
            return Task::none();
        }
        self.video.session = Some(s);
        let Some(backend) = self.chat_backend() else { return Task::none() };
        Task::perform(
            async move { backend.download_media(peer, msg, fref, MediaVariant::Full).await.map(|b| VideoBytes(Arc::from(b))).map_err(|e| fail_from_backend(&e)) },
            move |result| Msg::Video(VideoMsg::Loaded { file: id, result }),
        )
    }
}
