# Reproductor de vídeo en la app — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Pulsar un vídeo (MP4 H.264 + AAC) de un chat lo reproduce en un visor de la app, con descarga con progreso, play/pausa, barra de posición con saltos y `Esc` para cerrar.

**Architecture:** `tc-video` gana lectura en streaming (`VideoStream`: abrir, siguiente fotograma, saltar) y un `VideoPlayer` con hilo propio que sigue el reloj del audio (a través de un trait `AudioSync` que `tc-ui` implementa sobre `tc_audio::Player`) o, sin audio, el de pared. `tc-ui` añade `Overlay::Video`, estado y mensajes (`app/video.rs`) y la vista (`view/video.rs`); lo no soportado o de más de 400 MB cae al flujo de descarga + «Abrir» existente (`DlMsg::Start`).

**Tech Stack:** Rust, iced 0.14, OpenH264 (`openh264` 0.9), symphonia 0.5 + rodio 0.23 (ya en el workspace), `image` (solo `resize`).

**Spec:** `docs/superpowers/specs/2026-12-01-reproductor-de-video-design.md`.

## Global Constraints
- Textos en castellano. Sin dependencias nuevas en `Cargo.toml` del workspace.
- `tc-video` no depende de `tc-audio`: el audio entra por `AudioSync`.
- Límites: archivo ≤ **400 MB** (`MAX_VIDEO_BYTES = 400 * 1024 * 1024`); lado máximo del fotograma **1280 px**; cola/entrega de fotogramas acotada; un archivo roto da `VideoError`, nunca pánico ni reservas enormes.
- Un solo sonido a la vez: al empezar un vídeo se para el audio/nota de voz y al revés.
- Convención del repo: tests en rojo antes; al terminar `cargo test --workspace` y `cargo +1.99.1 clippy --workspace --all-targets -- -D warnings` (clippy se pasa en local antes de cada push), `./.venv/bin/graphify update .`, log en `docs/logs/log.md`; un push por lote verificado, nunca durante un CI en curso.

## Review Focus
- MP4 con B-frames: los `pts` salen en orden de presentación y la imagen no va a tirones.
- Salto a antes del primer fotograma clave, al final (≥ duración) y repetido muy rápido (arrastrando la barra).
- Vídeo sin audio, y con audio cuya pista no se pueda abrir: se reproduce el vídeo con reloj de pared, sin error.
- Cerrar el visor durante la descarga o durante la reproducción: no queda hilo ni sonido vivo, y una descarga que termina después no abre nada.
- Abrir otro vídeo mientras uno suena/descarga: manda el último.
- Fin del vídeo: queda en estado «terminado» (play vuelve a empezar), no se queda colgado.
- Vídeo mayor de 400 MB, HEVC (`hvc1`) o archivo no MP4: mensaje claro y salida «Abrir con el sistema», no pantalla muerta.

---

### Task 1: `tc-video` — fotogramas clave y `VideoStream`
**Files:**
- Modify: `crates/tc-video/src/mp4.rs` (campo `Sample::sync`, lectura de `stss`, `has_audio`), `crates/tc-video/src/testmux.rs` (opción para escribir `stss`), `crates/tc-video/src/lib.rs` (exportar)
- Create: `crates/tc-video/src/stream.rs`
- Test: en `stream.rs` (mod tests) con los MP4 de `testmux` + el encoder de OpenH264 ya usados en `decode.rs`

**Interfaces:**
- Produces: `Sample { …, pub sync: bool }` (sin `stss` ⇒ todas `true`); `pub fn has_audio(file: &[u8]) -> bool` (hay `trak` con `mp4a`); `pub struct VideoInfo { pub width: u32, pub height: u32, pub duration_ms: u32, pub has_audio: bool }`; `pub struct VideoFrame { pub pts_ms: u32, pub width: u32, pub height: u32, pub rgba: Vec<u8> }`; `pub struct VideoStream`; `VideoStream::open(bytes: Arc<[u8]>, max_side: u32) -> Result<VideoStream, VideoError>`; `fn info(&self) -> VideoInfo`; `fn next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError>` (orden de presentación; `None` al final); `fn seek(&mut self, ms: u32) -> Result<(), VideoError>` (al clave anterior y avanza descartando hasta `ms`).

- [ ] **Step 1: Tests en rojo.** (a) `parse` lee `stss` y marca `sync` solo en los claves, y sin `stss` todas; (b) `has_audio` es `true` solo con una pista `mp4a`; (c) `next_frame` devuelve todos los fotogramas con `pts_ms` crecientes y ancho/alto reducidos a `max_side`, y `None` después del último; (d) con B-frames (ctts) los `pts` salen ordenados; (e) `seek` a la mitad da un primer `pts_ms` ≤ pedido y la diferencia es menor que la distancia entre claves + un fotograma; `seek(0)` y `seek(u32::MAX)` (da `None` enseguida) no fallan; (f) `hvc1` da `Unsupported`; basura da `Err` sin pánico.
- [ ] **Step 2:** `cargo test -p tc-video stream` → falla (no compila).
- [ ] **Step 3: Implementar.** `VideoStream` guarda `Arc<[u8]>`, `Track`, decodificador OpenH264 y el índice de la siguiente muestra; envía SPS/PPS antes de la primera muestra tras cada salto y reordena por `dts+cts` con una ventana de reordenado pequeña; escala con `plan::fit` + `imageops::resize(Triangle)` como `decode.rs`; un fotograma dañado se salta (el error solo sale si ninguno decodifica).
- [ ] **Step 4:** `cargo test -p tc-video` → pasa.
- [ ] **Step 5: Commit** `feat(tc-video): fotogramas clave y lectura de vídeo en streaming`.

### Task 2: `tc-video` — `VideoPlayer`
**Files:**
- Create: `crates/tc-video/src/player.rs`; modify `crates/tc-video/src/lib.rs`
- Test: mod tests en `player.rs` (clip corto de `testmux` ≤ 0,6 s; tolerancias holgadas)

**Interfaces:**
- Consumes: `VideoStream` (tarea 1).
- Produces: `pub trait AudioSync: Send { fn start(&mut self, at: Duration); fn set_paused(&mut self, paused: bool); fn position(&self) -> Option<Duration>; fn stop(&mut self); }`; `#[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum PlayState { Playing, Paused, Ended }`; `pub struct PlayStatus { pub state: PlayState, pub position_ms: u32, pub duration_ms: u32 }`; `pub struct VideoPlayer`; `VideoPlayer::spawn(stream: VideoStream, audio: Option<Box<dyn AudioSync>>) -> VideoPlayer` (arranca en `Playing`); `fn set_paused(&self, paused: bool)`; `fn seek(&self, ms: u32)`; `fn status(&self) -> PlayStatus`; `fn take_frame(&self) -> Option<VideoFrame>` (el último pendiente, una vez); `Drop` para el hilo y llama a `audio.stop()`.

- [ ] **Step 1: Tests en rojo.** Con un `AudioSync` falso (reloj propio controlable): (a) sin audio reproduce el clip entero en ≈ su duración y acaba en `Ended` con `position_ms` ≈ `duration_ms`; (b) pausa congela `position_ms`; reanuda continúa; (c) `seek` mueve la posición y el siguiente `take_frame` tiene `pts` cercano al pedido; (d) con audio, el vídeo sigue a `position()` (si el reloj falso se detiene, los fotogramas también); `start` se llama con la posición tras un salto; (e) `AudioSync::position` devolviendo `None` (audio no disponible) cae al reloj de pared sin error; (f) `Drop` termina el hilo y llama a `stop`; (g) tras `Ended`, `seek(0)` + `set_paused(false)` vuelve a reproducir.
- [ ] **Step 2:** `cargo test -p tc-video player` → falla.
- [ ] **Step 3: Implementar** con un hilo y `Mutex`+`Condvar` (sin dependencias nuevas): bucle que pide el siguiente fotograma, espera a su `pts` según el reloj (audio si `position()` es `Some`, si no `Instant`), descarta los atrasados > 100 ms y deja el último en el buzón de `take_frame`.
- [ ] **Step 4:** `cargo test -p tc-video` → pasa.
- [ ] **Step 5: Commit** `feat(tc-video): reproductor con reloj de audio o de pared`.

### Task 3: `tc-ui` — estado, descarga y control
**Files:**
- Create: `crates/tc-ui/src/app/video.rs`, `crates/tc-ui/src/tests_video.rs` (+ `#[cfg(test)] mod` en `lib.rs`), adaptador `AudioSync` sobre `tc_audio::Player` en `app/video.rs`
- Modify: `crates/tc-ui/src/app.rs` (`Overlay::Video { peer, msg }`, `Msg::Video(VideoMsg)`, campo `video: VideoUi`, suscripción de 33 ms mientras haya visor de vídeo, `Esc` y atajos, parada del audio al empezar), `crates/tc-ui/Cargo.toml` (dependencia ya existente `tc-video`; añadir si falta)

**Interfaces:**
- Consumes: `VideoStream`, `VideoPlayer`, `AudioSync`; `backend.download_media(peer, msg, fref, MediaVariant::Full) -> Vec<u8>` (como el audio); `Msg::Dl(DlMsg::Start(MsgId))` para la salida externa.
- Produces: `pub const MAX_VIDEO_BYTES: u64`; `pub enum VideoMsg { Open { peer, msg }, Loaded { file: i64, result: Result<VideoBytes, String> }, Opened { file: i64, result: Result<VideoHandle, String> }, Tick, TogglePause, Seek(f32), SeekBy(i32), Close, External }` (`VideoBytes(Arc<[u8]>)`, `VideoHandle(Arc<Mutex<Option<VideoPlayer>>>)`, ambos `Clone + Debug`); estado `VideoUi { session: Option<Session> }` con `Session { peer, msg, file, phase: Phase, frame: Option<iced image Handle>, status: PlayStatus }` y `Phase { Downloading, Opening, Playing, Failed { text: String, external: bool } }`; `App::video_fraction(&self) -> f32`.

- [ ] **Step 1: Tests en rojo** (mock + `Msg` entregados a mano, como `tests_global_search.rs`): (a) `Open` de un vídeo de menos de 400 MB abre `Overlay::Video` en `Downloading` y pide la descarga; (b) `Loaded` con un MP4 de prueba pasa a `Opening` y luego, con `Opened`, a `Playing`; (c) `Close` en cualquier fase deja `overlay = None`, sin sesión, y un `Loaded`/`Opened` posterior se ignora; (d) abrir otro vídeo mientras uno descarga o suena: manda el último (el anterior se para); (e) `Open` con `size_bytes > MAX_VIDEO_BYTES` → `Failed { external: true }` sin pedir descarga; (f) bytes que no son MP4 o `hvc1` → `Failed { external: true }` con el texto «Parlo no reproduce este formato todavía»; (g) fallo de descarga → `Failed { external: false }` con el texto del error y «Reintentar»; (h) `TogglePause`, `Seek(0.5)` y `SeekBy(±5)` llegan al reproductor (posición cambia) y `Seek` se recorta a 0..1; (i) `External` lanza `DlMsg::Start` de ese mensaje; (j) `Esc` cierra el visor; (k) al abrir un vídeo se para el audio en curso y al darle a un audio se cierra/para el vídeo.
- [ ] **Step 2:** `cargo test -p tc-ui video` → falla.
- [ ] **Step 3: Implementar.** Mismo patrón que `AudioMsg` (descarga con `self.downloads` para el progreso, `spawn_blocking` para `VideoStream::open`); sesión identificada por `file` para descartar respuestas tardías.
- [ ] **Step 4:** `cargo test -p tc-ui` → pasa.
- [ ] **Step 5: Commit** `feat(tc-ui): visor de vídeo — descarga, apertura y control`.

### Task 4: `tc-ui` — vista del visor y clic en el vídeo
**Files:**
- Create: `crates/tc-ui/src/view/video.rs` (+ `mod video;` en `view/mod.rs`), `crates/tc-ui/src/tests_video_shots.rs` (`#[ignore]`, mismo patrón que `tests_global_search_shots.rs`)
- Modify: `crates/tc-ui/src/view/conversation.rs` (clic en `MediaKind::Video` con archivo y no local → `Msg::Video(VideoMsg::Open)`), `crates/tc-ui/src/view/mod.rs` (dibujar `Overlay::Video`)

**Interfaces:**
- Consumes: Task 3.
- Produces: `pub fn overlay(app: &App) -> Element<'_, Msg>`: fondo `scrim`, fotograma centrado ajustado a la ventana (o miniatura + barra de progreso al descargar), degradado inferior con botón play/pausa (`Icon::Play`/`Icon::Pause`), barra de posición clicable/arrastrable (`Msg::Video(VideoMsg::Seek)`), `mm:ss / mm:ss`, botón cerrar; en `Failed`, texto + «Reintentar» o «Abrir con el sistema».

- [ ] **Step 1: Tests en rojo:** el clic en la burbuja de un vídeo recibido emite `Open` y en uno local (envío en curso) no; la vista de cada fase se construye sin pánico (`Downloading`, `Opening`, `Playing`, `Failed` con y sin salida externa); formato `mm:ss`/`h:mm:ss` (`format_clock(ms: u32) -> String`) con 0, 59 999, 3 600 000.
- [ ] **Step 2:** `cargo test -p tc-ui video` → falla.
- [ ] **Step 3: Implementar** con los tokens y estilos existentes (`style::scrim`, `ghost`, `thin_scroll` no aplica); el icono `Icon::Pause` existe (se usa en el raíl); sin tokens nuevos.
- [ ] **Step 4:** `cargo test --workspace` verde; capturas `s39-video-*.png` (reproduciendo, cargando, error) con `TC_VIDEO_SHOTS=$PWD/docs/design/screens cargo test -p tc-ui capturas_de_video -- --ignored`, revisadas a ojo.
- [ ] **Step 5: Commit** `feat(tc-ui): vista del visor de vídeo y clic en los vídeos`.

### Task 5: Documentación y paridad
**Files:** `docs/adr/0016-reproductor-de-video.md`, `docs/design/system.md` (§8.18 visor de vídeo), `docs/logs/log.md`, `docs/agents/registry.md`, `replica/features.csv` (filas «Vídeos» y «Visor de medios»: reproducción in-app con H.264+AAC, `partial`, sin verificar con Telegram real), `replica/bugs.md` si algo queda sin verificar.

- [ ] **Step 1:** Escribir ADR (enfoque A, límites, `AudioSync`, reloj de audio, salida externa), sección de diseño, log y registro (qué falta verificar: perfiles reales H.264/AAC, rendimiento a 1080p, descarga entera de Telegram).
- [ ] **Step 2:** Paridad (`python3 ~/.claude/plugins/cache/replica-skill/replica-skill/1.0.0/replica-diff/parity.py replica/features.csv`), `./.venv/bin/graphify update .`, `cargo +1.99.1 clippy --workspace --all-targets -- -D warnings`.
- [ ] **Step 3: Commit** `docs: ADR-0016 y registros del reproductor de vídeo`.
