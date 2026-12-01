# Reproductor de vídeo en la app — diseño

Fecha: 2026-12-01 · Estado: pendiente de aprobación · ADR previsto: 0016

## Intención y por qué
Hoy un vídeo de un chat solo enseña su miniatura con el icono de reproducir. El usuario quiere verlos **dentro de Parlo**, cortos y largos, con play, pausa y barra de posición.

## Objetivos
- Pulsar un vídeo abre un visor que lo descarga (con progreso) y lo reproduce con imagen y sonido.
- Play/pausa (clic y barra espaciadora), barra de posición con saltos (clic/arrastre), tiempo transcurrido/total, `Esc` cierra y para.
- Vídeos largos sin cargar todos los fotogramas en memoria.
- Los ya descargados abren al instante (caché de medios existente).

## No objetivos
- Códecs que no sean H.264 + AAC en MP4: HEVC, AV1, WebM/VP9. Se ofrece abrirlos con el reproductor del sistema.
- Reproducir mientras descarga (rangos HTTP-like de Telegram), volumen/silencio, velocidad, pantalla completa, subtítulos, vídeos redondos (`VideoNote`) y GIFs (ya se animan).
- Anti-objetivo: que un vídeo no soportado se quede en una pantalla muerta o sin salida.

## Enfoque elegido y descartados
- **A (elegido):** reproductor propio sobre `tc-video` (MP4 + OpenH264) y `tc-audio` (symphonia + rodio).
- B: solo reproductor del sistema → no es «in app»; se conserva como salida para lo no soportado.
- C: incrustar libmpv/ffmpeg/GStreamer → dependencia nativa pesada y licencias; contra cómo se construye el proyecto.

## Diseño

### `tc-video`: lectura en streaming (`stream.rs`)
- `VideoStream::open(bytes: Arc<[u8]>) -> Result<VideoStream, VideoError>`: reutiliza `mp4::parse`; da `width`, `height`, `duration_ms`, `has_audio`.
- `next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError>` con `VideoFrame { pts_ms: u32, width: u32, height: u32, rgba: Vec<u8> }`, ya reducido a un lado máximo de 1280 px (`plan::fit`). Decodifica una muestra a la vez (OpenH264); descarta los fotogramas anteriores al `pts` pedido cuando se salta.
- `seek(&mut self, ms: u32)`: va al fotograma clave anterior (tabla `stss`, que hoy `mp4.rs` no lee: se añade) y avanza hasta `ms`.
- Los errores siguen siendo `VideoError`; `Unsupported` (p. ej. `hvc1`) lo usa la UI para ofrecer «Abrir con el sistema».

### Reproductor (`tc-video`, `player.rs`)
- `VideoPlayer`: un hilo que reparte fotogramas por un canal acotado (3) a la UI, a su `pts`. Mando: **reloj del audio** si hay pista de audio (posición de `tc_audio::Player::status`); si no, reloj de pared. Pausa y salto se aplican a ambos.
- Audio: se pasa el mismo MP4 a `tc_audio` (symphonia ya lee `isomp4` y elige la pista de audio). Se comprueba con un MP4 de pruebas con las dos pistas (`testmux`); si symphonia no elige bien, se extrae la pista de audio a un `Arc<[u8]>` propio.
- Límite: el archivo entero se lee a memoria hasta **400 MB**; por encima, «Abrir con el sistema».

### UI (`tc-ui`)
- `Overlay::Video { peer, msg }`, `app/video.rs` y `view/video.rs`. Mismo ciclo de vida que `Overlay::Photo` (se pide la descarga `MediaVariant::Full`; sin la descarga, miniatura + barra de progreso).
- Controles abajo sobre un degradado: botón play/pausa (`Icon::Play`/`Pause`), barra (clic y arrastre), `mm:ss / mm:ss`. Los fotogramas llegan con una suscripción (≤ 30 por segundo) y se pintan como `image::Handle`.
- Atajos: `Espacio` play/pausa, `←/→` ±5 s, `Esc` cierra y para el sonido. Se respeta «reducir movimiento» (no arranca solo si está activo).
- Errores en castellano: sin descarga («No se pudo bajar el vídeo»), formato no soportado («Parlo no reproduce este formato todavía») con botón «Abrir con el sistema».
- Al empezar a reproducir un vídeo se detiene el audio/nota de voz que sonara, y viceversa.

## Pruebas previstas
- `tc-video`: abrir, `next_frame` en orden de `pts`, `seek` a un punto y a antes del primer clave, `Unsupported` con `hvc1`, archivo roto sin pánico, límite de lado (MP4 de x264 ya usados por `testmux`).
- Reproductor: con salida de audio nula (`NullOutput`) y reloj inyectado: arranca, pausa, salto, fin y reloj mandado por el audio.
- UI: abrir el visor, descargar, play/pausa, salto desde la barra, `Esc`, formato no soportado, archivo mayor que el límite, exclusión con audio.
- Capturas del visor (reproduciendo, cargando, error) en `docs/design/screens`.

## Qué se deja al implementador
Tamaños y estilo exactos de los controles (según `system.md`), tamaño de las colas, estrategia de reintento del hilo ante un fotograma corrupto (saltarlo y seguir).

## Sin verificar hasta probar con Telegram real
H.264/AAC de vídeos reales (perfiles High, B-frames, audio con `edts`), rendimiento a 1080p en tu máquina, y que Telegram sirva el archivo entero con la descarga actual.

## Calls míos (para revisar)
Límite de 400 MB; 1280 px de lado máximo; ±5 s con las flechas; sin volumen en esta versión; la UI pide el archivo entero antes de reproducir.
