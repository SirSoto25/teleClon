//! Lectura de vídeo en streaming (ADR-0016): un fotograma cada vez, en orden de presentación, con
//! saltos a un punto. A diferencia de [`crate::decode_mp4`] (los GIF: todo el clip en memoria), aquí
//! solo vive el fotograma en curso, así que sirve para vídeos largos.
use std::collections::VecDeque;
use std::sync::Arc;

use image::RgbaImage;
use image::imageops::FilterType;
use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;

use crate::VideoError;
use crate::mp4::{self, Track};
use crate::plan;

/// Datos del vídeo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
    pub has_audio: bool,
}

/// Un fotograma listo para pintar (RGBA8, `width * height * 4` bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFrame {
    pub pts_ms: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Lado máximo que se acepta pedir (más allá no tiene sentido y acotaría mal la memoria).
const MAX_SIDE_CAP: u32 = 4096;

pub struct VideoStream {
    file: Arc<[u8]>,
    track: Track,
    info: VideoInfo,
    dec: Decoder,
    out: Out,
    /// Muestras (en orden de decodificación) en orden de presentación: `rank[i]` = posición de la muestra `i`.
    rank: Vec<usize>,
    /// Siguiente muestra por decodificar.
    next_sample: usize,
    started: bool,
    flushed: bool,
    last_error: Option<String>,
}

/// Lo que se rellena al salir fotogramas del decodificador (aparte de él para poder prestar ambos).
struct Out {
    max_side: u32,
    /// Instante de presentación (ms) del fotograma número `k` en orden de presentación.
    pts_ms: Vec<u32>,
    /// Cuántos fotogramas ha dado ya el decodificador desde el último arranque, y de qué posición de
    /// presentación parte (la de la muestra desde la que se arrancó).
    produced: usize,
    base_rank: usize,
    /// Los fotogramas con instante menor que esto se decodifican pero no se convierten (tras un salto).
    skip_until_ms: u32,
    queue: VecDeque<VideoFrame>,
}

fn new_decoder() -> Result<Decoder, VideoError> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    Decoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| VideoError::Decode(e.to_string()))
}

impl VideoStream {
    /// Abre el MP4 (primera pista H.264). `max_side`: lado mayor de los fotogramas que se entregan.
    pub fn open(bytes: Arc<[u8]>, max_side: u32) -> Result<VideoStream, VideoError> {
        let track = mp4::parse(&bytes)?;
        let scale = u64::from(track.timescale.max(1));
        let to_ms = |t: i64| (t.max(0) as u64).saturating_mul(1000).checked_div(scale).unwrap_or(0).min(u64::from(u32::MAX)) as u32;
        let n = track.samples.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (track.samples[i].dts as i64 + track.samples[i].cts, i));
        let mut rank = vec![0; n];
        for (r, &i) in order.iter().enumerate() {
            rank[i] = r;
        }
        // Con fotogramas B, el primero se presenta con retraso (`ctts`): se cuenta desde el primero.
        let origin = order.first().map_or(0, |&i| track.samples[i].dts as i64 + track.samples[i].cts);
        let pts_ms: Vec<u32> = order.iter().map(|&i| to_ms(track.samples[i].dts as i64 + track.samples[i].cts - origin)).collect();
        let end = track.samples.iter().map(|s| s.dts as i64 + s.cts + i64::from(s.duration)).max().unwrap_or(0) - origin;
        let info = VideoInfo { width: track.width, height: track.height, duration_ms: to_ms(end), has_audio: mp4::has_audio(&bytes) };
        Ok(VideoStream {
            file: bytes,
            track,
            info,
            dec: new_decoder()?,
            out: Out { max_side: max_side.clamp(16, MAX_SIDE_CAP), pts_ms, produced: 0, base_rank: 0, skip_until_ms: 0, queue: VecDeque::new() },
            rank,
            next_sample: 0,
            started: false,
            flushed: false,
            last_error: None,
        })
    }

    pub fn info(&self) -> VideoInfo {
        self.info
    }

    /// Siguiente fotograma en orden de presentación; `None` al terminar.
    pub fn next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError> {
        loop {
            if let Some(f) = self.out.queue.pop_front() {
                return Ok(Some(f));
            }
            if self.next_sample < self.track.samples.len() {
                self.feed_one()?;
            } else if !self.flushed {
                self.flushed = true;
                match self.dec.flush_remaining() {
                    Ok(rest) => {
                        for yuv in &rest {
                            self.out.collect(yuv);
                        }
                    }
                    Err(e) => self.last_error = Some(e.to_string()),
                }
            } else {
                return Ok(None);
            }
        }
    }

    /// Salta a `ms`: al fotograma clave anterior, y avanza sin convertir hasta `ms`.
    pub fn seek(&mut self, ms: u32) -> Result<(), VideoError> {
        let n = self.out.pts_ms.len();
        if n == 0 {
            return Ok(());
        }
        // Posición de presentación pedida: el último fotograma con instante <= ms.
        let want = self.out.pts_ms.partition_point(|&p| p <= ms).saturating_sub(1);
        // Muestra clave más cercana por detrás (en presentación) de la pedida.
        let key = (0..n).filter(|&i| self.track.samples[i].sync && self.rank[i] <= want).max_by_key(|&i| self.rank[i]).unwrap_or(0);
        self.dec = new_decoder()?;
        self.out.queue.clear();
        self.next_sample = key;
        self.out.produced = 0;
        self.out.base_rank = self.rank[key];
        self.out.skip_until_ms = self.out.pts_ms[want];
        self.started = false;
        self.flushed = false;
        Ok(())
    }

    fn feed_one(&mut self) -> Result<(), VideoError> {
        let mut packet = Vec::new();
        if !self.started {
            // Los SPS/PPS van en `avcC`, no en las muestras: se dan delante de la primera tras cada arranque.
            for ps in self.track.sps.iter().chain(&self.track.pps) {
                packet.extend_from_slice(&[0, 0, 0, 1]);
                packet.extend_from_slice(ps);
            }
            self.started = true;
        }
        let s = self.track.samples[self.next_sample];
        self.next_sample += 1;
        let data = self.track.data(&self.file, &s)?;
        mp4::annex_b(data, self.track.length_size, &mut packet)?;
        match self.dec.decode(&packet) {
            Ok(Some(yuv)) => self.out.collect(&yuv),
            Ok(None) => {}
            // Un fotograma dañado se salta; si no sale ninguno en todo el vídeo, se informa al final.
            Err(e) => self.last_error = Some(e.to_string()),
        }
        if self.next_sample >= self.track.samples.len()
            && self.out.produced == 0
            && self.out.queue.is_empty()
            && let Some(e) = self.last_error.take()
        {
            return Err(VideoError::Decode(e));
        }
        Ok(())
    }
}

impl Out {
    fn collect(&mut self, yuv: &DecodedYUV<'_>) {
        let k = self.base_rank + self.produced;
        self.produced += 1;
        let Some(&pts) = self.pts_ms.get(k) else { return };
        if pts < self.skip_until_ms {
            return;
        }
        let (w, h) = yuv.dimensions();
        if w == 0 || h == 0 {
            return;
        }
        let (w32, h32) = (w as u32, h as u32);
        let mut rgba = vec![0u8; w * h * 4];
        yuv.write_rgba8(&mut rgba);
        let (tw, th) = plan::fit(w32, h32, self.max_side);
        let rgba = if (tw, th) == (w32, h32) {
            rgba
        } else {
            let Some(img) = RgbaImage::from_raw(w32, h32, rgba) else { return };
            image::imageops::resize(&img, tw, th, FilterType::Triangle).into_raw()
        };
        self.queue.push_back(VideoFrame { pts_ms: pts, width: tw, height: th, rgba });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4;
    use crate::testmux::{encode_mp4, encode_mp4_gop, solid, with_audio_track};

    const HIGH_BFRAMES: &[u8] = include_bytes!("../tests/fixtures/high_bframes_64x48.mp4");

    fn clip(n: u8, gop: usize) -> Arc<[u8]> {
        let frames: Vec<Vec<u8>> = (0..n).map(|k| solid(64, 48, [k.wrapping_mul(9), 90, 200 - k.wrapping_mul(7)])).collect();
        Arc::from(encode_mp4_gop(64, 48, &frames, 100, gop))
    }

    fn all(s: &mut VideoStream) -> Vec<VideoFrame> {
        std::iter::from_fn(|| s.next_frame().unwrap()).collect()
    }

    #[test]
    fn stss_marks_only_key_samples_and_absent_means_all() {
        let t = mp4::parse(&clip(8, 4)).unwrap();
        assert_eq!(t.samples.iter().map(|s| s.sync).collect::<Vec<_>>(), [true, false, false, false, true, false, false, false]);
        let dummy = |n: u8| crate::testmux::MuxSample { avcc: vec![0, 0, 0, 1, n], duration: 40, cts: 0 };
        let plain = crate::testmux::mux(16, 16, 1000, &[vec![0x67, 1]], &[vec![0x68, 1]], &[dummy(1), dummy(2), dummy(3)], 2);
        assert!(mp4::parse(&plain).unwrap().samples.iter().all(|s| s.sync), "sin stss todas son claves");
        let one_key = mp4::parse(&encode_mp4(16, 16, &vec![solid(16, 16, [1, 2, 3]); 3], 40)).unwrap();
        assert_eq!(one_key.samples.iter().map(|s| s.sync).collect::<Vec<_>>(), [true, false, false]);
    }

    #[test]
    fn has_audio_only_with_a_sound_track() {
        let v = clip(2, 0);
        assert!(!mp4::has_audio(&v));
        assert!(mp4::has_audio(&with_audio_track(&v)));
        assert!(!mp4::has_audio(b"basura"));
    }

    #[test]
    fn frames_come_in_order_scaled_and_then_none() {
        let mut s = VideoStream::open(clip(6, 0), 32).unwrap();
        let info = s.info();
        assert_eq!((info.width, info.height, info.duration_ms, info.has_audio), (64, 48, 600, false));
        let f = all(&mut s);
        assert_eq!(f.len(), 6);
        assert_eq!(f.iter().map(|f| f.pts_ms).collect::<Vec<_>>(), [0, 100, 200, 300, 400, 500]);
        assert!(f.iter().all(|f| (f.width, f.height, f.rgba.len()) == (32, 24, 32 * 24 * 4)), "reducido al lado máximo");
        assert_eq!(s.next_frame().unwrap(), None, "después del último, siempre None");
    }

    #[test]
    fn b_frames_come_out_in_presentation_order() {
        let mut s = VideoStream::open(Arc::from(HIGH_BFRAMES), 320).unwrap();
        let f = all(&mut s);
        assert_eq!(f.len(), 10);
        assert_eq!(f.iter().map(|f| f.pts_ms).collect::<Vec<_>>(), (0..10).map(|k| k * 100).collect::<Vec<_>>());
        let mean = |f: &VideoFrame| f.rgba.chunks(4).map(|p| u64::from(p[0])).sum::<u64>() / (f.width * f.height) as u64;
        let m: Vec<u64> = f.iter().map(mean).collect();
        assert!(m.windows(2).all(|w| w[0] <= w[1]), "el brillo sube en orden de presentación: {m:?}");
    }

    #[test]
    fn seek_lands_at_or_before_and_extremes_do_not_fail() {
        let mut s = VideoStream::open(clip(12, 4), 64).unwrap();
        s.seek(650).unwrap();
        let first = s.next_frame().unwrap().expect("hay fotograma");
        assert!(first.pts_ms <= 650 && 650 - first.pts_ms < 100 + 1, "el primero tras saltar está justo antes de lo pedido: {}", first.pts_ms);
        let rest = all(&mut s);
        assert_eq!(rest.last().map(|f| f.pts_ms), Some(1100), "sigue hasta el final");
        s.seek(0).unwrap();
        assert_eq!(s.next_frame().unwrap().map(|f| f.pts_ms), Some(0));
        s.seek(u32::MAX).unwrap();
        assert_eq!(s.next_frame().unwrap().map(|f| f.pts_ms), Some(1100), "más allá del final: el último fotograma");
        assert_eq!(s.next_frame().unwrap(), None);
    }

    #[test]
    fn other_codecs_and_garbage_are_errors() {
        let mut hevc = clip(2, 0).to_vec();
        let at = hevc.windows(4).rposition(|w| w == b"avc1").unwrap();
        hevc[at..at + 4].copy_from_slice(b"hvc1");
        assert!(matches!(VideoStream::open(Arc::from(hevc), 64), Err(VideoError::Unsupported(c)) if c == "hvc1"));
        assert!(VideoStream::open(Arc::from(&b""[..]), 64).is_err());
        assert!(VideoStream::open(Arc::from(&b"\0\0\0\x08ftyp"[..]), 64).is_err());
        let mut bad = clip(4, 0).to_vec();
        let mdat = bad.windows(4).position(|w| w == b"mdat").unwrap() + 4;
        bad[mdat + 8..mdat + 40].fill(0xff);
        if let Ok(mut s) = VideoStream::open(Arc::from(bad), 64) {
            while let Ok(Some(_)) = s.next_frame() {}
        }
    }
}
