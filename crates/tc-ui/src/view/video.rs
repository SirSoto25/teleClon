//! Visor de vídeo (ADR-0016). La vista completa llega en la tarea siguiente.
use iced::Element;
use iced::widget::container;

use crate::app::{App, Msg};
use crate::widgets::t;

pub fn overlay(app: &App) -> Element<'_, Msg> {
    let _ = app;
    container(t("Vídeo", tc_theme::tokens::text::UI, iced::Color::WHITE)).into()
}
