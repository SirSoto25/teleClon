# ADR-0016: Reproductor de vídeo en la app

- **Fecha:** 2026-12-01 · **Estado:** aceptado (implementado en tc-video y tc-ui). Probado con MP4 de prueba (OpenH264 y un
  MP4 real H.264 High + AAC hecho con ffmpeg), el mock y salidas de audio falsas; sin Telegram real.
- **Contexto:** un vídeo de un chat solo enseñaba su miniatura. El usuario quiere verlos dentro de Parlo, cortos y largos, con
  play, pausa y barra. `tc-video` solo animaba GIF (todo el clip en memoria).
- **Diseño y plan:** `docs/superpowers/specs/2026-12-01-reproductor-de-video-design.md`, `docs/superpowers/plans/2026-12-01-reproductor-de-video.md`.

## Decisiones
1. **Reproductor propio** sobre lo que ya hay (OpenH264 + symphonia/rodio). Descartados: solo el reproductor del sistema (no es «in app»;
   se conserva como salida) e incrustar libmpv/ffmpeg/GStreamer (dependencia nativa pesada y licencias).
2. **`tc-video`:** `mp4.rs` lee `stss` (`Sample::sync`) y `has_audio`; `stream.rs` → `VideoStream` (abrir, `next_frame` en orden de
   presentación con `pts` desde 0, `seek` al fotograma clave anterior y avance sin convertir, reducción a 1280 px); `player.rs` →
   `VideoPlayer` con un hilo, `take_frame`/`status`/`seek`/`set_paused`.
3. **Reloj:** manda el audio (`AudioSync::position`) si responde; si no (sin audio, sin dispositivo, aún abriéndose), el de pared.
   `tc-video` no depende de `tc-audio`: `tc-ui` implementa `AudioSync` sobre su `tc_audio::Player` (un solo sonido a la vez).
4. **UI:** `Overlay::Video`, `app/video.rs` (descarga entera con progreso, apertura con `spawn_blocking`, sesión por archivo que descarta
   respuestas tardías) y `view/video.rs`. Play/pausa (clic y Espacio), barra, ←/→ ±5 s, `Esc`. Sin «reducir movimiento» no cambia nada salvo que
   arranca en pausa si está activo.
5. **Límites y salidas:** archivo ≤ 128 MB; lo que no sea MP4 H.264 (HEVC, AV1, WebM) o supere el límite ofrece «Abrir con el sistema»
   (`DlMsg::Start`); un fallo de descarga ofrece «Reintentar».

## Consecuencias
- Hay que descargar el archivo entero antes de reproducir (sin reproducir mientras baja).
- NO verificado contra Telegram real: perfiles H.264/AAC de vídeos reales, rendimiento a 1080p, la descarga entera de Telegram, la sincronía con
  salida de audio real (en pruebas, el reloj de audio solo se ejerce con un `AudioSync` falso).
