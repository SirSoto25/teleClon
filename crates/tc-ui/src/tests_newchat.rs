//! «Nuevo chat» (S36) contra el mock: filtro de contactos sin acentos ni mayúsculas, abrir un chat
//! privado sin enviar nada, buscar `@usuario`/teléfono fuera de los contactos (respuestas obsoletas,
//! sin resultado, error), crear un grupo básico (validación, límite, errores en español, invitados
//! que no se dejan añadir) y teclado. Como en el resto de pruebas, las `Task` no se ejecutan: la
//! prueba entrega los resultados como lo haría iced.

use std::sync::Arc;

use futures::StreamExt;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use tc_core::*;
use tc_mock::{FIRST_NEW_GROUP, MockBackend, MockConfig, PRIVATE_STRANGER, STRANGER};
use tc_theme::ThemeKind;

use crate::app::new_chat::{NewChatMsg, NewChatTab, Remote};
use crate::app::{App, Backend, Flags, Msg, Overlay};

const NOW: i64 = 1_762_430_400;
const LUCIA: UserId = UserId(1001);
const MATEO: UserId = UserId(1002);

async fn boot() -> (App, Arc<MockBackend>) {
    let mock = Arc::new(MockBackend::new(MockConfig { now: Some(NOW), ..Default::default() }));
    let backend: Backend = mock.clone();
    let (mut app, _) = App::new(Flags { theme: ThemeKind::Dark, ..Flags::new(backend.clone()) });
    let _ = app.update(Msg::Me(backend.me().await));
    let _ = app.update(Msg::Contacts(backend.contacts().await));
    let _ = app.update(Msg::DialogsLoaded(backend.dialogs(DialogsPage { offset: 0, limit: 500, archived: false }).await));
    (app, mock)
}

fn nc(m: NewChatMsg) -> Msg {
    Msg::NewChat(m)
}

fn key(k: Key) -> Msg {
    Msg::Key(keyboard::Event::KeyPressed {
        key: k.clone(),
        modified_key: k,
        physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
        location: keyboard::Location::Standard,
        modifiers: Modifiers::empty(),
        text: None,
        repeat: false,
    })
}

fn names(app: &App, q: &str) -> Vec<String> {
    app.new_chat_candidates(q).iter().map(|u| u.display_name()).collect()
}

/// Escribe en el buscador, pide la búsqueda en la red y entrega la respuesta del mock.
async fn lookup(app: &mut App, mock: &MockBackend, q: &str) {
    let _ = app.update(nc(NewChatMsg::Query(q.into())));
    let _ = app.update(nc(NewChatMsg::Lookup));
    assert_eq!(app.new_chat().unwrap().remote_now(), Some(&Remote::Searching));
    let result = mock.resolve_username(q).await;
    let _ = app.update(nc(NewChatMsg::Resolved { query: q.trim().into(), result }));
}

fn error(app: &App) -> Option<String> {
    app.new_chat().and_then(|n| n.error.clone())
}

#[tokio::test]
async fn el_filtro_ignora_acentos_y_mayusculas_y_busca_por_usuario() {
    let (mut app, _) = boot().await;
    let _ = app.update(nc(NewChatMsg::Open));
    assert!(matches!(app.overlay, Some(Overlay::NewChat(_))));
    assert_eq!(names(&app, "LUCIA"), ["Lucía Barrientos"]);
    assert_eq!(names(&app, "iñigo"), names(&app, "inigo"));
    assert_eq!(names(&app, "@mquiro"), ["Mateo Quiroga"]);
    // Todos los contactos sin filtro, ordenados por nombre; ni yo ni los desconocidos.
    let all = app.new_chat_candidates("");
    assert_eq!(all.len(), 20);
    assert!(all.iter().all(|u| u.is_contact && u.id != STRANGER));
    assert!(all.windows(2).all(|w| crate::format::fold(&w[0].display_name()) <= crate::format::fold(&w[1].display_name())));
    // Un nombre suelto no ofrece buscar en la red; un @ o un teléfono, sí.
    let _ = app.update(nc(NewChatMsg::Query("lucia".into())));
    assert!(app.new_chat().unwrap().lookup().is_none());
    let _ = app.update(nc(NewChatMsg::Query("+34 600 111 222".into())));
    assert!(app.new_chat().unwrap().lookup().is_some());
}

#[tokio::test]
async fn elegir_un_contacto_abre_su_chat_sin_enviar_nada() {
    let (mut app, mock) = boot().await;
    let before = mock.history(PeerRef::User(LUCIA), Anchor::Latest, 5).await.unwrap();
    let _ = app.update(nc(NewChatMsg::Open));
    let _ = app.update(nc(NewChatMsg::Query("lucía".into())));
    let _ = app.update(nc(NewChatMsg::Pick(LUCIA)));
    assert!(app.overlay.is_none());
    assert_eq!(app.conv.as_ref().map(|c| c.peer), Some(PeerRef::User(LUCIA)));
    assert_eq!(app.composer.text().trim(), "");
    assert_eq!(mock.history(PeerRef::User(LUCIA), Anchor::Latest, 5).await.unwrap(), before, "no se envía nada");

    // Enter con un único contacto que coincide también lo abre.
    let _ = app.update(nc(NewChatMsg::Open));
    let _ = app.update(nc(NewChatMsg::Query("quiroga".into())));
    let _ = app.update(key(Key::Named(Named::Enter)));
    assert_eq!(app.conv.as_ref().map(|c| c.peer), Some(PeerRef::User(MATEO)));
    // Esc cierra el diálogo sin más.
    let _ = app.update(nc(NewChatMsg::Open));
    let _ = app.update(Msg::Escape);
    assert!(app.overlay.is_none());
}

#[tokio::test]
async fn buscar_por_usuario_fuera_de_los_contactos_y_abrir_el_chat() {
    let (mut app, mock) = boot().await;
    let _ = app.update(nc(NewChatMsg::Open));
    lookup(&mut app, &mock, "@carmen_vidal").await;
    assert_eq!(app.new_chat().unwrap().remote_now(), Some(&Remote::Found(STRANGER)));
    assert_eq!(app.new_chat_found().map(|u| u.display_name()), Some("Carmen Vidal".into()));
    assert!(app.new_chat_candidates("@carmen_vidal").is_empty(), "no está entre los contactos");
    // Enter abre a la persona encontrada; la cabecera ya sabe su nombre aunque no haya fila.
    let _ = app.update(key(Key::Named(Named::Enter)));
    let peer = PeerRef::User(STRANGER);
    assert_eq!(app.conv.as_ref().map(|c| c.peer), Some(peer));
    assert!(app.dialog(peer).is_none());
    assert_eq!(app.known_title(peer).as_deref(), Some("Carmen Vidal"));
    let result = mock.history(peer, Anchor::Latest, crate::conv::PAGE).await;
    assert_eq!(result, Ok(vec![]));
    let _ = app.update(Msg::History { peer, older: false, result });
    assert!(app.conv.as_ref().unwrap().error.is_none());
    // El primer mensaje crea la fila en la lista.
    let mut ev = mock.events();
    mock.send_text(peer, OutgoingText { text: "Hola".into(), entities: vec![], reply_to: None, random_id: RandomId(9) }).await.unwrap();
    while let Some(e) = ev.next().await {
        let row = matches!(&e, BackendEvent::DialogUpserted(d) if d.peer == peer);
        let _ = app.update(Msg::Backend(e));
        if row {
            break;
        }
    }
    assert_eq!(app.dialog(peer).map(|d| d.title.as_str()), Some("Carmen Vidal"));
}

#[tokio::test]
async fn telefono_sin_resultado_respuesta_obsoleta_y_error() {
    let (mut app, mock) = boot().await;
    let _ = app.update(nc(NewChatMsg::Open));
    lookup(&mut app, &mock, "+34 600 333 444").await;
    assert_eq!(app.new_chat().unwrap().remote_now(), Some(&Remote::Found(PRIVATE_STRANGER)));
    lookup(&mut app, &mock, "@nadie_aqui").await;
    assert_eq!(app.new_chat().unwrap().remote_now(), Some(&Remote::Missing));
    // Cambiar lo escrito deja el resultado anterior fuera de juego.
    let _ = app.update(nc(NewChatMsg::Query("@nadie_aqu".into())));
    assert_eq!(app.new_chat().unwrap().remote_now(), None);
    // Una respuesta que llega tarde (de otra consulta) se descarta.
    let _ = app.update(nc(NewChatMsg::Query("@hugo_prieto".into())));
    let _ = app.update(nc(NewChatMsg::Lookup));
    let stale = mock.resolve_username("@carmen_vidal").await;
    let _ = app.update(nc(NewChatMsg::Resolved { query: "@carmen_vidal".into(), result: stale }));
    assert_eq!(app.new_chat().unwrap().remote_now(), Some(&Remote::Searching));
    // Sin red: error en español y se puede reintentar.
    let _ = app.update(nc(NewChatMsg::Resolved { query: "@hugo_prieto".into(), result: Err(BackendError::Network) }));
    assert_eq!(app.new_chat().unwrap().remote_now(), Some(&Remote::Failed("Sin conexión: no se puede buscar ahora.".into())));
    let _ = app.update(nc(NewChatMsg::Lookup));
    assert_eq!(app.new_chat().unwrap().remote_now(), Some(&Remote::Searching));
    // Un backend sin la función lo explica.
    let _ = app.update(nc(NewChatMsg::Resolved { query: "@hugo_prieto".into(), result: Err(BackendError::Forbidden(UNSUPPORTED.into())) }));
    assert!(matches!(app.new_chat().unwrap().remote_now(), Some(Remote::Failed(t)) if t.contains("no permite buscar")));
}

#[tokio::test]
async fn crear_grupo_valida_crea_y_abre_el_grupo() {
    let (mut app, mock) = boot().await;
    let _ = app.update(nc(NewChatMsg::Open));
    let _ = app.update(nc(NewChatMsg::Tab(NewChatTab::Group)));
    let _ = app.update(nc(NewChatMsg::Create));
    assert_eq!(error(&app).as_deref(), Some("Elige al menos a una persona."));
    let _ = app.update(nc(NewChatMsg::Pick(LUCIA)));
    assert_eq!(error(&app), None, "elegir quita el error");
    let _ = app.update(nc(NewChatMsg::Pick(MATEO)));
    let _ = app.update(nc(NewChatMsg::Pick(MATEO)));
    let _ = app.update(nc(NewChatMsg::Pick(MATEO)));
    assert_eq!(app.new_chat().unwrap().selected, [LUCIA, MATEO], "marcar dos veces desmarca");
    assert!(app.conv.is_none(), "en «Grupo» elegir no abre el chat");
    let _ = app.update(nc(NewChatMsg::Title("   ".into())));
    let _ = app.update(key(Key::Named(Named::Enter)));
    assert_eq!(error(&app).as_deref(), Some("Escribe un nombre para el grupo."));
    // El nombre se corta al máximo de Telegram.
    let _ = app.update(nc(NewChatMsg::Title("x".repeat(300))));
    assert_eq!(app.new_chat().unwrap().title.chars().count(), GROUP_TITLE_MAX_CHARS);
    let _ = app.update(nc(NewChatMsg::Title("Excursión al Moncayo".into())));
    let _ = app.update(nc(NewChatMsg::Create));
    assert!(app.new_chat().unwrap().busy);
    let _ = app.update(nc(NewChatMsg::Create));
    let mut ev = mock.events();
    let r = mock.create_group("Excursión al Moncayo".into(), vec![LUCIA, MATEO]).await;
    let _ = app.update(nc(NewChatMsg::Created(r)));
    let peer = PeerRef::Group(FIRST_NEW_GROUP);
    assert!(app.overlay.is_none());
    assert_eq!(app.conv.as_ref().map(|c| c.peer), Some(peer));
    assert_eq!(app.known_title(peer).as_deref(), Some("Excursión al Moncayo"));
    assert!(app.toasts.is_empty());
    let Some(e) = ev.next().await else { panic!("fila del grupo") };
    let _ = app.update(Msg::Backend(e));
    assert_eq!(app.dialog(peer).map(|d| d.title.as_str()), Some("Excursión al Moncayo"));
}

#[tokio::test]
async fn quien_no_se_deja_anadir_se_avisa_y_los_errores_van_en_espanol() {
    let (mut app, mock) = boot().await;
    let _ = app.update(nc(NewChatMsg::Open));
    let _ = app.update(nc(NewChatMsg::Tab(NewChatTab::Group)));
    lookup(&mut app, &mock, "@hugo_prieto").await;
    let _ = app.update(nc(NewChatMsg::Pick(PRIVATE_STRANGER)));
    let _ = app.update(nc(NewChatMsg::Title("Vecinos".into())));
    let _ = app.update(nc(NewChatMsg::Create));
    let r = mock.create_group("Vecinos".into(), vec![PRIVATE_STRANGER]).await;
    let _ = app.update(nc(NewChatMsg::Created(r)));
    let n = app.new_chat().expect("sigue abierto");
    assert!(!n.busy);
    assert_eq!(n.error.as_deref(), Some("Su privacidad no permite añadir a estas personas a un grupo. Elige a otras."));

    let _ = app.update(nc(NewChatMsg::Pick(LUCIA)));
    let _ = app.update(nc(NewChatMsg::Create));
    let r = mock.create_group("Vecinos".into(), vec![PRIVATE_STRANGER, LUCIA]).await;
    let _ = app.update(nc(NewChatMsg::Created(r)));
    assert!(app.overlay.is_none());
    assert_eq!(app.toasts.last().map(|t| t.text.as_str()), Some("Grupo creado. No se pudo añadir a Hugo Prieto: su privacidad no lo permite."));

    // Cada error de la red con su texto.
    for (e, want) in [
        (BackendError::Forbidden("USERS_TOO_MUCH".into()), "como mucho 200 miembros"),
        (BackendError::Forbidden("USER_NOT_MUTUAL_CONTACT".into()), "también te tenga"),
        (BackendError::Forbidden("PEER_FLOOD".into()), "ha limitado tu cuenta"),
        (BackendError::Forbidden(UNSUPPORTED.into()), "no permite crear grupos"),
        (BackendError::InvalidInput("title"), "Escribe un nombre"),
        (BackendError::Network, "Sin conexión"),
    ] {
        let _ = app.update(nc(NewChatMsg::Open));
        let _ = app.update(nc(NewChatMsg::Tab(NewChatTab::Group)));
        let _ = app.update(nc(NewChatMsg::Pick(LUCIA)));
        let _ = app.update(nc(NewChatMsg::Title("Prueba".into())));
        let _ = app.update(nc(NewChatMsg::Create));
        let _ = app.update(nc(NewChatMsg::Created(Err(e))));
        assert!(error(&app).is_some_and(|t| t.contains(want)), "{want}: {:?}", error(&app));
    }
}

#[tokio::test]
async fn no_se_pueden_elegir_mas_de_los_que_caben_en_un_grupo_basico() {
    let (mut app, _) = boot().await;
    // Contactos de sobra para pasar del límite.
    for i in 0..BASIC_GROUP_MAX_MEMBERS as i64 {
        let id = UserId(50_000 + i);
        let u = User { id, first_name: format!("Persona {i}"), last_name: String::new(), username: None, status: UserStatus::Recently, is_contact: true, is_bot: false, photo: None };
        app.users.insert(id, u);
    }
    let _ = app.update(nc(NewChatMsg::Open));
    let _ = app.update(nc(NewChatMsg::Tab(NewChatTab::Group)));
    for i in 0..BASIC_GROUP_MAX_MEMBERS as i64 {
        let _ = app.update(nc(NewChatMsg::Pick(UserId(50_000 + i))));
    }
    let n = app.new_chat().unwrap();
    assert_eq!(n.selected.len(), BASIC_GROUP_MAX_MEMBERS - 1, "yo cuento como miembro");
    assert!(n.error.as_deref().is_some_and(|t| t.contains("como mucho 200")));
}
