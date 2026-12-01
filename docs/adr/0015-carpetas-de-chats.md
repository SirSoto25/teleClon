# ADR-0015: Carpetas de chats de la cuenta

- **Fecha:** 2026-12-01 · **Estado:** aceptado, entrega 1 (ver) implementada en tc-core, tc-telegram, tc-mock, capas de tc-store y tc-ui.
  Probado con el mock y el transporte falso; sin Telegram real. La entrega 2 (crear, editar, borrar, ordenar) tendrá su propio plan.
- **Contexto:** el usuario ya usa carpetas en Telegram y quiere verlas y crearlas desde Parlo. Las carpetas son de la cuenta y viven en el servidor.
- **Diseño y plan:** `docs/superpowers/specs/2026-12-01-carpetas-de-chats-design.md`, `docs/superpowers/plans/2026-12-01-carpetas-de-chats.md`.

## Decisiones
1. **Carpetas de la cuenta sincronizadas** (`messages.getDialogFilters`; `updateDialogFilter/Order/Filters` → `BackendEvent::FoldersChanged`). Descartadas: leer del servidor y crear en local (dos juegos desincronizados) y todo local.
2. **Contrato:** `ChatFolder` (reglas, sin chats) y `DialogsApi::folders()` por defecto «no soportado»; reenviado en `ThreadScope`, `CachedBackend` y `MediaCacheLayer` con un test por capa.
3. **Caché:** `CachedBackend` guarda la lista en `meta` (clave `chat_folders`, JSON) y la sirve ante errores transitorios; sin caché y sin red, error (la UI no avisa).
4. **Pertenencia en la UI:** el servidor no da los chats de cada carpeta; se evalúa sobre los diálogos cargados: excluido a mano → no; incluido o fijado a mano → sí (ignora los filtros de exclusión); si no, por tipo y filtros silenciados/leídos/archivados. Fijados arriba en su orden.
5. **Raíl:** los cinco filtros fijos se mantienen; tras un separador, las carpetas en el orden del servidor, con scroll sin barra. `Folder::Account(id)`. Si la activa desaparece, vuelve a «Todos». `DialogFilterDefault` se ignora; `Chatlist` se lee solo con sus chats.

## Consecuencias
- Un chat antiguo aún no cargado tarda en aparecer en su carpeta; `include_peers` de chats sin cargar no se ven hasta que lleguen.
- NO verificado contra Telegram real: orden y límites de carpetas, `include_peers` con chats sin cargar, `updateDialogFilters`.
