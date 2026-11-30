# Búsqueda global de mensajes — Plan de implementación

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Buscar mensajes antiguos de toda la cuenta por una frase desde la caja de búsqueda del lateral y saltar al mensaje.

**Architecture:** Nuevo método `MessagesApi::search_global` (default `Err(unsupported())`) con cursor opaco de Telegram; reenviado por todas las capas; implementado en tc-telegram (`messages.searchGlobal`) y tc-mock; en tc-ui un estado `GlobalSearch` con debounce y descarte por `seq` y una vista de resultados sin virtualizar que reutiliza el salto a mensaje de la búsqueda en chat.

**Tech Stack:** Rust 1.99, iced 0.14, grammers-tl-types, tokio, rusqlite (sin cambios).

**Spec:** `docs/superpowers/specs/2026-11-30-busqueda-global-design.md`

## Global Constraints
- Resultados del más reciente al más antiguo; paginación por cursor opaco (no `MsgId`).
- Sin petición por pulsación: debounce ≈ 400 ms; respuestas obsoletas se descartan por `seq`.
- Página de 20 resultados; siguiente página al llegar al final de la lista.
- Chats secretos no se buscan en el servidor.
- Toda capa envolvente (`CachedBackend`, `MediaCacheLayer`, `ThreadScope`) **debe reenviar** `search_global` (un default `Err(unsupported())` rompió antes la búsqueda en chat).
- Sin texto/bloques de la UI de Telegram; estilo Brasa. Español en la interfaz y comentarios.
- Un solo push por tanda verificada; no empujar con un CI en curso. Tras cambiar código: `./.venv/bin/graphify update .`.
- Clippy: `cargo +1.99.1-x86_64-unknown-linux-gnu clippy --workspace --all-targets -- -D warnings`.
- Tests no deben asumir Linux (usar `Modifiers::COMMAND`, no depender de `open -R`).

## Review Focus
- Consulta solo de espacios o vacía: no lanza petición y vacía los resultados.
- Respuesta tardía de una consulta anterior no pisa la actual (`seq`).
- FloodWait: mensaje «Telegram pide esperar N s» + Reintentar, sin reintento automático.
- Resultado de un chat que no está en la lista de chats (peer desconocido): se pide usuario/grupo para mostrar su nombre.
- Mensaje borrado entre búsqueda y salto: aviso «Ese mensaje ya no existe.» y se quita de la lista.
- Cursor agotado: no se pide más; página llena sin `next` no duplica.
- Resultado dentro de un foro abre el tema (`topic`), no la lista de temas.

---

### Task 1: Tipos de tc-core, método del trait y reenvío en las capas
**Files:**
- Create: `crates/tc-core/src/global_search.rs` (re-exportar en `lib.rs`)
- Modify: `crates/tc-core/src/api.rs` (junto a `search_in_chat`, ~L142), `crates/tc-core/src/forum.rs` (`ThreadScope`, ~L400), `crates/tc-store/src/cached.rs` (~L707), `crates/tc-store/src/media_cache.rs` (~L367)
- Test: `crates/tc-store/src/media_cache.rs` (módulo de tests), `crates/tc-store/src/cached_tests.rs`, tests de `ThreadScope` en tc-core

**Interfaces:**
- Produces: `GlobalCursor` (`#[derive(Debug, Clone, PartialEq, Eq)]`, `pub struct GlobalCursor(pub String)`, opaco: cada backend decide su contenido), `GlobalSearchQuery { pub text: String, pub cursor: Option<GlobalCursor>, pub limit: usize }` con `GlobalSearchQuery::new(text: impl Into<String>, limit: usize)` y `is_empty(&self) -> bool` (solo espacios), `GlobalHit { pub message: Message, pub topic: Option<MsgId> }`, `GlobalSearchPage { pub hits: Vec<GlobalHit>, pub next: Option<GlobalCursor> }` (`Default`), y `async fn search_global(&self, query: GlobalSearchQuery) -> BackendResult<GlobalSearchPage>` en `MessagesApi` con default `Err(unsupported())`.

- [ ] **Step 1: Escribir tests que fallan**: `layer_forwards_global_search` en `media_cache.rs` (un backend interno de prueba devuelve una página con 1 hit; la capa devuelve lo mismo, no `Unsupported`); igual `cached_forwards_global_search` en `cached_tests.rs` y `thread_scope_forwards_global_search` (sin filtrar por tema). Más `empty_global_query_rules`: `GlobalSearchQuery::new("  ", 20).is_empty()` es `true` y `new("hola", 20).is_empty()` es `false`.
- [ ] **Step 2: Ejecutar** `cargo test -p tc-core -p tc-store global` — espera FAIL (tipos inexistentes).
- [ ] **Step 3: Implementar** los tipos y el método con la firma de arriba; en cada capa, `self.inner.search_global(query).await` (en `CachedBackend`, vía `self.shared.inner`).
- [ ] **Step 4: Ejecutar** el mismo comando — espera PASS; `cargo build --workspace` sin errores.
- [ ] **Step 5: Commit** (no empujar): `git add -A && git commit -m "feat: tipos y método search_global con reenvío en todas las capas"`

### Task 2: Implementación en tc-mock
**Files:**
- Modify: `crates/tc-mock/src/search.rs`, `crates/tc-mock/src/lib.rs` (impl de `search_global`)
- Test: `crates/tc-mock/src/search.rs` (módulo tests)

**Interfaces:**
- Consumes: Task 1 (`GlobalSearchQuery`, `GlobalSearchPage`, `GlobalHit`, `GlobalCursor`).
- Produces: `MockBackend::search_global` busca con `tc_core::search::text_matches` en los mensajes de **todos** los chats no secretos, orden id/fecha descendente; `limit` respetado; `next = Some(GlobalCursor(<índice siguiente>.to_string()))` mientras queden más.

- [ ] **Step 1: Tests** `global_search_finds_across_chats` (la frase conocida del seed devuelve hits de ≥2 chats distintos, ordenados por fecha descendente), `global_search_paginates_without_duplicates` (con `limit` 2 se recorren todas las páginas, suma = total y sin ids repetidos por `(peer,id)`), `global_search_empty_query_is_empty_page`.
- [ ] **Step 2:** `cargo test -p tc-mock global` — FAIL.
- [ ] **Step 3: Implementar** `search_global` en el mock (y en `act_*` si el patrón del mock lo exige).
- [ ] **Step 4:** mismo comando — PASS.
- [ ] **Step 5: Commit.**

### Task 3: Implementación en tc-telegram (`messages.searchGlobal`)
**Files:**
- Modify: `crates/tc-telegram/src/search.rs`, `crates/tc-telegram/src/backend.rs` (delegación, como `search_in_chat` ~L596)
- Test: `crates/tc-telegram/src/tests/search.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces: `GrammersBackend::search_global` envía `tl::functions::messages::SearchGlobal { folder_id: None, q, filter: InputMessagesFilterEmpty, min_date: 0, max_date: 0, offset_rate, offset_peer, offset_id, limit (1..=100), broadcasts_only: false, groups_only: false, users_only: false }`. `GlobalCursor` serializa `"rate:peer_kind:peer_id:msg_id"` (formato interno privado con función `encode/decode` y test de ida y vuelta); `next` sale del último mensaje de la página (`next_rate` de `MessagesSlice`) y es `None` si la página trae menos de `limit`. Excluye chats secretos; ingiere usuarios/chats; `topic` = `reply_to_top_id` si el chat es foro y el mensaje responde a un tema.

- [ ] **Step 1: Tests** (transporte falso existente): `global_search_sends_search_global_with_cursor` (la petición lleva `q` y `limit`; la 2.ª página lleva el `offset_rate/peer/id` de la 1.ª), `global_search_ingests_peers_and_maps_hits`, `global_search_last_page_has_no_next`, `global_cursor_roundtrip`, `global_search_blank_query_does_not_call_server`, `global_search_floodwait_maps_to_flood_error`.
- [ ] **Step 2:** `cargo test -p tc-telegram global` — FAIL.
- [ ] **Step 3: Implementar** reutilizando `messages_of`, `ingest` y `cache().message()` como `search_with`.
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit.**

### Task 4: Estado y lógica en tc-ui
**Files:**
- Create: `crates/tc-ui/src/app/global_search.rs` (registrar en `app.rs`)
- Modify: `crates/tc-ui/src/app.rs` (`Msg::SearchChanged` ~L1325 y `Msg::ClearSearch`, campo `global: GlobalSearch`, `Msg::Global(GlobalMsg)`)
- Test: `crates/tc-ui/src/tests_global_search.rs`

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces: `pub struct GlobalSearch { seq: u64, term: String, hits: Vec<GlobalHit>, next: Option<GlobalCursor>, state: GlobalState }`, `enum GlobalState { Idle, Debouncing, Loading, Ready, Failed(String) }`, `enum GlobalMsg { Fire(u64), Results { seq: u64, append: bool, result: BackendResult<GlobalSearchPage> }, More, Retry, Open(usize) }`, constantes `GLOBAL_DEBOUNCE_MS = 400`, `GLOBAL_PAGE = 20`. `SearchChanged` reinicia el temporizador y, si el texto recortado queda vacío, limpia el estado.

- [ ] **Step 1: Tests** (con `MockBackend`): `typing_debounces_one_request`, `blank_query_clears_and_cancels`, `stale_response_is_discarded` (resultado con `seq` viejo no cambia `hits`), `more_appends_without_duplicates`, `floodwait_sets_failed_with_wait_text`, `retry_requests_again`, `unknown_peer_requests_user_or_group` (hit de peer fuera de `dialogs` dispara `want_user`/`want_group`).
- [ ] **Step 2:** `cargo test -p tc-ui global` — FAIL.
- [ ] **Step 3: Implementar** (patrón de `ChatSearch` en `app/find.rs`: `seq`, `Task::perform`, `find_error_text` para errores; FloodWait → «Telegram pide esperar N s»).
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit.**

### Task 5: Vista de resultados y abrir un resultado
**Files:**
- Create: `crates/tc-ui/src/view/global_search.rs` (registrar en `view/mod.rs`)
- Modify: `crates/tc-ui/src/view/sidebar.rs` (con `app.search` no vacío usar la vista nueva; quitar el aviso «hito posterior» ~L191), `crates/tc-ui/src/app/find.rs` (exponer un salto reutilizable `pub(crate) fn jump_to_message(&mut self, peer: PeerRef, id: MsgId) -> Task<Msg>`, extrayendo `find_jump`/`on_find_window` para que no dependan de `ChatSearch` activo), `crates/tc-ui/src/app/forum.rs` (abrir tema si `topic` es `Some`)
- Test: `crates/tc-ui/src/tests_global_search.rs` (ampliar)

**Interfaces:**
- Consumes: Task 4 (`GlobalMsg::Open(usize)`, `GlobalSearch.hits`).
- Produces: fila de resultado (chat, remitente, fecha corta, fragmento con `highlight_ranges`), secciones «Chats» y «Mensajes», estados cargando / «Sin mensajes con «…»» / error + «Reintentar», sentinela «Cargar más» al final.

- [ ] **Step 1: Tests**: `open_result_opens_chat_and_jumps` (tras `GlobalMsg::Open(0)`, `conv.peer` es el del hit y el mensaje queda visible), `open_result_in_forum_opens_topic`, `deleted_target_toasts_and_removes_hit` («Ese mensaje ya no existe.»), `empty_results_text_has_no_hito_posterior`, `with_empty_search_sidebar_is_unchanged_virtual_list`.
- [ ] **Step 2:** `cargo test -p tc-ui global` — FAIL.
- [ ] **Step 3: Implementar** vista y apertura; el aviso antiguo desaparece, no se sustituye por otro.
- [ ] **Step 4:** PASS; `cargo test --workspace`.
- [ ] **Step 5: Commit.**

### Task 6: Capturas, documentación y verificación
**Files:**
- Create: `crates/tc-ui/src/tests_global_search_shots.rs`, `docs/adr/0014-busqueda-global.md`, `docs/design/screens/s37-busqueda-global-*.png`
- Modify: `docs/design/system.md`, `replica/features.csv` (fila «Búsqueda global (chats contactos mensajes)» con `clone=partial` y la nota; mantener finales de línea `\n`), `docs/logs/log.md`, `docs/agents/registry.md`, `replica/bugs.md` si aparece algo

- [ ] **Step 1:** Capturas (patrón de `tests_newchat_shots.rs`): resultados, cargando, sin resultados, error. Comprobarlas a ojo.
- [ ] **Step 2:** Documentación y CSV; ejecutar `python3 ~/.claude/plugins/cache/replica-skill/replica-skill/1.0.0/replica-diff/parity.py replica/features.csv` y anotar la nueva paridad.
- [ ] **Step 3:** `cargo +1.99.1-x86_64-unknown-linux-gnu clippy --workspace --all-targets -- -D warnings` y `cargo test --workspace` — sin errores. `./.venv/bin/graphify update .`
- [ ] **Step 4:** Commit y **un** push; vigilar el CI con `gh run watch` en segundo plano y confirmar las tres plataformas.
- [ ] **Step 5:** Dar al usuario el comando y la lista de pruebas con Telegram real (frase antigua, paginar, abrir resultado, resultado en foro, FloodWait).
