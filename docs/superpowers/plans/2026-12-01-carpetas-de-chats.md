# Carpetas de chats — entrega 1 (ver) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Mostrar en el raíl las carpetas de la cuenta de Telegram (leídas del servidor, con caché y sincronía entrante) y filtrar la lista de chats con ellas.

**Architecture:** `ChatFolder` en `tc-core` y `DialogsApi::folders()` (por defecto `unsupported`), reenviado por todas las capas; `tc-telegram` convierte `messages.getDialogFilters` y emite `FoldersChanged` con `updateDialogFilter*`; `CachedBackend` guarda la lista en `settings` (JSON) para abrir sin red; la UI evalúa la pertenencia sobre los diálogos cargados y añade `Folder::Account(i32)` tras los cinco filtros fijos.

**Tech Stack:** Rust, iced 0.14, grammers 0.11 (`tl::functions::messages::GetDialogFilters`), SQLite (`tc-store`), `serde_json` (solo en `tc-store`).

**Spec:** `docs/superpowers/specs/2026-12-01-carpetas-de-chats-design.md`. La **entrega 2** (editor, crear/editar/borrar/ordenar) tendrá su propio plan una vez verificada la 1 contra Telegram real: sus métodos de contrato (`save_folder`, `delete_folder`, `reorder_folders`) no se añaden ahora.

## Global Constraints
- Textos de UI en castellano; los fijos «Todos / Sin leer / Personas / Grupos / Canales» se mantienen tal cual y van **antes** que las carpetas de la cuenta.
- Todo método nuevo de `DialogsApi` lleva implementación por defecto `Err(unsupported())` y se **reenvía** en `ThreadScope` (`tc-core/src/forum.rs`), `CachedBackend` (`tc-store/src/cached.rs`) y `MediaCacheLayer` (`tc-store/src/media_cache.rs`), con un test de reenvío por capa.
- `DialogFilterDefault` se ignora; `DialogFilterChatlist` se lee como carpeta con solo `include_peers`/`pinned_peers`.
- Un `include_peers`/`exclude_peers`/`pinned_peers` que no se pueda convertir a `PeerRef` (chat desconocido, tipo no soportado) se omite sin error.
- Convención del repo: tests en rojo antes de implementar; al terminar `cargo test --workspace`, `./.venv/bin/graphify update .`, log en `docs/logs/log.md`; un push por lote verificado, nunca durante un CI en curso.

## Review Focus
- Carpeta con título vacío o sin emoji → icono genérico y título «Carpeta» (no panic ni botón sin texto).
- `include_peers` con chats aún no cargados → se ignoran en silencio; la carpeta puede verse vacía y muestra el estado vacío de siempre.
- La carpeta activa desaparece (borrada en otro dispositivo) → la vista vuelve a «Todos».
- Sin red al arrancar y con caché → se ven las carpetas cacheadas; sin red y sin caché → sin carpetas y **sin** toast de error.
- `PeerSelf` en `include_peers` (Mensajes guardados) → se convierte al usuario propio.
- Foro dentro de una carpeta → el contador usa `chat_badge` (suma de temas), igual que los fijos.

---

### Task 1: Contrato `folders()`, evento y mock
**Files:**
- Create: `crates/tc-core/src/folder.rs`
- Modify: `crates/tc-core/src/lib.rs` (export), `crates/tc-core/src/api.rs` (`DialogsApi::folders`), `crates/tc-core/src/event.rs` (`FoldersChanged`), `crates/tc-core/src/forum.rs` (reenvío `ThreadScope`), `crates/tc-mock/src/lib.rs`, `crates/tc-store/src/cached.rs`, `crates/tc-store/src/media_cache.rs`
- Test: tests de capa en `cached_tests.rs` y `media_cache.rs` (mod tests), test del mock en `crates/tc-mock/src/lib.rs`

**Interfaces:**
- Produces: `pub struct ChatFolder { pub id: i32, pub title: String, pub emoticon: Option<String>, pub include_contacts: bool, pub include_non_contacts: bool, pub include_groups: bool, pub include_broadcasts: bool, pub include_bots: bool, pub exclude_muted: bool, pub exclude_read: bool, pub exclude_archived: bool, pub include_peers: Vec<PeerRef>, pub exclude_peers: Vec<PeerRef>, pub pinned_peers: Vec<PeerRef> }` (`Debug, Clone, PartialEq, Eq, Default`); `async fn folders(&self) -> BackendResult<Vec<ChatFolder>>` en `DialogsApi` (defecto `Err(unsupported())`); `BackendEvent::FoldersChanged`.

- [ ] **Step 1: Tests en rojo.** `mock_serves_three_folders`: `MockBackend::default().folders()` devuelve 3 carpetas con ids distintos, una con `include_peers` no vacío y una con `exclude_muted`. `layer_forwards_folders` en `CachedBackend` y en `MediaCacheLayer` (mismo patrón que `layer_forwards_search_global`): con el mock dentro, `folders()` es `Ok` y no vacío.
- [ ] **Step 2:** `cargo test -p tc-mock -p tc-store folders` → falla por compilación.
- [ ] **Step 3: Implementar** el tipo en `folder.rs` y el método con defecto; el mock devuelve «Trabajo» (grupos + `include_peers` de un usuario del mock), «Familia» (contactos, `exclude_muted`) y «Canales» (`include_broadcasts`); reenvío trivial en las tres capas (en `CachedBackend` de momento solo `self.shared.inner.folders().await`; la caché va en la tarea 2). `FoldersChanged` se añade a los `match` exhaustivos (`cached.rs:195`, `app.rs:1872` ignorándolo por ahora).
- [ ] **Step 4:** `cargo test -p tc-core -p tc-mock -p tc-store` → pasa; `cargo build --workspace` compila.
- [ ] **Step 5: Commit** `feat: contrato folders() y evento FoldersChanged (mock y reenvío en capas)`.

### Task 2: Caché de carpetas en `CachedBackend`
**Files:**
- Modify: `crates/tc-store/src/cached.rs` (impl de `folders` en `DialogsApi`; mapeo del evento), `crates/tc-store/src/folders.rs` (funciones `save_folder_list(&Store, &[ChatFolder])` y `load_folder_list(&Store) -> Result<Vec<ChatFolder>>` guardando JSON en `settings` clave `"chat_folders"`)
- Test: `crates/tc-store/src/cached_tests.rs`

**Interfaces:**
- Consumes: `ChatFolder`, `Store::get_setting/set_setting`. Peers se serializan como `{"k":"u|g|s","id":i64}`.
- Produces: `CachedBackend::folders()`: pide al backend interno; en `Ok` guarda y devuelve; en error transitorio (`is_transient`) devuelve la caché si existe, si no el error.

- [ ] **Step 1: Tests en rojo.** `folders_roundtrip_through_the_store` (guardar y cargar una lista con los tres tipos de peer y todas las banderas → igual); `folders_offline_serve_cache`: backend de prueba que primero responde y luego da `Network` → la segunda llamada devuelve lo cacheado; `folders_offline_without_cache_is_error`.
- [ ] **Step 2:** `cargo test -p tc-store folders` → falla.
- [ ] **Step 3: Implementar** con `serde_json::json!`/`Value` (sin derives en `tc-core`).
- [ ] **Step 4:** `cargo test -p tc-store` → pasa.
- [ ] **Step 5: Commit** `feat: caché de carpetas de la cuenta en CachedBackend`.

### Task 3: `tc-telegram` — leer carpetas y avisar de cambios
**Files:**
- Create: `crates/tc-telegram/src/folders.rs` (+ `mod folders;` en `lib.rs`), `crates/tc-telegram/src/tests/folders.rs`
- Modify: `crates/tc-telegram/src/backend.rs` (delegar `folders`), `crates/tc-telegram/src/events.rs` (`U::DialogFilter`/`U::DialogFilterOrder`/`U::DialogFilters` → `FoldersChanged`)

**Interfaces:**
- Produces: `pub(crate) fn folder_from_tl(f: &tl::enums::DialogFilter, peer_of: impl Fn(&tl::enums::InputPeer) -> Option<PeerRef>) -> Option<ChatFolder>` (`Default` → `None`; `Chatlist` → carpeta solo con `include_peers`/`pinned_peers`; título = `TextWithEntities.text`); `GrammersBackend::folders_impl() -> BackendResult<Vec<ChatFolder>>` con `tl::functions::messages::GetDialogFilters {}`; `InputPeer::PeerSelf` → `PeerRef::User(me)`, `User/Chat/Channel` → ids de `ids.rs`, el resto → `None`.

- [ ] **Step 1: Tests en rojo** (`tests/folders.rs`): todas las banderas de `dialogFilter` pasan a `ChatFolder`; los tres tipos de peer más `PeerSelf`; `DialogFilterDefault` se descarta; `Chatlist` produce carpeta con sus peers; un `InputPeer::Empty` en la lista se omite; cada uno de los tres updates produce `FoldersChanged` (un solo evento aunque lleguen varios en el mismo lote).
- [ ] **Step 2:** `cargo test -p tc-telegram folders` → falla.
- [ ] **Step 3: Implementar** convirtiendo con las funciones de `ids.rs` ya usadas por `convert.rs`; `FoldersChanged` deduplicado en `Applied`.
- [ ] **Step 4:** `cargo test -p tc-telegram` → pasa.
- [ ] **Step 5: Commit** `feat(tc-telegram): carpetas de la cuenta (getDialogFilters) y aviso de cambios`.

### Task 4: Regla de pertenencia y estado de carpetas en la UI
**Files:**
- Create: `crates/tc-ui/src/app/folders.rs` (+ `mod folders;` en `app.rs`), `crates/tc-ui/src/tests_folders.rs` (con `#[cfg(test)] mod` en `lib.rs`)
- Modify: `crates/tc-ui/src/app.rs` (`Folder::Account(i32)`, campo `account_folders: Vec<ChatFolder>`, `in_folder` rama nueva, `folder_label`)

**Interfaces:**
- Consumes: `ChatFolder`, `Dialog { peer, muted, archived, unread_count, unread_mark }`, `User { is_contact, is_bot }`, `App::chat_badge`, `App::is_channel`.
- Produces: `App::folder_label(&self, f: Folder) -> String` («Carpeta» si el título está vacío); `App::account_folder(&self, id: i32) -> Option<&ChatFolder>`; `App::in_account_folder(&self, d: &Dialog, f: &ChatFolder) -> bool` según la regla del spec (excluidos → incluidos → tipo, más `exclude_muted/read/archived` que **no** aplican a `include_peers`); `visible_dialogs` ordena los `pinned_peers` de la carpeta arriba en su orden; `Folder::label()` pasa a devolver `""` para `Account` (el raíl usa `folder_label`).

- [ ] **Step 1: Tests en rojo** (`tests_folders.rs`, mock + `account_folders` fijadas a mano): (a) excluido gana a incluido por tipo; (b) incluido explícito ignora `exclude_read`; (c) usuario contacto vs no contacto vs bot según banderas; (d) grupo vs canal (`include_groups` vs `include_broadcasts`); (e) `exclude_archived` oculta archivados; (f) `pinned_peers` sale primero y en orden; (g) carpeta con título vacío → «Carpeta»; (h) `folder_unread(Account(id))` cuenta como `chat_badge` (un foro con temas sin leer cuenta una vez).
- [ ] **Step 2:** `cargo test -p tc-ui folders` → falla.
- [ ] **Step 3: Implementar** (`Folder` sigue `Copy/Eq/Hash`; `Folder::ALL` no cambia).
- [ ] **Step 4:** `cargo test -p tc-ui` → pasa.
- [ ] **Step 5: Commit** `feat(tc-ui): pertenencia a carpetas de la cuenta y contador`.

### Task 5: Carga, evento y raíl
**Files:**
- Modify: `crates/tc-ui/src/app.rs` (`Msg::FoldersLoaded(BackendResult<Vec<ChatFolder>>)`, pedirlas tras `DialogsLoaded`, `BackendEvent::FoldersChanged` → repetir la petición), `crates/tc-ui/src/view/sidebar.rs` (`rail`: separador y celdas de carpetas con icono por emoji/genérico, `Msg::SetFolder(Folder::Account(id))`, contador; raíl con scroll si no caben), `crates/tc-ui/src/tests_folders.rs`

**Interfaces:**
- Consumes: Task 4. Produces: `App::on_folders_loaded(&mut self, r: BackendResult<Vec<ChatFolder>>)`: `Ok` sustituye la lista y, si `self.folder` es `Account(id)` que ya no existe, vuelve a `Folder::All`; `Err` conserva la lista y **no** muestra toast.

- [ ] **Step 1: Tests en rojo:** `folders_load_after_dialogs` (tras `DialogsLoaded` + entregar `FoldersLoaded` con el mock, `account_folders.len() == 3`); `active_folder_removed_falls_back_to_all`; `folders_error_keeps_list_and_shows_no_toast`; `folders_changed_event_reloads` (el evento devuelve una `Task` no vacía); `rail_lists_fixed_then_account_folders` (los ids de celdas en orden: 5 fijas + 3).
- [ ] **Step 2:** `cargo test -p tc-ui folders` → falla.
- [ ] **Step 3: Implementar.** Emoji → texto en la etiqueta junto al icono genérico `Icon::Folder` (sin render de emoji en el icono); etiqueta con `ellipsize_to` al ancho del raíl.
- [ ] **Step 4:** `cargo test --workspace` verde; captura `s38-carpetas-raiz.png` con un test `#[ignore]` en `tests_folders_shots.rs` (mismo patrón que `tests_global_search_shots.rs`) y revisarla.
- [ ] **Step 5: Commit** `feat(tc-ui): carpetas de la cuenta en el raíl y filtrado de la lista`.

### Task 6: Documentación y paridad
**Files:** `docs/adr/0015-carpetas-de-chats.md`, `docs/design/system.md` (nueva subsección del raíl con carpetas), `docs/logs/log.md`, `docs/agents/registry.md`, `replica/features.csv` (fila «Carpetas de chats»: notas «ver carpetas de la cuenta; crear/editar en la entrega 2», `clone=partial`), `replica/bugs.md` si algo queda sin verificar.

- [ ] **Step 1:** Escribir ADR (decisión A, evaluación local, límites), sección de diseño y entradas de log/registro (qué falta verificar: orden y límites reales, `include_peers` con chats sin cargar, `updateDialogFilters`).
- [ ] **Step 2:** `python3 ~/.claude/plugins/cache/replica-skill/replica-skill/1.0.0/replica-diff/parity.py replica/features.csv` y `./.venv/bin/graphify update .`.
- [ ] **Step 3: Commit** `docs: ADR-0015 y registros de las carpetas de chats (entrega 1)`.
