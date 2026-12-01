//! Visor de vídeo (ADR-0016, §8.18): fondo oscuro, fotograma ajustado a la ventana y, abajo, play/pausa,
//! barra de posición y tiempo. Mientras descarga se ve la miniatura con el progreso; si no se puede
//! reproducir, el motivo con «Reintentar» o «Abrir con el sistema».
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Space, button, column, container, image, mouse_area, opaque, responsive, row, slider, stack, tooltip};
use iced::{ContentFit, Element, Length};
use tc_theme::tokens::{layout, radius, space, text as ts};

use crate::app::video::{Phase, VideoMsg};
use crate::app::{App, Msg};
use crate::icon::{Icon, icon};
use crate::media::ImageKey;
use crate::style;
use crate::widgets::{t, t1};

/// «m:ss» (o «h:mm:ss» desde la hora) de unos milisegundos.
pub fn format_clock(ms: u32) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn centered<'a>(content: Element<'a, Msg>) -> Element<'a, Msg> {
    container(container(content).padding(space::S4).style(style::rounded_fill(iced::Color { a: 0.65, ..iced::Color::BLACK }, style::r(radius::MD))))
        .width(Length::Fill)
        .height(Length::Fill)
        .center(Length::Fill)
        .into()
}

pub fn overlay(app: &App) -> Element<'_, Msg> {
    let b = app.brasa;
    let ink = iced::Color::WHITE;
    let Some(s) = app.video.session.as_ref() else { return opaque(Space::new().width(Length::Fill).height(Length::Fill)) };
    let k = app.anim.value(crate::app::AnimKey::Overlay, 1.0);

    // Imagen: el último fotograma; antes de empezar, la miniatura del mensaje.
    let thumb = app
        .conv
        .as_ref()
        .filter(|c| c.peer == s.peer)
        .and_then(|c| c.find(s.msg))
        .and_then(|m| m.media.as_ref())
        .and_then(|md| md.file.as_ref())
        .and_then(|f| app.images.get(&ImageKey::Thumb { peer: s.peer, msg: s.msg, file: f.id }));
    let (handle, iw, ih) = match (&s.frame, thumb) {
        (Some(h), _) => (Some(h.clone()), s.frame_size.0.max(1) as f32, s.frame_size.1.max(1) as f32),
        (None, Some(d)) => (Some(d.handle.clone()), d.width.max(1) as f32, d.height.max(1) as f32),
        _ => (None, 1.0, 1.0),
    };
    let picture: Element<'_, Msg> = match handle {
        Some(handle) => responsive(move |size| {
            let (aw, ah) = ((size.width - 2.0 * space::S8).max(1.0), (size.height - 2.0 * space::S8 - 72.0).max(1.0));
            let f = (aw / iw).min(ah / ih);
            let pic = image(handle.clone()).content_fit(ContentFit::Fill).width(Length::Fixed(iw * f)).height(Length::Fixed(ih * f)).opacity(k);
            container(opaque(pic)).width(Length::Fill).height(Length::Fill).center(Length::Fill).clip(true).into()
        })
        .into(),
        None => Space::new().into(),
    };

    let chip = |i: Icon, tip: &'static str, msg: Msg| -> Element<'_, Msg> {
        let btn = button(container(icon(i, layout::ICON_MD, ink)).center(Length::Fixed(40.0))).padding(0).style(style::ghost(b, radius::PILL)).on_press(msg);
        tooltip(
            container(btn).style(style::rounded_fill(iced::Color { a: 0.55, ..iced::Color::BLACK }, style::r(radius::PILL))),
            container(t1(tip, ts::CAPTION, ink)).padding([4, 8]).style(style::rounded_fill(iced::Color { a: 0.85, ..iced::Color::BLACK }, style::r(radius::SM))),
            tooltip::Position::Bottom,
        )
        .into()
    };

    let mut layers: Vec<Element<'_, Msg>> = vec![
        mouse_area(container(Space::new()).width(Length::Fill).height(Length::Fill).style(style::fill(iced::Color { a: 0.92 * k, ..iced::Color::BLACK })))
            .on_press(Msg::CloseOverlay)
            .into(),
        container(picture).width(Length::Fill).height(Length::Fill).into(),
        container(chip(Icon::Close, "Cerrar (Esc)", Msg::CloseOverlay)).width(Length::Fill).align_x(Horizontal::Right).padding(space::S3).into(),
    ];

    match &s.phase {
        Phase::Downloading => {
            let text = match app.downloads.get(&s.file) {
                Some((done, total)) if *total > 0 => format!("Descargando el vídeo… {} %", done * 100 / total),
                _ => "Descargando el vídeo…".to_string(),
            };
            layers.push(centered(t1(text, ts::UI, ink).into()));
        }
        Phase::Opening => layers.push(centered(t1("Abriendo el vídeo…", ts::UI, ink).into())),
        Phase::Failed { text, external } => {
            let mut col = column![t(text.clone(), ts::UI, ink)].spacing(space::S3).align_x(Horizontal::Center);
            let primary = |label: &'static str, m: Msg| -> Element<'_, Msg> {
                button(t1(label, ts::UI_STRONG, crate::style::c(b.p.on_accent))).style(style::primary(b, radius::MD)).padding([8, 16]).on_press(m).into()
            };
            col = col.push(if *external { primary("Abrir con el sistema", Msg::Video(VideoMsg::External)) } else { primary("Reintentar", Msg::Video(VideoMsg::Retry)) });
            layers.push(centered(col.into()));
        }
        Phase::Playing => {
            let st = s.status;
            let (ic, tip) = match st.state {
                tc_video::PlayState::Playing => (Icon::Pause, "Pausa (Espacio)"),
                _ => (Icon::Play, "Reproducir (Espacio)"),
            };
            let bar = slider(0.0..=1.0, app.video_fraction(), |f| Msg::Video(VideoMsg::Seek(f))).step(0.001_f32).width(Length::Fill);
            let clock = t1(format!("{} / {}", format_clock(st.position_ms), format_clock(st.duration_ms)), ts::CAPTION, ink);
            let controls = row![chip(ic, tip, Msg::Video(VideoMsg::TogglePause)), bar, clock].spacing(space::S3).align_y(Vertical::Center);
            layers.push(
                container(opaque(
                    container(controls).padding([space::S2, space::S4]).width(Length::Fill).style(style::rounded_fill(iced::Color { a: 0.6, ..iced::Color::BLACK }, style::r(radius::PILL))),
                ))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Vertical::Bottom)
                .padding(space::S6)
                .into(),
            );
        }
    }
    opaque(stack(layers).width(Length::Fill).height(Length::Fill))
}
