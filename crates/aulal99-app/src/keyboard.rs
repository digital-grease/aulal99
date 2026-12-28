// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A drawing of the L99 whose keys can be clicked, or painted by dragging.

use std::sync::LazyLock;

use iced::alignment::Vertical;
use iced::mouse::{self, Button, Cursor};
use iced::widget::canvas::{self, Action, Canvas, Event, Frame, Geometry, Path, Stroke, Text};
use iced::widget::text::Alignment;
use iced::{Color, Element, Point, Rectangle, Renderer, Size, Theme};
use l99_profile::Key;

/// The size of an ordinary key, with the gap beside it.
const UNIT: f32 = 42.0;
const GAP: f32 = 4.0;
const WIDTH: f32 = 19.6;
const HEIGHT: f32 = 6.25;

/// Keys from left to right, with their width if it is not 1, and gaps.
const ROWS: [&str; 6] = [
    "esc ~.5 f1 f2 f3 f4 ~.5 f5 f6 f7 f8 ~.5 f9 f10 f11 f12 ~.5 delete ~.25 print:1.1 scrolllock:1.1 pause:1.1",
    "grave 1 2 3 4 5 6 7 8 9 0 minus equal backspace:2 home",
    "tab:1.5 q w e r t y u i o p leftbracket rightbracket backslash:1.5 pageup",
    "capslock:1.75 a s d f g h j k l semicolon quote enter:2.25 pagedown",
    "leftshift:2.25 z x c v b n m comma period slash rightshift:1.75 up end",
    "leftctrl:1.25 super:1.25 leftalt:1.25 space:6.25 fn:1.5 rightctrl:1.5 left down right",
];

static PLACES: LazyLock<Vec<(Key, Rectangle)>> = LazyLock::new(|| {
    let mut places = Vec::new();
    let mut y = 0.0;
    for row in ROWS {
        let mut x = 0.0;
        for word in row.split(' ') {
            if let Some(gap) = word.strip_prefix('~') {
                x += gap.parse().unwrap_or(0.0);
                continue;
            }
            let (name, width) =
                word.split_once(':').map_or((word, 1.0), |(n, w)| (n, w.parse().unwrap_or(1.0)));
            places.extend(name.parse().ok().map(|key| (key, unit(x, y, width, 1.0))));
            x += width;
        }
        // The top row is a little apart.
        y += if y == 0.0 { 1.25 } else { 1.0 };
    }
    places
});

fn unit(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    let (size, half) = (Size::new(width * UNIT - GAP, height * UNIT - GAP), GAP / 2.0);
    Rectangle::new(Point::new(x * UNIT + half, y * UNIT + half), size)
}

/// What is printed on a key.
pub fn label(key: Key) -> String {
    let name = key.to_string();
    let short = match name.as_str() {
        "delete" => "Del",
        "print" => "Print",
        "scrolllock" => "Scroll",
        "grave" => "`",
        "minus" => "-",
        "equal" => "=",
        "backspace" => "Backspace",
        "leftbracket" => "[",
        "rightbracket" => "]",
        "backslash" => "\\",
        "pageup" => "PgUp",
        "pagedown" => "PgDn",
        "capslock" => "Caps",
        "semicolon" => ";",
        "quote" => "'",
        "leftshift" | "rightshift" => "Shift",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "up" => "↑",
        "down" => "↓",
        "left" => "←",
        "right" => "→",
        "leftctrl" | "rightctrl" => "Ctrl",
        "leftalt" => "Alt",
        _ => {
            let mut letters = name.chars();
            return letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default();
        }
    };
    short.into()
}

/// How one key looks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub color: Option<Color>,
    /// Shown below its name.
    pub note: Option<String>,
    pub chosen: bool,
    /// It cannot be changed.
    pub fixed: bool,
}

struct Keyboard<'a, Message> {
    look: Box<dyn Fn(Key) -> Look + 'a>,
    press: Box<dyn Fn(Key) -> Message + 'a>,
    paints: bool,
}

/// Draws the keyboard. With `paints`, dragging presses every key on the way.
pub fn keyboard<'a, Message: 'a>(
    look: impl Fn(Key) -> Look + 'a,
    press: impl Fn(Key) -> Message + 'a,
    paints: bool,
) -> Element<'a, Message> {
    let keyboard = Keyboard { look: Box::new(look), press: Box::new(press), paints };
    Canvas::new(keyboard).width(WIDTH * UNIT).height(HEIGHT * UNIT).into()
}

#[derive(Default)]
pub struct State {
    held: bool,
    last: Option<Key>,
}

fn at(point: Option<Point>) -> Option<Key> {
    PLACES.iter().find(|(_, place)| point.is_some_and(|point| place.contains(point))).map(|(key, _)| *key)
}

impl<Message> canvas::Program<Message> for Keyboard<'_, Message> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<Message>> {
        let Event::Mouse(event) = event else { return None };
        let key = at(cursor.position_in(bounds));
        match event {
            mouse::Event::ButtonPressed(Button::Left) => {
                state.held = key.is_some();
                state.last = key;
                key.map(|key| Action::publish((self.press)(key)).and_capture())
            }
            mouse::Event::ButtonReleased(Button::Left) => {
                state.held = false;
                None
            }
            mouse::Event::CursorMoved { .. } if key != state.last => {
                state.last = key;
                match key {
                    Some(key) if state.held && self.paints => {
                        Some(Action::publish((self.press)(key)).and_capture())
                    }
                    _ => Some(Action::request_redraw()),
                }
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _: &State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let palette = theme.extended_palette();
        let hovered = at(cursor.position_in(bounds));
        for (key, place) in PLACES.iter() {
            let look = (self.look)(*key);
            let shape = Path::rounded_rectangle(place.position(), place.size(), 6.0.into());
            let plain =
                if hovered == Some(*key) { palette.background.strong } else { palette.background.weak };
            let fill = look.color.unwrap_or(plain.color).scale_alpha(if look.fixed { 0.4 } else { 1.0 });
            frame.fill(&shape, fill);
            let border = if look.chosen {
                Stroke::default().with_color(theme.palette().primary).with_width(2.5)
            } else if hovered == Some(*key) && look.color.is_some() {
                Stroke::default().with_color(theme.palette().text).with_width(1.5)
            } else {
                Stroke::default().with_color(palette.background.strong.color).with_width(1.0)
            };
            frame.stroke(&shape, border);
            let ink = look.color.map_or(theme.palette().text, |color| {
                if color.relative_luminance() > 0.35 { Color::BLACK } else { Color::WHITE }
            });
            let middle = place.center();
            let up = if look.note.is_some() { 7.0 } else { 0.0 };
            let text = |content: String, y: f32, size: f32, color: Color| Text {
                content,
                position: Point::new(middle.x, y),
                color,
                size: size.into(),
                align_x: Alignment::Center,
                align_y: Vertical::Center,
                ..Text::default()
            };
            let name = label(*key);
            let size = if name.chars().count() > 4 && place.width < UNIT * 1.4 { 10.0 } else { 12.0 };
            frame.fill_text(text(name, middle.y - up, size, ink));
            if let Some(note) = look.note {
                let short: String =
                    note.chars().take(if place.width > UNIT * 1.4 { 12 } else { 7 }).collect();
                frame.fill_text(text(short, middle.y + 8.0, 9.0, theme.palette().primary));
            }
        }
        let screen = unit(16.25, 1.25, 3.3, 5.0);
        let shape = Path::rounded_rectangle(screen.position(), screen.size(), 10.0.into());
        frame.fill(&shape, Color::BLACK);
        frame.stroke(&shape, Stroke::default().with_color(palette.background.strong.color).with_width(1.0));
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(&self, _: &State, bounds: Rectangle, cursor: Cursor) -> mouse::Interaction {
        if at(cursor.position_in(bounds)).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_its_own_place() {
        let mut drawn: Vec<Key> = PLACES.iter().map(|(key, _)| *key).collect();
        let mut keys: Vec<Key> = Key::all().collect();
        drawn.sort();
        keys.sort();
        assert_eq!(drawn, keys);
        for (index, (key, place)) in PLACES.iter().enumerate() {
            assert!(
                place.x + place.width <= WIDTH * UNIT && place.y + place.height <= HEIGHT * UNIT,
                "{key}"
            );
            assert!(PLACES[..index].iter().all(|(_, other)| !place.intersects(other)), "{key}");
        }
    }

    #[test]
    fn the_rows_end_together() {
        for name in ["delete", "home", "pageup", "pagedown", "end", "right"] {
            let end = PLACES.iter().find(|(key, _)| key.to_string() == name).map(|(_, p)| p.x + p.width);
            assert_eq!(end, Some(16.0 * UNIT - GAP / 2.0), "{name}");
        }
    }
}
