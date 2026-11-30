//! Resultados de la búsqueda global en el lateral (ADR-0014): sección «Chats» (los que coinciden
//! por nombre) y sección «Mensajes» (del servidor), sin virtualizar: son pocas filas por página.

use iced::alignment::Vertical;
use iced::widget::{button, column, container, row, rich_text, scrollable, span};
use iced::{Alignment, Element, Length, Padding, Pixels};
use tc_core::GlobalHit;
use tc_theme::tokens::{layout, radius, space, text as ts};

use crate::app::global_search::{GLOBAL_SNIPPET, GlobalMsg, GlobalState, fit_snippet, snippet};
use crate::app::{App, LIST_SCROLL_ID, Msg};
use crate::style::{self, c};
use crate::widgets::{avatar_photo, hgap, t, t1};

/// Alto de una fila de mensaje (nombre del chat + fragmento).
pub const HIT_H: f32 = 64.0;
/// Chats por nombre que se muestran arriba como máximo.
const MAX_CHATS: usize = 5;

pub fn results(app: &App, list_w: f32) -> Element<'_, Msg> {
    let b = app.brasa;
    let mut col = column![].width(Length::Fill);

    let chats: Vec<_> = app.visible_dialogs().into_iter().take(MAX_CHATS).collect();
    if !chats.is_empty() {
        col = col.push(section("Chats", app));
        for d in chats {
            col = col.push(super::sidebar::chat_row(app, d, list_w));
        }
    }

    col = col.push(section("Mensajes", app));
    let g = &app.global;
    match &g.state {
        _ if g.debouncing() => col = col.push(note("Buscando…", app)),
        GlobalState::Idle => {}
        GlobalState::Loading => col = col.push(note("Buscando…", app)),
        GlobalState::Failed(e) => {
            col = col.push(
                container(
                    column![
                        t(e.as_str(), ts::UI, c(b.p.danger)),
                        button(t1("Reintentar", ts::UI_STRONG, c(b.p.on_accent)))
                            .style(style::primary(b, radius::MD))
                            .padding([8, 16])
                            .on_press(Msg::Global(GlobalMsg::Retry)),
                    ]
                    .spacing(space::S3),
                )
                .padding(space::S4),
            );
        }
        GlobalState::Ready if g.hits.is_empty() => col = col.push(note(format!("Sin mensajes con «{}».", g.term), app)),
        GlobalState::Ready => {}
    }
    for (i, h) in g.visible_hits().iter().enumerate() {
        col = col.push(hit_row(app, i, h, list_w));
    }
    if g.loading_more {
        col = col.push(note("Cargando más…", app));
    }
    // Si los resultados no llenan la lista no hay scroll que pida más: se ofrece a mano.
    if g.has_more() && !g.more_failed && !g.debouncing() {
        col = col.push(
            container(
                button(t1("Cargar más", ts::UI_STRONG, c(b.p.text)))
                    .style(style::ghost(b, radius::MD))
                    .padding([8, 16])
                    .on_press(Msg::Global(GlobalMsg::More)),
            )
            .padding(space::S3),
        );
    }
    if g.more_failed {
        col = col.push(
            container(
                button(t1("Reintentar la carga de más resultados", ts::UI_STRONG, c(b.p.on_accent)))
                    .style(style::primary(b, radius::MD))
                    .padding([8, 16])
                    .on_press(Msg::Global(GlobalMsg::More)),
            )
            .padding(space::S3),
        );
    }

    scrollable(col)
        .id(LIST_SCROLL_ID)
        .on_scroll(|v| Msg::Global(GlobalMsg::Scrolled(v)))
        .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(6).scroller_width(6).margin(2)))
        .style(style::thin_scroll(b))
        .height(Length::Fill)
        .into()
}

fn section<'a>(label: &'static str, app: &App) -> Element<'a, Msg> {
    container(t1(label, ts::CAPTION, c(app.brasa.p.text_muted))).padding(Padding::from([space::S2, space::S3])).into()
}

fn note<'a>(text: impl Into<String>, app: &App) -> Element<'a, Msg> {
    container(t(text.into(), ts::UI, c(app.brasa.p.text_muted))).padding(Padding::from([space::S2, space::S4])).into()
}

fn hit_row<'a>(app: &'a App, i: usize, h: &'a GlobalHit, list_w: f32) -> Element<'a, Msg> {
    let b = app.brasa;
    let m = &h.message;
    let title = app.dialog(m.peer).map(|d| d.title.clone()).or_else(|| app.known_title(m.peer)).unwrap_or_else(|| "…".into());
    let photo = app.dialog(m.peer).and_then(|d| d.photo);
    let av = avatar_photo(&title, App::peer_seed(m.peer), layout::AVATAR_LG, None, app.avatar_handle(m.peer, photo), b);
    let text_w = crate::view::sidebar::row_text_width(list_w);

    let when = crate::format::list_time(m.date, crate::app::now(), &app.tz);
    let line1 = row![
        container(t1(crate::measure::ellipsize_to(&crate::format::plain_letters(&title), ts::UI_STRONG, text_w - 8.0), ts::UI_STRONG, c(b.p.text))).width(Length::Fill),
        t1(when, ts::CAPTION, c(b.p.text_muted)),
    ]
    .spacing(space::S1)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let who = match m.sender {
        _ if m.outgoing => "Tú".to_string(),
        Some(s) if app.is_group_chat(m.peer) => app.users.get(&s).map(|u| u.first_name.clone()).unwrap_or_default(),
        _ => String::new(),
    };
    let ranges = crate::app::find::highlight_ranges(&app.global.term, &m.text);
    let (body, marks) = snippet(&m.text, &ranges, GLOBAL_SNIPPET);
    // Ancho para el texto: la fila menos relleno, avatar, hueco y la barra de desplazamiento.
    let prefix_w = if who.is_empty() { 0.0 } else { crate::measure::text_width(&format!("{who}: "), ts::META) };
    let avail = list_w - 2.0 * space::S3 - layout::AVATAR_LG - space::S3 - 14.0 - prefix_w;
    let (body, marks) = fit_snippet(&body, &marks, avail.max(40.0), ts::META);
    let mut spans: Vec<iced::widget::text::Span<'a, Msg>> = Vec::new();
    if !who.is_empty() {
        spans.push(span(format!("{who}: ")).color(c(b.p.text)));
    }
    let hl = style::ca(b.a.selection);
    let mut at = 0;
    for r in marks {
        if r.start > at {
            spans.push(span(body[at..r.start].to_string()).color(c(b.p.text_muted)));
        }
        spans.push(span(body[r.clone()].to_string()).color(c(b.p.text)).background(hl).border(iced::Border { radius: style::r(radius::XS), ..Default::default() }));
        at = r.end;
    }
    if at < body.len() {
        spans.push(span(body[at..].to_string()).color(c(b.p.text_muted)));
    }
    let line2 = rich_text(spans).size(Pixels(ts::META.size)).font(style::font_of(ts::META)).wrapping(iced::widget::text::Wrapping::None);

    let texts = column![
        container(line1).height(Length::Fixed(20.0)).align_y(Vertical::Center),
        container(line2).width(Length::Fill).height(Length::Fixed(20.0)).align_y(Vertical::Center).clip(true),
    ]
    .spacing(space::S0_5)
    .width(Length::Fill);
    let content = row![av, hgap(space::S3), texts].align_y(Alignment::Center).padding(Padding::from([space::S2, space::S3]));
    button(content)
        .padding(0)
        .width(Length::Fill)
        .height(Length::Fixed(HIT_H))
        .style(style::chat_row(b, false))
        .on_press(Msg::Global(GlobalMsg::Open(i)))
        .into()
}

/// ¿Es la vista de resultados la que se dibuja? (hay texto en la caja del lateral).
pub fn active(app: &App) -> bool {
    !app.search.trim().is_empty()
}
