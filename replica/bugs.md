# Bugs (replica-test, 2026-11-14)

Solo lo reproducido. Entorno: Linux, `cargo test`, `MockBackend`; nada contra Telegram real.

## B-01 (S3) Texto de más de 4096 caracteres: burbuja condenada y aviso equivocado
- Pasos: abrir cualquier chat, pegar 4097 caracteres en el compositor, Enter.
- Esperado: aviso claro («Máximo 4096 caracteres») y no se envía (T-F04-04 del plan).
- Actual: `App::send` (crates/tc-ui/src/app.rs, `fn send`) solo comprueba vacío/permiso; crea la burbuja pendiente. El backend real (`tc-telegram`, `MAX_TEXT` = 4096) lo rechaza con `InvalidInput("text")` y `error_text` responde «No se puede enviar un mensaje vacío.»; la burbuja queda en Failed y «Reintentar» fallará siempre. El mismo texto engañoso sale con `MESSAGE_NOT_MODIFIED` al editar sin cambios y `MESSAGE_TOO_LONG`. El mock tampoco valida el límite, así que la divergencia mock/real oculta el fallo.
- Evidencia: `cargo test -p tc-ui tests_qa -- --ignored` → `f04_texto_de_mas_de_4096_avisa_y_no_deja_burbuja` FALLA («no debe crear burbuja pendiente», 61 ≠ 60). Test en crates/tc-ui/src/tests_qa.rs.
- Arreglo propuesto (no aplicado, se pidió no tocar código): comprobar `chars().count() > 4096` en `send` con toast propio, distinguir `InvalidInput` por campo/causa en `error_text`, y validar el límite también en el mock.
- Estado: abierto.

## B-02 (S2) Los no leídos no se sincronizan con lo leído en otros dispositivos (2026-11-15)
- Informado por el usuario con Telegram real: un chat privado con 23 no leídos, leído en el móvil y luego desde Parlo (se
  puso a 0), vuelve a salir con 23 al reabrir Parlo. Falla también con Parlo abierto, en foros (General y temas) y con
  menciones (@) que no se van.
- Nota: la app real compone `MediaCacheLayer<GrammersBackend>`; `CachedBackend` (SQLite) no está en ese camino, así que la
  caché local no era la causa del «23».
- Causas raíz (cada una reproducida con prueba antes de arreglar):
  1. **El estado de updates nunca se guardaba** (`tc-telegram/src/lib.rs`): grammers no copia pts/qts/canales a la sesión por
     su cuenta (`UpdatesReceiver::sync_update_state`) y Parlo no lo llamaba. La sesión se quedaba con el estado del primer
     inicio de sesión y cada arranque con `catch_up` repetía todo lo ya visto.
  2. **Los mensajes repetidos volvían a contar** (`events.rs`, `Cache::bump`): todo entrante sumaba 1 aunque su id fuera
     ≤ `read_inbox_max_id`. En la diferencia la lectura llega antes que los mensajes, así que el contador quedaba en 0 + 23.
     Prueba `la_diferencia_repetida_no_vuelve_a_subir_el_contador` (fallaba con 23).
  3. **Una lectura antigua repetida pisaba el contador** (`read_inbox`): se aplicaba `still_unread_count` aunque `max_id`
     fuera menor que lo ya leído. Prueba `una_lectura_antigua_repetida_no_pisa_un_contador_mas_nuevo` (12 en vez de 2).
  4. **Lectura de un chat sin cargar en el backend**: solo salía `ReadInbox` (sin `DialogUpserted`) y la UI lo ignoraba para
     la lista. Prueba `lectura_de_un_chat_sin_cargar_trae_su_fila_del_servidor` y, en la UI,
     `read_inbox_de_otro_dispositivo_baja_la_insignia_sin_dialog_upserted`.
  5. **Updates sin tratar**: `updateDialogUnreadMark` (marca «no leído» de otro dispositivo),
     `updateReadMessagesContents`/`updateChannelReadMessagesContents` (menciones vistas en otro dispositivo). Pruebas
     `marca_de_no_leido_quitada_en_otro_dispositivo`, `menciones_leidas_en_otro_dispositivo_refrescan_la_fila`.
  6. **Foros**: `updateReadChannelDiscussionInbox` solo ponía el tema a 0 si se leía hasta el final (a medias no cambiaba) y
     nunca tocaba la fila del grupo en la lista ni las menciones del tema. Prueba
     `tema_leido_en_otro_dispositivo_refresca_tema_y_grupo`.
  7. **Menciones desde Parlo**: `readHistory`/`readDiscussion` no quitan las menciones en el servidor y Parlo nunca llamaba a
     `messages.readMentions`: el «@» volvía con el siguiente `getDialogs`. Prueba
     `leer_hasta_el_final_limpia_las_menciones_en_el_servidor`.
  8. **Reconexión**: tras una caída larga `getDifference` puede ser «demasiado larga» (grammers la descarta sin avisar) y
     nada volvía a pedir la lista. Prueba `al_volver_la_red_se_vuelve_a_pedir_la_lista_y_los_temas_quedan_viejos`.
  9. (Solo `CachedBackend`, hoy sin usar en la app) el refresco en segundo plano comparaba con la base y no con lo servido a
     la UI: si un evento ponía la base al día entre medias, la UI se quedaba con el valor viejo. Prueba
     `el_refresco_anuncia_lo_que_difiere_de_lo_servido_aunque_la_base_ya_este_al_dia`.
- Arreglo: `UpdateSource::sync_state` (el bombeo guarda el estado tras un lote, como mucho cada 5 s); `bump` no cuenta lo ya
  leído; `read_inbox` ignora lecturas más viejas; `events::Applied` gana `refresh`/`refresh_topics` y el bombeo pide en
  segundo plano `messages.getPeerDialogs` (filas) y `messages.getForumTopicsByID` (temas) para lo que no se puede aplicar
  a partir del update (chat sin cargar, menciones vistas, tema leído, lectura de un hilo, marca de un chat sin cargar);
  `mark_read` hasta el final y `mark_topic_read` hasta el final llaman a `messages.readMentions` si había menciones;
  `mark_topic_read` refresca la fila del grupo; la UI aplica `ReadInbox` a la fila (salvo foros) y recarga la lista al
  volver la red tras «sin red»; `CachedBackend` anuncia lo que difiere de lo servido. Sin cambios de contrato en tc-core.
- Estado: arreglado con pruebas (transporte falso y mock). NO verificado contra Telegram real.

## Por comprobar (no reproducido)
- P-01 Borrador: no hay test del ciclo UI (`save_draft_task` al cambiar de chat y restauración en `open`); solo la persistencia. Comprobar a mano que el borrador y su cita sobreviven al cambio de chat y al reinicio.
- P-02 `Msg::StartEdit(id)` acepta cualquier id sin comprobar que el mensaje sea propio; la UI quizá solo lo ofrece en los propios. Comprobar que el menú contextual de un mensaje ajeno no ofrece «Editar».
- P-03 Clic en la cita para saltar a un mensaje aún no cargado (F05-E3): sin test.
- P-04 Compensación de scroll con mensaje entrante leyendo más arriba (`row_height_estimate`): solo visual.
- P-05 Captura `conversacion-gifs-wgpu.png`: en la barra lateral, la insignia de «Sin leer» (11) se solapa con el icono y los iconos de «Personas»/«Grupos» quedan recortados por su insignia; posible S4 visual, falta confirmar en vivo.
- P-06 Accesibilidad: sin etiquetas para lector de pantalla verificadas; foco visible con Tab sin comprobar.
- P-07 Todo contra la red real (login, envío, límites, flood, medios, reacciones, GIFs MP4/TGS, secretos interoperables) nunca se ha ejecutado.

## Por severidad
S1: 0 · S2: 1 (B-02, arreglado) · S3: 1 (B-01) · S4: 0 (P-05 pendiente de confirmar)
