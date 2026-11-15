//! Diálogo «Nuevo chat» (S36): pestañas «Mensaje» y «Grupo», buscador de contactos, búsqueda de
//! `@usuario`/teléfono en la red y, en «Grupo», nombre + personas elegidas. Lógica en `app/new_chat.rs`.

use iced::widget::{Column, button, column, container, row, scrollable, text_input};
use iced::{Alignment, Element, Length, Padding};
use tc_core::{BASIC_GROUP_MAX_MEMBERS, Lookup, PeerRef, User};
use tc_theme::tokens::{layout, radius, space, text as ts};

use crate::app::new_chat::{FILTER_ID, NewChat, NewChatMsg, NewChatTab, Remote, TITLE_ID};
use crate::app::{App, Msg};
use crate::format;
use crate::icon::{Icon, icon};
use crate::style::{self, c};
use crate::widgets::{avatar_photo, hfill, t, t1};

fn nm(m: NewChatMsg) -> Msg {
    Msg::NewChat(m)
}

fn tab<'a>(app: &App, label: &'a str, ic: Icon, active: bool, to: NewChatTab) -> Element<'a, Msg> {
    let b = app.brasa;
    let color = c(if active { b.p.text } else { b.p.text_muted });
    let inner = row![icon(ic, layout::ICON_SM, if active { c(b.p.accent_text) } else { color }), t1(label, if active { ts::UI_STRONG } else { ts::UI }, color)]
        .spacing(space::S2)
        .align_y(Alignment::Center);
    button(container(inner).center_y(Length::Fixed(28.0))).padding([0, 12]).style(style::filter_chip(b, active)).on_press(nm(NewChatMsg::Tab(to))).into()
}

fn field<'a>(app: &App, id: &'static str, placeholder: &'a str, value: &'a str, on: fn(String) -> Msg, error: bool) -> Element<'a, Msg> {
    text_input(placeholder, value)
        .id(id)
        .on_input(on)
        .on_submit(nm(NewChatMsg::Submit))
        .padding(Padding::from([10.0, 12.0]))
        .size(ts::UI.size)
        .font(style::font_of(ts::UI))
        .style(style::field_input(app.brasa, error))
        .into()
}

/// Fila de una persona: avatar, nombre y `@usuario` (o «No está en tus contactos»); en «Grupo»,
/// check a la derecha si está elegida.
fn person<'a>(app: &'a App, u: &'a User, n: &NewChat) -> Element<'a, Msg> {
    let b = app.brasa;
    let name = u.display_name();
    let chosen = n.tab == NewChatTab::Group && n.selected.contains(&u.id);
    let sub = match (&u.username, u.is_contact) {
        (Some(h), true) => format!("@{h}"),
        (Some(h), false) => format!("@{h} · no está en tus contactos"),
        (None, false) => "No está en tus contactos".to_string(),
        (None, true) => String::new(),
    };
    let mut text = column![t1(format::ellipsize(&format::plain_letters(&name), 36), ts::UI_STRONG, c(b.p.text))];
    if !sub.is_empty() {
        text = text.push(t1(sub, ts::CAPTION, c(b.p.text_muted)));
    }
    let mut r = row![avatar_photo(&name, u.id.0, layout::AVATAR_MD, None, app.avatar_handle(PeerRef::User(u.id), u.photo), b), text]
        .spacing(space::S3)
        .align_y(Alignment::Center);
    if n.tab == NewChatTab::Group {
        let mark = if chosen { icon(Icon::Check, layout::ICON_MD, c(b.p.accent_text)) } else { icon(Icon::Plus, layout::ICON_MD, c(b.p.text_muted)) };
        r = r.push(hfill()).push(mark);
    }
    button(r).width(Length::Fill).padding([6, 8]).style(style::option_row(b, chosen)).on_press(nm(NewChatMsg::Pick(u.id))).into()
}

/// Lo que se puede buscar fuera de los contactos y su estado.
fn remote_row<'a>(app: &'a App, n: &'a NewChat) -> Option<Element<'a, Msg>> {
    let b = app.brasa;
    let what = match n.lookup()? {
        Lookup::Username(u) => format!("@{u}"),
        Lookup::Phone(_) => n.query.trim().to_string(),
    };
    let muted = c(b.p.text_muted);
    Some(match n.remote_now() {
        None => button(row![icon(Icon::Search, layout::ICON_MD, c(b.p.accent_text)), t1(format!("Buscar {what} en Telegram"), ts::UI_STRONG, c(b.p.text))].spacing(space::S3).align_y(Alignment::Center))
            .width(Length::Fill)
            .padding([10, 8])
            .style(style::option_row(b, false))
            .on_press(nm(NewChatMsg::Lookup))
            .into(),
        Some(Remote::Searching) => container(t1(format!("Buscando {what}…"), ts::UI, muted)).padding([10, 8]).into(),
        Some(Remote::Found(id)) => match app.users.get(id) {
            Some(u) => person(app, u, n),
            None => container(t1("No hay nadie con ese usuario o número.", ts::UI, muted)).padding([10, 8]).into(),
        },
        Some(Remote::Missing) => container(t1(format!("No hay nadie en Telegram con {what}."), ts::UI, muted)).padding([10, 8]).into(),
        Some(Remote::Failed(e)) => row![
            t(e.as_str(), ts::UI, c(b.p.danger)),
            hfill(),
            button(t1("Reintentar", ts::UI_STRONG, c(b.p.text))).padding([6, 12]).style(style::ghost(b, radius::MD)).on_press(nm(NewChatMsg::Lookup)),
        ]
        .spacing(space::S2)
        .align_y(Alignment::Center)
        .padding([4, 8])
        .into(),
    })
}

pub fn panel<'a>(app: &'a App, n: &'a NewChat) -> Element<'a, Msg> {
    let b = app.brasa;
    let muted = c(b.p.text_muted);
    let group = n.tab == NewChatTab::Group;

    let mut col: Column<'a, Msg> = column![
        row![icon(Icon::Edit, layout::ICON_LG, c(b.p.accent_text)), t1("Nuevo chat", ts::TITLE, c(b.p.text))].spacing(space::S2).align_y(Alignment::Center),
        row![tab(app, "Mensaje", Icon::User, !group, NewChatTab::Message), tab(app, "Grupo", Icon::Users, group, NewChatTab::Group)].spacing(space::S2),
    ]
    .spacing(space::S3);

    if group {
        col = col.push(field(app, TITLE_ID, "Nombre del grupo", &n.title, |v| nm(NewChatMsg::Title(v)), false));
        let count = if n.selected.is_empty() {
            "Elige al menos a una persona.".to_string()
        } else {
            let names: Vec<String> = n.selected.iter().map(|u| app.user_name(*u)).collect();
            format!("{} de {} · {}", n.selected.len(), BASIC_GROUP_MAX_MEMBERS - 1, format::ellipsize(&names.join(", "), 52))
        };
        col = col.push(t1(count, ts::CAPTION, muted));
    } else {
        col = col.push(t("Elige a alguien para abrir su chat. No se envía nada hasta que escribas.", ts::UI, muted));
    }
    col = col.push(field(app, FILTER_ID, "Buscar contacto, @usuario o teléfono", &n.query, |v| nm(NewChatMsg::Query(v)), false));

    let list = app.new_chat_candidates(&n.query);
    let mut rows = column![].spacing(space::S0_5);
    if let Some(r) = remote_row(app, n) {
        rows = rows.push(r);
    }
    let found = app.new_chat_found().map(|u| u.id);
    for u in list.iter().filter(|u| Some(u.id) != found) {
        rows = rows.push(person(app, u, n));
    }
    if list.is_empty() && n.lookup().is_none() {
        let empty = if app.users.values().any(|u| u.is_contact) { "Ningún contacto coincide. Prueba con @usuario o un teléfono." } else { "Aún no tienes contactos. Busca a alguien por @usuario o teléfono." };
        rows = rows.push(container(t(empty, ts::UI, muted)).padding([10, 8]));
    }
    col = col.push(scrollable(rows).height(Length::Fixed(if group { 220.0 } else { 260.0 })).style(style::thin_scroll(b)));

    if let Some(e) = &n.error {
        col = col.push(row![icon(Icon::Warning, layout::ICON_MD, c(b.p.danger)), t(e.as_str(), ts::UI, c(b.p.danger))].spacing(space::S2).align_y(Alignment::Center));
    }

    let mut actions = row![hfill(), button(t1("Cancelar", ts::UI_STRONG, c(b.p.text))).padding([8, 16]).style(style::ghost(b, radius::MD)).on_press(Msg::CloseOverlay)].spacing(space::S2);
    if group {
        let create = (!n.busy && !n.selected.is_empty()).then_some(nm(NewChatMsg::Create));
        actions = actions.push(
            button(t1(if n.busy { "Creando…" } else { "Crear grupo" }, ts::UI_STRONG, c(b.p.on_accent))).padding([8, 16]).style(style::primary(b, radius::MD)).on_press_maybe(create),
        );
    }
    col.push(actions).into()
}
