//! Reproductor de vídeo (ADR-0016): un hilo que saca fotogramas de un [`VideoStream`] a su hora.
//!
//! El reloj lo manda el audio si lo hay ([`AudioSync::position`]); si no hay audio, o aún no está
//! listo (`None`), manda el reloj de pared. La UI no recibe por canal: sondea [`VideoPlayer::take_frame`]
//! y [`VideoPlayer::status`] con su propio reloj, así que no hay colas que crezcan.
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::stream::{VideoFrame, VideoStream};

/// Los fotogramas con más retraso que esto no se enseñan (se alcanza al reloj).
const LATE_MS: u64 = 100;
/// Máxima espera entre comprobaciones de pausa/salto/parada.
const SLICE: Duration = Duration::from_millis(10);

/// El audio que acompaña al vídeo (lo implementa quien tenga un reproductor de sonido).
pub trait AudioSync: Send {
    /// Empieza (o reanuda desde cero) a sonar en `at`.
    fn start(&mut self, at: Duration);
    fn set_paused(&mut self, paused: bool);
    /// Posición actual del sonido; `None` si aún no suena (abriéndose) o no se pudo abrir.
    fn position(&self) -> Option<Duration>;
    fn stop(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayStatus {
    pub state: PlayState,
    pub position_ms: u32,
    pub duration_ms: u32,
}

struct Shared {
    paused: bool,
    ended: bool,
    stop: bool,
    seek: Option<u32>,
    position_ms: u32,
    frame: Option<VideoFrame>,
}

struct Inner {
    s: Mutex<Shared>,
    cv: Condvar,
    duration_ms: u32,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct VideoPlayer {
    inner: Arc<Inner>,
    thread: Option<JoinHandle<()>>,
}

impl VideoPlayer {
    /// Arranca reproduciendo desde el principio.
    pub fn spawn(stream: VideoStream, audio: Option<Box<dyn AudioSync>>) -> VideoPlayer {
        let inner = Arc::new(Inner {
            s: Mutex::new(Shared { paused: false, ended: false, stop: false, seek: None, position_ms: 0, frame: None }),
            cv: Condvar::new(),
            duration_ms: stream.info().duration_ms,
        });
        let i2 = inner.clone();
        let thread = std::thread::Builder::new().name("parlo-video".into()).spawn(move || run(i2, stream, audio)).ok();
        VideoPlayer { inner, thread }
    }

    pub fn set_paused(&self, paused: bool) {
        self.inner.lock().paused = paused;
        self.inner.cv.notify_all();
    }

    /// Salta a `ms` (se recorta a la duración). Al terminar, el siguiente `take_frame` trae ese punto.
    pub fn seek(&self, ms: u32) {
        self.inner.lock().seek = Some(ms.min(self.inner.duration_ms));
        self.inner.cv.notify_all();
    }

    pub fn status(&self) -> PlayStatus {
        let s = self.inner.lock();
        let state = if s.ended {
            PlayState::Ended
        } else if s.paused {
            PlayState::Paused
        } else {
            PlayState::Playing
        };
        PlayStatus { state, position_ms: if s.ended { self.inner.duration_ms } else { s.position_ms }, duration_ms: self.inner.duration_ms }
    }

    /// El último fotograma pendiente de enseñar (una sola vez).
    pub fn take_frame(&self) -> Option<VideoFrame> {
        self.inner.lock().frame.take()
    }
}

impl Drop for VideoPlayer {
    /// No espera al hilo (se suelta desde la UI): él ve `stop`, para el audio y acaba solo.
    fn drop(&mut self) {
        self.inner.lock().stop = true;
        self.inner.cv.notify_all();
        drop(self.thread.take());
    }
}

/// Reloj del vídeo: audio si responde; si no, pared desde la última referencia.
struct Clock {
    base: Instant,
    base_ms: u64,
}

impl Clock {
    fn at(ms: u32) -> Clock {
        Clock { base: Instant::now(), base_ms: u64::from(ms) }
    }
    fn now_ms(&self, audio: &Option<Box<dyn AudioSync>>) -> u64 {
        match audio.as_ref().and_then(|a| a.position()) {
            Some(p) => p.as_millis() as u64,
            None => self.base_ms + self.base.elapsed().as_millis() as u64,
        }
    }
}

fn run(inner: Arc<Inner>, mut stream: VideoStream, mut audio: Option<Box<dyn AudioSync>>) {
    let mut clock = Clock::at(0);
    if let Some(a) = audio.as_mut() {
        a.start(Duration::ZERO);
    }
    let mut was_paused = false;
    // Tras un salto con pausa se enseña un fotograma aunque esté en pausa.
    let mut show_one = false;
    let mut pending: Option<VideoFrame> = None;
    loop {
        {
            let mut s = inner.lock();
            if s.stop {
                break;
            }
            if let Some(ms) = s.seek.take() {
                drop(s);
                let _ = stream.seek(ms);
                pending = None;
                clock = Clock::at(ms);
                if let Some(a) = audio.as_mut() {
                    a.start(Duration::from_millis(u64::from(ms)));
                }
                let mut s = inner.lock();
                s.ended = false;
                s.position_ms = ms;
                was_paused = false;
                show_one = true;
                if s.paused
                    && let Some(a) = audio.as_mut()
                {
                    a.set_paused(true);
                    was_paused = true;
                }
                continue;
            }
            if s.ended || (s.paused && !show_one) {
                if s.paused && !was_paused {
                    was_paused = true;
                    if let Some(a) = audio.as_mut() {
                        a.set_paused(true);
                    }
                }
                drop(inner.cv.wait(s).unwrap_or_else(|e| e.into_inner()));
                continue;
            }
            if was_paused && !s.paused {
                was_paused = false;
                clock = Clock::at(s.position_ms);
                if let Some(a) = audio.as_mut() {
                    a.set_paused(false);
                }
            }
        }
        let frame = match pending.take() {
            Some(f) => f,
            None => match stream.next_frame() {
                Ok(Some(f)) => f,
                // Fin del vídeo (o un error que no deja seguir): terminado.
                Ok(None) | Err(_) => {
                    let mut s = inner.lock();
                    s.ended = true;
                    if let Some(a) = audio.as_mut() {
                        a.stop();
                    }
                    continue;
                }
            },
        };
        if !show_one {
            // Espera a su hora, atenta a pausa, salto y parada.
            loop {
                let now = clock.now_ms(&audio);
                let pts = u64::from(frame.pts_ms);
                let s = inner.lock();
                if s.stop || s.seek.is_some() || s.paused {
                    drop(s);
                    pending = Some(frame.clone());
                    break;
                }
                if now >= pts {
                    break;
                }
                let wait = Duration::from_millis((pts - now).min(SLICE.as_millis() as u64));
                drop(inner.cv.wait_timeout(s, wait).unwrap_or_else(|e| e.into_inner()));
            }
            if pending.is_some() {
                continue;
            }
            if clock.now_ms(&audio) > u64::from(frame.pts_ms) + LATE_MS {
                // Muy tarde: no se enseña, se alcanza al reloj.
                inner.lock().position_ms = frame.pts_ms;
                continue;
            }
        }
        show_one = false;
        let mut s = inner.lock();
        s.position_ms = frame.pts_ms;
        s.frame = Some(frame);
    }
    if let Some(a) = audio.as_mut() {
        a.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testmux::{encode_mp4_gop, solid};

    fn stream(n: u8) -> VideoStream {
        let frames: Vec<Vec<u8>> = (0..n).map(|k| solid(32, 32, [k.wrapping_mul(9), 90, 200])).collect();
        VideoStream::open(Arc::from(encode_mp4_gop(32, 32, &frames, 100, 0)), 64).unwrap()
    }

    #[derive(Default)]
    struct FakeState {
        pos: Option<Duration>,
        starts: Vec<Duration>,
        paused: bool,
        stopped: bool,
        stop_delay: Duration,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<FakeState>>);

    impl AudioSync for Fake {
        fn start(&mut self, at: Duration) {
            self.0.lock().unwrap().starts.push(at);
        }
        fn set_paused(&mut self, p: bool) {
            self.0.lock().unwrap().paused = p;
        }
        fn position(&self) -> Option<Duration> {
            self.0.lock().unwrap().pos
        }
        fn stop(&mut self) {
            let delay = self.0.lock().unwrap().stop_delay;
            std::thread::sleep(delay);
            self.0.lock().unwrap().stopped = true;
        }
    }

    fn wait_for(p: &VideoPlayer, what: impl Fn(&PlayStatus) -> bool) -> PlayStatus {
        let t = Instant::now();
        loop {
            let st = p.status();
            if what(&st) {
                return st;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "tiempo agotado: {st:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn plays_the_whole_clip_on_the_wall_clock_and_ends() {
        let t = Instant::now();
        let p = VideoPlayer::spawn(stream(6), None);
        let st = wait_for(&p, |s| s.state == PlayState::Ended);
        let took = t.elapsed();
        assert!(took >= Duration::from_millis(450) && took < Duration::from_secs(3), "dura ≈ 0,6 s: {took:?}");
        assert_eq!((st.position_ms, st.duration_ms), (600, 600));
    }

    #[test]
    fn pause_freezes_the_position_and_resume_continues() {
        let p = VideoPlayer::spawn(stream(8), None);
        wait_for(&p, |s| s.position_ms >= 100);
        p.set_paused(true);
        std::thread::sleep(Duration::from_millis(120));
        let a = p.status();
        std::thread::sleep(Duration::from_millis(300));
        let b = p.status();
        assert_eq!((a.state, a.position_ms), (PlayState::Paused, b.position_ms), "congelado");
        p.set_paused(false);
        wait_for(&p, |s| s.state == PlayState::Ended);
    }

    #[test]
    fn seek_while_paused_shows_that_point() {
        let p = VideoPlayer::spawn(stream(8), None);
        p.set_paused(true);
        p.seek(400);
        let t = Instant::now();
        let f = loop {
            if let Some(f) = p.take_frame().filter(|f| f.pts_ms == 400) {
                break f;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "sin fotograma tras el salto");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(f.pts_ms, 400);
        let st = p.status();
        assert_eq!((st.state, st.position_ms), (PlayState::Paused, 400));
    }

    #[test]
    fn video_follows_the_audio_clock() {
        let fake = Fake::default();
        fake.0.lock().unwrap().pos = Some(Duration::ZERO);
        let p = VideoPlayer::spawn(stream(8), Some(Box::new(fake.clone())));
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(p.status().position_ms, 0, "con el audio parado en 0 el vídeo no avanza");
        fake.0.lock().unwrap().pos = Some(Duration::from_millis(500));
        wait_for(&p, |s| s.position_ms >= 400);
        p.seek(200);
        let t = Instant::now();
        while fake.0.lock().unwrap().starts.len() < 2 {
            assert!(t.elapsed() < Duration::from_secs(5), "el audio no se recolocó");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fake.0.lock().unwrap().starts, [Duration::ZERO, Duration::from_millis(200)], "el audio se recoloca tras el salto");
    }

    #[test]
    fn audio_without_a_position_falls_back_to_the_wall_clock() {
        let fake = Fake::default();
        let p = VideoPlayer::spawn(stream(6), Some(Box::new(fake)));
        wait_for(&p, |s| s.state == PlayState::Ended);
    }

    #[test]
    fn dropping_does_not_block_and_the_thread_stops_the_audio() {
        let fake = Fake::default();
        fake.0.lock().unwrap().stop_delay = Duration::from_millis(400);
        let p = VideoPlayer::spawn(stream(40), Some(Box::new(fake.clone())));
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        drop(p);
        assert!(t.elapsed() < Duration::from_millis(150), "soltar el reproductor no espera al hilo: {:?}", t.elapsed());
        let t = Instant::now();
        while !fake.0.lock().unwrap().stopped {
            assert!(t.elapsed() < Duration::from_secs(5), "el hilo no paró el audio");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn after_the_end_seek_and_play_start_again() {
        let p = VideoPlayer::spawn(stream(4), None);
        wait_for(&p, |s| s.state == PlayState::Ended);
        p.seek(0);
        p.set_paused(false);
        wait_for(&p, |s| s.state == PlayState::Playing);
        wait_for(&p, |s| s.state == PlayState::Ended);
    }
}
