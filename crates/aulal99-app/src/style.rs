// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Colours, spacing and the small building blocks that every section uses.

use iced::widget::{button, column, container, row, slider, text, text_input, toggler};
use iced::{Background, Border, Center, Color, Element, Fill, Shadow, Theme, color, theme};

/// The orange of the L99's keys.
const ACCENT: Color = color!(0x00F5_A524);

/// Follows the desktop's preference for dark or light.
pub fn theme(mode: theme::Mode) -> Theme {
    let palette = if mode == theme::Mode::Light {
        theme::Palette {
            background: color!(0x00F6_F7F9),
            text: color!(0x001F_2328),
            primary: color!(0x00C2_7803),
            success: color!(0x002B_8A3E),
            warning: color!(0x00B4_6A00),
            danger: color!(0x00C9_2A2A),
        }
    } else {
        theme::Palette {
            background: color!(0x0015_171C),
            text: color!(0x00E6_E8EC),
            primary: ACCENT,
            success: color!(0x0051_CF66),
            warning: color!(0x00FF_C078),
            danger: color!(0x00FF_6B6B),
        }
    };
    Theme::custom(if mode == theme::Mode::Light { "L99 light" } else { "L99 dark" }, palette)
}

/// Less important text.
pub fn muted(theme: &Theme) -> text::Style {
    text::Style { color: Some(theme.palette().text.scale_alpha(0.62)) }
}

pub fn accent(theme: &Theme) -> text::Style {
    text::Style { color: Some(theme.palette().primary) }
}

pub fn problem(theme: &Theme) -> text::Style {
    text::Style { color: Some(theme.palette().danger) }
}

/// A raised area.
pub fn card(theme: &Theme) -> container::Style {
    let palette = theme.extended_palette();
    container::Style {
        background: Some(palette.background.weakest.color.into()),
        border: Border { color: palette.background.weak.color, width: 1.0, radius: 10.0.into() },
        ..container::Style::default()
    }
}

/// The bar that appears while something is unfinished.
pub fn bar(theme: &Theme) -> container::Style {
    let palette = theme.extended_palette();
    container::Style {
        background: Some(palette.background.weak.color.into()),
        border: Border { color: palette.primary.base.color, width: 1.0, radius: 10.0.into() },
        ..container::Style::default()
    }
}

/// An ordinary button.
pub fn plain(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.extended_palette();
    let background = match status {
        button::Status::Hovered => palette.background.strong.color,
        button::Status::Pressed => palette.background.stronger.color,
        button::Status::Active | button::Status::Disabled => palette.background.weak.color,
    };
    let faded = if status == button::Status::Disabled { 0.4 } else { 1.0 };
    button::Style {
        background: Some(background.scale_alpha(faded).into()),
        text_color: theme.palette().text.scale_alpha(faded),
        border: Border { radius: 8.0.into(), ..Border::default() },
        ..button::Style::default()
    }
}

/// The one button that matters most.
pub fn strong(theme: &Theme, status: button::Status) -> button::Style {
    let base = theme.palette().primary;
    let (background, faded) = match status {
        button::Status::Hovered => (theme::palette::lighten(base, 0.06), 1.0),
        button::Status::Pressed => (theme::palette::darken(base, 0.06), 1.0),
        button::Status::Active => (base, 1.0),
        button::Status::Disabled => (base, 0.35),
    };
    button::Style {
        background: Some(background.scale_alpha(faded).into()),
        text_color: theme::palette::readable(base, Color::WHITE),
        border: Border { radius: 8.0.into(), ..Border::default() },
        shadow: Shadow::default(),
        ..button::Style::default()
    }
}

/// One of several choices.
pub fn choice(chosen: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = plain(theme, status);
        if chosen {
            let primary = theme.palette().primary;
            style.background = Some(primary.scale_alpha(0.22).into());
            style.border = Border { color: primary, width: 1.5, radius: 8.0.into() };
        }
        style
    }
}

/// An icon on the colour of its button.
pub fn tile(color: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let ring = if status == button::Status::Active { Color::TRANSPARENT } else { theme.palette().text };
        button::Style {
            background: Some(color.into()),
            border: Border { color: ring, width: 2.0, radius: 8.0.into() },
            ..button::Style::default()
        }
    }
}

/// A coloured dot to choose from.
pub fn swatch(color: Color, chosen: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let ring = if chosen { theme.palette().text } else { Color::TRANSPARENT };
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: Some(Background::Color(color)),
            border: Border {
                color: if hovered && !chosen { theme.palette().text.scale_alpha(0.5) } else { ring },
                width: 2.0,
                radius: 13.0.into(),
            },
            ..button::Style::default()
        }
    }
}

pub fn heading<'a, M: 'a>(title: &'a str, below: &'a str) -> Element<'a, M> {
    column![text(title).size(24), text(below).size(14).style(muted)].spacing(4).into()
}

/// A setting with its name above.
pub fn labelled<'a, M: 'a>(name: &'a str, content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    column![text(name).size(13).style(muted), content.into()].spacing(6).into()
}

/// A button with text.
pub fn press<'a, M: Clone + 'a>(name: &'a str, message: impl Into<Option<M>>) -> button::Button<'a, M> {
    button(text(name).size(14)).padding([7, 14]).style(plain).on_press_maybe(message.into())
}

/// A switch with its name.
pub fn switch<'a, M: Clone + 'a>(
    name: &'a str,
    on: bool,
    message: impl Fn(bool) -> M + 'a,
) -> Element<'a, M> {
    toggler(on).label(name).text_size(14).size(20).spacing(10).on_toggle(message).into()
}

/// A slider from 0 or 1 to a small number, with its value beside it.
pub fn steps<'a, M: Clone + 'a>(
    range: std::ops::RangeInclusive<u8>,
    value: u8,
    message: impl Fn(u8) -> M + 'a,
) -> Element<'a, M> {
    row![slider(range, value, message).width(Fill), text(value.to_string()).size(14).width(28)]
        .spacing(12)
        .align_y(Center)
        .into()
}

/// A line of text to edit.
pub fn field<'a, M: Clone + 'a>(
    hint: &str,
    value: &str,
    message: impl Fn(String) -> M + 'a,
) -> text_input::TextInput<'a, M> {
    text_input(hint, value).on_input(message).padding(9).size(14)
}

pub const fn paint(l99_profile::Color([r, g, b]): l99_profile::Color) -> Color {
    Color::from_rgb8(r, g, b)
}

/// Colours that look good on the screen and on the keys.
const PALETTE: [[u8; 3]; 14] = [
    [0xE5, 0x39, 0x35],
    [0xF4, 0x51, 0x1E],
    [0xF9, 0xA8, 0x25],
    [0x7C, 0xB3, 0x42],
    [0x00, 0x89, 0x7B],
    [0x00, 0x83, 0x8F],
    [0x1E, 0x88, 0xE5],
    [0x3D, 0x5A, 0xFE],
    [0x5E, 0x35, 0xB1],
    [0x8E, 0x24, 0xAA],
    [0xD8, 0x1B, 0x60],
    [0x6D, 0x4C, 0x41],
    [0x54, 0x6E, 0x7A],
    [0xFF, 0xFF, 0xFF],
];

/// Colours to click, and a field for any other one. `typed` is what the field shows.
pub fn colors<'a, M: Clone + 'a>(
    current: l99_profile::Color,
    typed: &str,
    message: impl Fn(String) -> M + Clone + 'a,
) -> Element<'a, M> {
    let dots = PALETTE.map(l99_profile::Color).map(|dot| {
        button("")
            .width(26)
            .height(26)
            .style(swatch(paint(dot), dot == current))
            .on_press(message(dot.to_string()))
            .into()
    });
    let valid = typed.parse::<l99_profile::Color>().is_ok();
    let field = field("ff8800", typed, message).width(110);
    let hint = (!valid).then(|| text("Six digits from 0 to f").size(12).style(problem));
    column![row(dots).spacing(6).wrap(), row![field, hint].spacing(10).align_y(Center)].spacing(10).into()
}
