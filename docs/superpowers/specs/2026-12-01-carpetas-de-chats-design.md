# Carpetas de chats (S09/S10) — diseño

Fecha: 2026-12-01 · Estado: pendiente de aprobación · ADR previsto: 0015

## Intención y por qué
El usuario ya usa carpetas en Telegram. Quiere **verlas** en Parlo y **crearlas** desde Parlo. En Telegram las carpetas son de la cuenta (viven en el servidor), así que Parlo debe leerlas y escribirlas allí: lo que se cree aquí tiene que salir en el móvil y al revés.

## Objetivos
- Ver las carpetas de la cuenta como entradas del raíl lateral, con contador de no leídos y filtrado de la lista de chats.
- Crear, editar, borrar y reordenar carpetas desde Parlo (segunda entrega).
- Cambios hechos en otro dispositivo llegan sin reiniciar.
- Abrir sin red con la última lista conocida (caché en `tc-store`).

## No objetivos
- Carpetas locales que no existan en el servidor.
- Compartir carpetas por enlace (`chatlists`), etiquetas de color, carpetas con emoji animado (se muestra el emoji de texto o un icono genérico).
- Sustituir los cinco filtros fijos: **se mantienen** y las carpetas de la cuenta van a continuación.
- Anti-objetivo: que Parlo muestre un juego de carpetas distinto del de Telegram.

## Enfoque elegido (A) y descartados
- **A (elegido): carpetas de la cuenta sincronizadas** con `messages.getDialogFilters` / `updateDialogFilter` / `updateDialogFilterOrder`, evento `updateDialogFilters`; `tc-store` como caché.
- B: leer del servidor y crear en local → dos juegos desincronizados. Descartado.
- C: todo local → no vería las carpetas existentes. Descartado.
- Entregas: **1.ª ver** (leer, caché, raíl, filtrado, contadores, sincronía entrante); **2.ª gestionar** (editor, crear, editar, borrar, ordenar).

## Diseño

### Modelo (`tc-core`)
```
ChatFolder { id: i32, title: String, emoticon: Option<String>,
             include_contacts, include_non_contacts, include_groups, include_broadcasts, include_bots,
             exclude_muted, exclude_read, exclude_archived: bool,
             include_peers: Vec<PeerRef>, exclude_peers: Vec<PeerRef>, pinned_peers: Vec<PeerRef> }
```
- Contrato en `DialogsApi` (o `FoldersApi` nueva): `folders() -> BackendResult<Vec<ChatFolder>>`; entrega 2: `save_folder(ChatFolder)`, `delete_folder(i32)`, `reorder_folders(Vec<i32>)`. Todos con `Err(unsupported())` por defecto y **reenviados en `CachedBackend`, `MediaCacheLayer` y `ThreadScope`** (con un test por capa).
- Evento nuevo `BackendEvent::FoldersChanged` → la UI vuelve a pedir la lista.
- Los filtros de tipo «Todos los chats» y «Recomendadas» del servidor se ignoran (`DialogFilterDefault`, `DialogFilterChatlist` se leen como carpeta solo con chats incluidos).

### Pertenencia (UI, `app/folders.rs`)
El servidor no da los chats de cada carpeta: se evalúan sobre los diálogos cargados, igual que Telegram Desktop. Un diálogo `d` está en la carpeta si:
1. `d.peer ∈ exclude_peers` → no;
2. `d.peer ∈ include_peers` → sí;
3. si no, por tipo: usuario con `is_contact` → `include_contacts`; usuario sin contacto → `include_non_contacts`; bot → `include_bots`; grupo → `include_groups`; canal → `include_broadcasts`; chat secreto → como usuario;
4. y además se aplican `exclude_muted` (`d.muted`), `exclude_read` (sin no leídos ni marca manual) y `exclude_archived` (`d.archived`), salvo para `include_peers`.
Los `pinned_peers` van arriba dentro de la carpeta (en el orden dado).
Limitación conocida: un chat antiguo aún no cargado tarda en aparecer en su carpeta.

### Estado y vista
- `Folder` pasa de `Copy` simple a `enum Folder { All, Unread, Personal, Groups, Channels, Account(i32) }` (sigue `Copy`/`Eq`/`Hash`); `in_folder`, `folder_unread` y `visible_dialogs` ganan la rama `Account(id)`.
- Raíl: los cinco fijos, un separador y las carpetas de la cuenta en el orden del servidor; icono según emoji/genérico; el raíl hace scroll si no caben. Con la carpeta activa borrada o desaparecida se vuelve a `All`.
- Contador: misma cuenta que los fijos (`chat_badge`).
- Entrega 2: menú de la carpeta (editar, borrar), botón «Nueva carpeta» y modal editor (nombre, tipos con casillas, filtros excluir, chats incluidos/excluidos con buscador, orden arrastrando o con flechas). Errores del servidor en castellano (límite de carpetas, `FILTER_TITLE_EMPTY`, `FILTERS_TOO_MUCH`).

### Persistencia
Se reutiliza `tc-store/folders.rs` (tablas `folders`, `folder_peers`) como caché: se escribe el resultado de `folders()` y se lee al arrancar antes de que responda la red.

## Pruebas previstas
- tc-core/tc-mock: contrato y mock (3 carpetas de ejemplo).
- Capas: un test de reenvío por capa.
- tc-telegram: conversión `DialogFilter` ↔ `ChatFolder` (todas las banderas, peers de los tres tipos, filtros por defecto/chatlist ignorados), evento.
- tc-ui: la regla de pertenencia (casos de los puntos 1–4 y fijados), contador, filtrar la lista, carpeta borrada vuelve a `All`, actualización al llegar `FoldersChanged`; entrega 2: guardar/borrar/reordenar y errores.
- Capturas del raíl y del editor (`docs/design/screens`).

## Qué se deja al implementador
Iconos por emoji, ancho del raíl con muchas carpetas, estilo exacto del editor (siguiendo `docs/design/system.md`), nombres internos de las funciones de conversión.

## Sin verificar hasta probar con Telegram real
Orden y límites de carpetas por cuenta, forma exacta de `include_peers` con chats no cargados, comportamiento de `updateDialogFilters`.
