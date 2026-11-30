# ADR-0014: Búsqueda global de mensajes

- **Fecha:** 2026-11-30 · **Estado:** aceptado (implementado en tc-core, tc-telegram, tc-mock, capas de tc-store y tc-ui).
  Probado con el mock y el transporte falso; sin Telegram real.
- **Contexto:** el usuario busca sobre todo mensajes antiguos por una frase sin saber el chat. La caja del lateral solo
  filtraba chats por nombre. El historial antiguo no está descargado: solo lo tiene el servidor.
- **Diseño y plan:** `docs/superpowers/specs/2026-11-30-busqueda-global-design.md`, `docs/superpowers/plans/2026-11-30-busqueda-global.md`.

## Decisiones
1. **Solo servidor** (`messages.searchGlobal`); sin FTS5 local (no vería lo no descargado). Híbrido queda como mejora futura.
2. **Contrato** (`tc-core/src/global_search.rs`): `MessagesApi::search_global(GlobalSearchQuery) -> GlobalSearchPage`, por defecto
   «no soportado». `GlobalHit { message, topic }` (el mensaje ya trae su chat; `topic` es el tema si el chat es un foro).
   El **cursor es opaco** (`GlobalCursor(String)`): Telegram pagina con `offset_rate + offset_peer + offset_id`, no con un `MsgId`.
3. **Reenvío obligatorio** en `CachedBackend`, `MediaCacheLayer` y `ThreadScope` (lección de la búsqueda en chat), con un test por capa.
4. **tc-telegram:** cursor `fecha|u|g|chat|mensaje`; `next_rate` del `messagesSlice`; página llena ⇒ hay más; secretos fuera; tema de foro con `forum::topic_of`.
5. **UI:** con texto en la caja, la lista pasa a una vista de resultados sin virtualizar («Chats» por nombre + «Mensajes»). Espera de 400 ms,
   descarte por `seq`, 20 por página, siguiente al llegar abajo, FloodWait con aviso y «Reintentar». Abrir un resultado pide la ventana
   `Anchor::Around` desde `open` y coloca la vista con el mismo salto de la búsqueda en chat (`replace_window`/`find_scroll`); en un foro abre el tema.

## Consecuencias
- Necesita red; cada búsqueda es una petición (con espera para no provocar FloodWait).
- NO verificado contra Telegram real: formato del cursor con servidores reales, orden y límites de `searchGlobal`, FloodWait.
