# Búsqueda global de mensajes — diseño

Fecha: 2026-11-30 · Estado: pendiente de aprobación · Feature: «Búsqueda global (chats contactos mensajes)» (replica/features.csv, must, hoy `partial`).

## Intención y porqué
El usuario quiere, sobre todo, **encontrar mensajes antiguos escribiendo una frase**, sin saber en qué chat están. Hoy la caja de búsqueda del lateral solo filtra chats por nombre y, sin coincidencias, avisa de que la búsqueda en mensajes «llegará en un hito posterior». El historial antiguo no está descargado: solo el servidor lo tiene.

## Objetivos
- Con texto en la caja del lateral, mostrar debajo de los chats que coinciden una sección **Mensajes** con resultados de toda la cuenta, del más reciente al más antiguo.
- Cada resultado: nombre del chat, remitente, fecha y fragmento con la frase resaltada (reutiliza `highlight_ranges`).
- Pulsar un resultado abre el chat y salta al mensaje (reutiliza el salto de la búsqueda en chat, `find_jump`/`on_find_window`).
- Paginación al llegar al final de la lista; tolerante a FloodWait.
- Estados: cargando, sin resultados, error con «Reintentar», sin conexión.

## No objetivos
- Índice local FTS5 / resultados sin conexión (posible paso a enfoque híbrido más adelante).
- Filtros por tipo de medio o por fecha en la global; búsqueda dentro de archivados/carpetas específicas; contactos o canales públicos nuevos (`contacts.search`).
- Antiobjetivo: lanzar una petición por cada pulsación de tecla (provoca FloodWait): hay debounce.

## Enfoques considerados
- **A. Solo servidor (`messages.searchGlobal`)** — elegido por el usuario. Cubre todo el historial; necesita red.
- B. Solo FTS5 local — descartado: no ve los mensajes antiguos no descargados.
- C. Híbrido — mejor experiencia pero mezcla dos fuentes; se deja para después.

## Diseño
- **tc-core**: nuevo `GlobalSearchQuery{text, cursor: Option<GlobalCursor>, limit}`, `GlobalHit{message: Message, topic: Option<MsgId>}` (`Message` ya trae `peer`; `topic` es el tema del foro, de `reply_to_top_id`) y `GlobalSearchPage{hits, next: Option<GlobalCursor>}`. `GlobalCursor` es opaco (`offset_rate`, `offset_peer`, `offset_id` de Telegram; no sirve el `MsgId` de `SearchPage`). Método `MessagesApi::search_global(query) -> BackendResult<GlobalSearchPage>` con impl por defecto `Err(unsupported())`.
- **Capas**: `MediaCacheLayer`, `CachedBackend` y `ThreadScope` **deben reenviarlo** (lección de B: sin reenvío la búsqueda llegaba como «no soportada»), con test por capa.
- **tc-telegram**: `messages.searchGlobal` (sin filtro, `folder_id` ninguno, rango de fechas abierto); convierte mensajes y registra usuarios/chats devueltos en la caché. Tests con servidor simulado como los de `tests/`.
- **tc-mock**: implementación con `text_matches` sobre todos sus chats, para tests y capturas.
- **tc-ui**: estado `GlobalSearch{seq, query, hits, next, state}` en `App`, debounce ~400 ms, descarte de respuestas obsoletas por `seq` (como `ChatSearch`). Con búsqueda activa la lista del lateral pasa a una vista de resultados **sin virtualizar** (chats coincidentes + mensajes, ≤ ~100 filas por página); sin búsqueda, la lista virtualizada actual no cambia. Se elimina el aviso «hito posterior». Al abrir un resultado: `Open(peer)` + ventana alrededor del mensaje + resaltado de la frase.
- **Foros**: un resultado dentro de un tema abre ese tema (usa `GlobalHit::topic`).
- **Errores**: FloodWait → mensaje «Telegram pide esperar N s» y reintento manual; el resto, texto + «Reintentar».

## Pruebas
Unitarias en cada capa (reenvío, conversión, cursor, FloodWait), de UI con mock (escribir, debounce, paginar, abrir resultado, error), captura de pantalla `docs/design/screens/` y actualización de `docs/design/system.md`, ADR-0014, `replica/features.csv` (pasa a `partial` hasta verificar con Telegram real), log, registro de agentes.

## Deja al constructor
Tamaño de página (propuesta 20), tiempos exactos del debounce, estilo visual exacto de las filas (siguiendo el sistema Brasa) y el texto de los estados vacío/error.
