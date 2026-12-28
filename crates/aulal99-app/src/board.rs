// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Lighting, keys, macros and settings: everything that a profile holds.

use std::fmt;

use anyhow::Result;
use aulal99::edit;
use iced::widget::{button, column, container, pick_list, row, scrollable, text};
use iced::{Center, Color, Element, Fill, Task};
use l99_profile::{Action, Color as Paint, Effect, Key, Light, Macro, Part, Profile, Sleep};
use l99_proto::change::Change;

use crate::keyboard::{Look, keyboard, label};
use crate::{App, Message as Main, Work, jobs, style};

/// The profile being edited.
pub struct Board {
    pub name: String,
    names: Vec<String>,
    pub profile: Profile,
    /// What the keyboard last accepted.
    pub saved: Profile,
    color: String,
    brush: String,
    erasing: bool,
    fn_layer: bool,
    key: Option<Key>,
    kind: Kind,
    keys: String,
    draft: Draft,
    copy: String,
}

/// A macro that is being written.
#[derive(Default)]
struct Draft {
    /// Its name before the change. Nothing for a new one.
    old: Option<String>,
    name: String,
    text: String,
    typing: bool,
    problem: Option<String>,
}

/// What a key can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Normal,
    Press,
    Media,
    Macro,
    Off,
}

impl Kind {
    const ALL: [(Self, &str); 5] = [
        (Self::Normal, "Normal"),
        (Self::Press, "Other key"),
        (Self::Media, "Media"),
        (Self::Macro, "Macro"),
        (Self::Off, "Nothing"),
    ];
}

const MEDIA: [(&str, &str); 7] = [
    ("media:play", "Play or pause"),
    ("media:previous", "Previous"),
    ("media:next", "Next"),
    ("media:stop", "Stop"),
    ("media:mute", "Mute"),
    ("media:volume-down", "Quieter"),
    ("media:volume-up", "Louder"),
];

/// When the keyboard sleeps, for the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct After(Sleep);

impl After {
    const ALL: [Self; 4] =
        [Self(Sleep::OneMinute), Self(Sleep::FiveMinutes), Self(Sleep::ThirtyMinutes), Self(Sleep::Never)];
}

impl fmt::Display for After {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            Sleep::OneMinute => "After 1 minute",
            Sleep::FiveMinutes => "After 5 minutes",
            Sleep::ThirtyMinutes => "After 30 minutes",
            Sleep::Never => "Never",
        })
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Effect(Effect),
    Color(String),
    Rainbow(bool),
    Brightness(u8),
    Speed(u8),
    Direction(u8),
    Brush(String),
    Erase(bool),
    PaintKey(Key),
    PaintAll,
    ClearAll,
    Layer(bool),
    PickKey(Key),
    Kind(Kind),
    Keys(String),
    Does(Action),
    NewMacro,
    EditMacro(String),
    MacroName(String),
    MacroText(String),
    MacroTyping(bool),
    KeepMacro,
    RemoveMacro,
    Sleep(After),
    Response(u8),
    LockSuper(bool),
    LockAltF4(bool),
    LockAltTab(bool),
    FnToggles(bool),
    Clock,
    Send,
    Discard,
    Use(String),
    CopyName(String),
    Copy,
}

impl Board {
    pub fn load() -> Result<Self> {
        let store = edit::store()?;
        let name = store.active()?;
        let profile = store.load(&name)?;
        let mut names = store.names()?;
        if !names.contains(&name) {
            names.insert(0, name.clone());
        }
        Ok(Self { names, ..Self::with(&name, profile) })
    }

    pub fn with(name: &str, profile: Profile) -> Self {
        let color = profile.lighting.as_ref().map_or(Paint([0xFF; 3]), |light| light.color);
        Self {
            name: name.into(),
            names: vec![name.into()],
            saved: profile.clone(),
            profile,
            color: color.to_string(),
            brush: "1e88e5".into(),
            erasing: false,
            fn_layer: false,
            key: None,
            kind: Kind::Normal,
            keys: String::new(),
            draft: Draft::default(),
            copy: String::new(),
        }
    }

    /// The parts that the keyboard does not have yet.
    pub fn unsent(&self) -> Vec<Part> {
        let (new, old) = (&self.profile, &self.saved);
        let changed = |part: &Part| match part {
            Part::Lighting => new.lighting != old.lighting || new.colors != old.colors,
            Part::Keys => new.keys != old.keys || new.fn_keys != old.fn_keys || new.macros != old.macros,
            Part::Settings => new.settings != old.settings,
        };
        Part::ALL.into_iter().filter(changed).collect()
    }

    /// Whether there are changes that the keyboard does not have, or a macro that is not
    /// kept yet.
    pub fn has_edits(&self) -> bool {
        let draft = &self.draft;
        let old =
            draft.old.as_ref().and_then(|name| Some((name, self.profile.macros.get(name)?.to_string())));
        let kept = old.as_ref().map_or(("", ""), |(name, text)| (name.as_str(), text.as_str()));
        !self.unsent().is_empty() || (draft.name.as_str(), draft.text.as_str()) != kept
    }

    fn light(&mut self) -> &mut Light {
        self.profile.lighting.get_or_insert_with(|| Light::new(Effect::CUSTOM))
    }

    fn action(&self, key: Key) -> Option<&Action> {
        if self.fn_layer { &self.profile.fn_keys } else { &self.profile.keys }.get(&key)
    }

    fn fixed(&self, key: Key) -> bool {
        key == Key::FN || (self.fn_layer && Key::DEAD_WITH_FN.contains(&key))
    }

    fn set(&mut self, action: Option<Action>) {
        let Some(key) = self.key.filter(|key| !self.fixed(*key)) else { return };
        let layer = if self.fn_layer { &mut self.profile.fn_keys } else { &mut self.profile.keys };
        match action {
            Some(action) => _ = layer.insert(key, action),
            None => _ = layer.remove(&key),
        }
    }

    fn show(&mut self, key: Option<Key>) {
        self.key = key;
        let action = key.and_then(|key| self.action(key)).cloned();
        self.kind = match action {
            None => Kind::Normal,
            Some(Action::Off) => Kind::Off,
            Some(Action::Press { .. }) => Kind::Press,
            Some(Action::Media(_)) => Kind::Media,
            Some(Action::Macro(_)) => Kind::Macro,
        };
        self.keys = match (self.kind, action) {
            (Kind::Press, Some(action)) => action.to_string(),
            _ => String::new(),
        };
    }

    /// Checks the macro and puts it into the profile. Keys that play it follow if its
    /// name has changed.
    fn keep_macro(&mut self) -> Result<(), String> {
        let name = self.draft.name.trim().to_owned();
        if name.is_empty() {
            return Err("Give the macro a name.".into());
        }
        let renamed = self.draft.old.as_ref() != Some(&name);
        if renamed && self.profile.macros.contains_key(&name) {
            return Err(format!("There is already a macro called {name}."));
        }
        let text = &self.draft.text;
        let steps = if self.draft.typing { Macro::typing(text) } else { text.parse() };
        let steps = steps.map_err(|e| format!("This does not work: {e}."))?;
        if let Some(old) = self.draft.old.take().filter(|_| renamed) {
            self.profile.macros.remove(&old);
            let layers = [&mut self.profile.keys, &mut self.profile.fn_keys];
            for action in layers.into_iter().flat_map(|layer| layer.values_mut()) {
                if *action == Action::Macro(old.clone()) {
                    *action = Action::Macro(name.clone());
                }
            }
        }
        self.profile.macros.insert(name.clone(), steps);
        self.edit_macro(name);
        Ok(())
    }

    fn edit_macro(&mut self, name: String) {
        let text = self.profile.macros.get(&name).map(ToString::to_string).unwrap_or_default();
        self.draft = Draft { old: Some(name.clone()), name, text, ..Draft::default() };
    }
}

impl App {
    #[allow(clippy::too_many_lines, reason = "one short arm for each message")]
    pub fn update_board(&mut self, message: Message) -> Task<Main> {
        let board = &mut self.board;
        match message {
            Message::Effect(effect) => board.light().effect = effect,
            Message::Color(typed) => {
                if let Ok(color) = typed.parse() {
                    let light = board.light();
                    (light.color, light.rainbow) = (color, false);
                }
                board.color = typed;
            }
            Message::Rainbow(on) => board.light().rainbow = on,
            Message::Brightness(value) => board.light().brightness = value,
            Message::Speed(value) => board.light().speed = value,
            Message::Direction(value) => board.light().direction = value,
            Message::Brush(typed) => (board.brush, board.erasing) = (typed, false),
            Message::Erase(on) => board.erasing = on,
            Message::PaintKey(key) => match board.brush.parse() {
                _ if board.erasing => _ = board.profile.colors.remove(&key),
                Ok(color) => _ = board.profile.colors.insert(key, color),
                Err(_) => {}
            },
            Message::PaintAll => {
                if let Ok(color) = board.brush.parse() {
                    board.profile.colors = Key::all().map(|key| (key, color)).collect();
                }
            }
            Message::ClearAll => board.profile.colors.clear(),
            Message::Layer(on) => {
                board.fn_layer = on;
                board.show(board.key);
            }
            Message::PickKey(key) => board.show(Some(key)),
            Message::Kind(kind) => {
                board.kind = kind;
                match kind {
                    Kind::Normal => board.set(None),
                    Kind::Off => board.set(Some(Action::Off)),
                    Kind::Press | Kind::Media | Kind::Macro => {}
                }
            }
            Message::Keys(typed) => {
                if let Ok(action @ Action::Press { .. }) = typed.parse() {
                    board.set(Some(action));
                }
                board.keys = typed;
            }
            Message::Does(action) => board.set(Some(action)),
            Message::NewMacro => board.draft = Draft::default(),
            Message::EditMacro(name) => board.edit_macro(name),
            Message::MacroName(name) => board.draft.name = name,
            Message::MacroText(typed) => (board.draft.text, board.draft.problem) = (typed, None),
            Message::MacroTyping(on) => (board.draft.typing, board.draft.problem) = (on, None),
            Message::KeepMacro => {
                if let Err(problem) = board.keep_macro() {
                    board.draft.problem = Some(problem);
                }
            }
            Message::RemoveMacro => {
                if let Some(name) = std::mem::take(&mut board.draft).old {
                    board.profile.macros.remove(&name);
                    // Keys that played it work as usual again.
                    for layer in [&mut board.profile.keys, &mut board.profile.fn_keys] {
                        layer.retain(|_, action| *action != Action::Macro(name.clone()));
                    }
                }
            }
            Message::Sleep(After(sleep)) => board.profile.settings.sleep = sleep,
            Message::Response(value) => board.profile.settings.response = value,
            Message::LockSuper(on) => board.profile.settings.lock_super = on,
            Message::LockAltF4(on) => board.profile.settings.lock_alt_f4 = on,
            Message::LockAltTab(on) => board.profile.settings.lock_alt_tab = on,
            Message::FnToggles(on) => board.profile.settings.fn_toggles = on,
            Message::Clock => {
                return self.work_on("Setting the clock", |_| {
                    edit::send(&[Change::Clock(edit::clock_now()?, None)], |_| {})?;
                    Ok("The keyboard's clock is set.".into())
                });
            }
            Message::Send => {
                let (name, profile, parts) = (board.name.clone(), board.profile.clone(), board.unsent());
                let mut work = Work::new("Sending to the keyboard", false);
                work.sends = Some(Box::new(profile.clone()));
                return self.work_with(work, move |report| {
                    edit::apply(&name, &profile, &parts, |what| {
                        report(aulal99::Event::Note(format!("Sent {what}")));
                    })?;
                    Ok("The keyboard has your changes.".into())
                });
            }
            Message::Discard => {
                board.profile = board.saved.clone();
                board.show(None);
                board.draft = Draft::default();
                board.color =
                    board.profile.lighting.as_ref().map_or_else(|| "ffffff".into(), |l| l.color.to_string());
            }
            Message::Use(name) => {
                if name != board.name {
                    let mut work = Work::new("Switching the profile", false);
                    work.reloads = true;
                    return self.work_with(work, move |_| {
                        let store = edit::store()?;
                        edit::send_parts(&store.load(&name)?, &Part::ALL, |_| {})?;
                        store.set_active(&name)?;
                        Ok(format!("The keyboard uses the profile {name}."))
                    });
                }
            }
            Message::CopyName(name) => board.copy = name,
            Message::Copy => {
                let result = edit::store().and_then(|store| {
                    let name = board.copy.trim();
                    anyhow::ensure!(!store.path(name)?.exists(), "there is already a profile called {name}");
                    Ok(store.save(name, &board.saved)?)
                });
                match result {
                    Ok(()) => {
                        let name = std::mem::take(&mut board.copy).trim().to_owned();
                        let text =
                            format!("Copied {} to {name}. Choose it in the list to use it.", board.name);
                        board.names.push(name);
                        self.tell(text);
                    }
                    Err(e) => self.complain(format!("Not copied: {e:#}")),
                }
            }
        }
        Task::none()
    }

    /// Reminds of changes that the keyboard does not have yet.
    pub fn view_unsent(&self) -> Option<Element<'_, Main>> {
        let ready = self.work.is_none();
        (!self.board.unsent().is_empty()).then(|| {
            let bar = row![
                text("The keyboard does not have these changes yet.").size(14).width(Fill),
                style::press("Discard", ready.then_some(Message::Discard)),
                style::press("Send to keyboard", ready.then_some(Message::Send)).style(style::strong)
            ]
            .spacing(10)
            .align_y(Center);
            Element::from(container(bar).style(style::bar).padding(12)).map(Main::Board)
        })
    }

    pub fn view_light(&self) -> Element<'_, Main> {
        let board = &self.board;
        let light = board.profile.lighting.as_ref();
        let effects = Effect::names().filter_map(|name| {
            let effect: Effect = name.parse().ok()?;
            let chosen = light.is_some_and(|light| light.effect == effect);
            let shown = match name {
                "custom" => "Your own colours".into(),
                _ => capitalised(&name.replace('-', " ")),
            };
            let button = button(text(shown).size(14)).padding([7, 12]).style(style::choice(chosen));
            Some(button.on_press(Message::Effect(effect)).into())
        });
        let effects = style::labelled("Effect", row(effects).spacing(6).wrap());
        // There is nothing to adjust before an effect is chosen.
        let values = light.map(|shown| {
            row![
                style::labelled("Brightness", style::steps(0..=5, shown.brightness, Message::Brightness)),
                style::labelled("Speed", style::steps(0..=5, shown.speed, Message::Speed)),
                style::labelled("Direction", style::steps(0..=3, shown.direction, Message::Direction))
            ]
            .spacing(24)
        });
        let details: Element<'_, Message> = match light {
            None => text(
                "The keyboard keeps the effect that is chosen on its own screen, until you pick one here.",
            )
            .size(14)
            .style(style::muted)
            .into(),
            Some(light) if light.effect == Effect::CUSTOM => {
                let look = |key: Key| Look {
                    color: Some(
                        board
                            .profile
                            .colors
                            .get(&key)
                            .map_or(Color::from_rgb8(12, 12, 14), |c| style::paint(*c)),
                    ),
                    ..Look::default()
                };
                let brush = board.brush.parse().unwrap_or(Paint([0; 3]));
                column![
                    text("Click keys to colour them, or drag across them.").size(14).style(style::muted),
                    keyboard(look, Message::PaintKey, true),
                    style::labelled(
                        "Colour to paint with",
                        style::colors(brush, &board.brush, Message::Brush)
                    ),
                    row![
                        style::switch("Erase instead", board.erasing, Message::Erase),
                        style::press("Colour every key", Message::PaintAll),
                        style::press("All keys dark", Message::ClearAll)
                    ]
                    .spacing(14)
                    .align_y(Center)
                ]
                .spacing(16)
                .into()
            }
            Some(light) => column![
                style::switch("Many colours, chosen by the effect", light.rainbow, Message::Rainbow),
                style::labelled("Colour", style::colors(light.color, &board.color, Message::Color))
            ]
            .spacing(16)
            .into(),
        };
        let content = column![effects, values, details].spacing(24);
        page("Lighting", "What the key lights do when no music plays.", content)
    }

    pub fn view_keys(&self) -> Element<'_, Main> {
        let board = &self.board;
        let look = |key: Key| Look {
            note: board.action(key).map(ToString::to_string),
            chosen: board.key == Some(key),
            fixed: board.fixed(key),
            ..Look::default()
        };
        let layer = |name, on: bool| {
            button(text(name).size(14))
                .padding([7, 12])
                .style(style::choice(board.fn_layer == on))
                .on_press(Message::Layer(on))
        };
        let layers = row![layer("Keys", false), layer("While Fn is held", true)].spacing(6);
        let panel = container(self.view_key()).style(style::card).padding(18).width(Fill);
        let content = column![layers, keyboard(look, Message::PickKey, false), panel].spacing(18);
        page("Keys", "Click a key to change what it does.", content)
    }

    fn view_key(&self) -> Element<'_, Message> {
        let board = &self.board;
        let Some(key) = board.key else {
            return text("No key is chosen.").size(14).style(style::muted).into();
        };
        let name = if board.fn_layer { format!("Fn + {}", label(key)) } else { label(key) };
        if board.fixed(key) {
            let why = if key == Key::FN {
                "The Fn key stays as it is, because the keyboard's own recovery shortcuts need it."
            } else {
                "The keyboard ignores changes to this key while Fn is held."
            };
            return column![text(name).size(18), text(why).size(14).style(style::muted)].spacing(8).into();
        }
        let kinds = Kind::ALL.map(|(kind, name)| {
            let button =
                button(text(name).size(14)).padding([7, 12]).style(style::choice(kind == board.kind));
            button.on_press(Message::Kind(kind)).into()
        });
        let current = board.action(key);
        let pick = |name: String, action: Action| -> Element<'_, Message> {
            let button =
                button(text(name).size(14)).padding([7, 12]).style(style::choice(current == Some(&action)));
            button.on_press(Message::Does(action)).into()
        };
        let detail: Element<'_, Message> = match board.kind {
            Kind::Normal | Kind::Off => column![].into(),
            Kind::Press => {
                let valid = matches!(board.keys.parse(), Ok(Action::Press { .. }));
                let hint = if valid || board.keys.is_empty() {
                    text("A key such as x, home or f13, or a combination such as ctrl+shift+t.")
                        .style(style::muted)
                } else {
                    text("There is no such key or combination.").style(style::problem)
                };
                column![style::field("ctrl+shift+t", &board.keys, Message::Keys).width(300), hint.size(12)]
                    .spacing(6)
                    .into()
            }
            Kind::Media => {
                let media = MEDIA
                    .iter()
                    .filter_map(|(action, name)| Some(pick((*name).into(), action.parse().ok()?)));
                row(media).spacing(6).wrap().into()
            }
            Kind::Macro if board.profile.macros.is_empty() => {
                text("There are no macros yet. Write one in the Macros section first.")
                    .size(14)
                    .style(style::muted)
                    .into()
            }
            Kind::Macro => {
                let names = board.profile.macros.keys();
                row(names.map(|name| pick(name.clone(), Action::Macro(name.clone()))))
                    .spacing(6)
                    .wrap()
                    .into()
            }
        };
        column![text(name).size(18), row(kinds).spacing(6).wrap(), detail].spacing(14).into()
    }

    pub fn view_macros(&self) -> Element<'_, Main> {
        let board = &self.board;
        let draft = &board.draft;
        let names = board.profile.macros.keys().map(|name| {
            button(text(name).size(14))
                .padding([8, 12])
                .width(Fill)
                .style(style::choice(draft.old.as_ref() == Some(name)))
                .on_press(Message::EditMacro(name.clone()))
                .into()
        });
        let list = column![column(names).spacing(6), style::press("New macro", Message::NewMacro)]
            .spacing(12)
            .width(220);
        let (field, hint) = if draft.typing {
            (
                "Hello",
                "This text is typed as on a US keyboard. It is stored unencrypted, so do not use it for passwords.",
            )
        } else {
            ("ctrl+c 50ms ctrl+v", "x taps a key, ctrl+c a combination, +x presses, -x releases, 50ms waits.")
        };
        let problem = draft.problem.as_ref().map(|problem| text(problem).size(13).style(style::problem));
        let editor = column![
            style::labelled("Name", style::field("greeting", &draft.name, Message::MacroName).width(300)),
            style::switch("Type a text", draft.typing, Message::MacroTyping),
            style::labelled(
                if draft.typing { "Text" } else { "Keys" },
                style::field(field, &draft.text, Message::MacroText)
            ),
            text(hint).size(12).style(style::muted),
            problem,
            row![
                style::press("Keep", Message::KeepMacro).style(style::strong),
                draft.old.is_some().then(|| style::press("Remove", Message::RemoveMacro))
            ]
            .spacing(8)
        ]
        .spacing(14);
        let content = row![list, container(editor).style(style::card).padding(18).width(Fill)].spacing(20);
        page(
            "Macros",
            "Key sequences that the keyboard plays by itself. Give one to a key in the Keys section.",
            content,
        )
    }

    /// The part of the settings that a profile holds.
    pub fn view_board_settings(&self) -> Element<'_, Main> {
        let board = &self.board;
        let settings = &board.profile.settings;
        let free = board.unsent().is_empty() && self.work.is_none();
        let profiles: Element<'_, Message> = if free {
            pick_list(board.names.clone(), Some(board.name.clone()), Message::Use)
                .text_size(14)
                .padding(9)
                .width(220)
                .into()
        } else {
            text(&board.name).size(14).into()
        };
        let copy = (!board.copy.trim().is_empty()).then_some(Message::Copy);
        let content = column![
            text("Keyboard").size(18),
            row![
                style::labelled(
                    "Sleep on 2.4G and Bluetooth",
                    pick_list(After::ALL, Some(After(settings.sleep)), Message::Sleep)
                        .text_size(14)
                        .padding(9)
                        .width(220)
                ),
                container(style::labelled(
                    "Response time, 1 is fastest. Raise it if keys register twice",
                    style::steps(1..=5, settings.response, Message::Response)
                ))
                .width(400)
            ]
            .spacing(32),
            row![
                style::switch("Ignore the Super key", settings.lock_super, Message::LockSuper),
                style::switch("Ignore Alt+F4", settings.lock_alt_f4, Message::LockAltF4),
                style::switch("Ignore Alt+Tab", settings.lock_alt_tab, Message::LockAltTab)
            ]
            .spacing(28),
            style::switch(
                "Fn switches when pressed, instead of while held",
                settings.fn_toggles,
                Message::FnToggles
            ),
            row![
                style::labelled("Profile", profiles),
                style::labelled(
                    "Copy it to",
                    style::field("new-name", &board.copy, Message::CopyName).width(180)
                ),
                style::press("Copy", copy),
                style::press("Set the clock", self.work.is_none().then_some(Message::Clock))
            ]
            .spacing(16)
            .align_y(iced::Bottom)
        ]
        .spacing(20);
        Element::from(container(content).style(style::card).padding(20).width(Fill)).map(Main::Board)
    }
}

fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn page<'a>(title: &'a str, below: &'a str, content: impl Into<Element<'a, Message>>) -> Element<'a, Main> {
    let content = scrollable(container(content).width(Fill)).spacing(8).height(Fill);
    Element::from(column![style::heading(title, below), content].spacing(18)).map(Main::Board)
}

/// Runs something that does not report how far it is.
pub fn quick<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    jobs::once(work)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn board() -> Board {
        Board::with("default", Profile::default())
    }

    #[test]
    fn only_the_changed_parts_are_sent() {
        let mut board = board();
        assert_eq!(board.unsent(), []);
        board.profile.settings.response = 4;
        board.light().effect = "ripples".parse().unwrap();
        assert_eq!(board.unsent(), [Part::Lighting, Part::Settings]);
        board.show("capslock".parse().ok());
        board.set("esc".parse().ok());
        assert_eq!(board.unsent().len(), 3);
        board.set(None);
        assert_eq!(board.unsent().len(), 2);
    }

    #[test]
    fn keys_that_cannot_change_stay_as_they_are() {
        let mut board = board();
        board.show(Some(Key::FN));
        board.set(Some(Action::Off));
        board.fn_layer = true;
        board.show(Some(Key::DEAD_WITH_FN[0]));
        board.set(Some(Action::Off));
        assert_eq!(board.unsent(), []);
        board.show("x".parse().ok());
        board.set(Some(Action::Off));
        assert_eq!((board.profile.keys.len(), board.profile.fn_keys.len()), (0, 1));
    }

    #[test]
    fn a_renamed_macro_keeps_its_keys() {
        let mut board = board();
        board.draft = Draft { name: " hi ".into(), text: "Hi!".into(), typing: true, ..Draft::default() };
        board.keep_macro().unwrap();
        assert_eq!(board.draft.text, "shift+h i shift+1");
        board.show("f1".parse().ok());
        board.set("macro:hi".parse().ok());
        board.draft.name = "hello".into();
        board.keep_macro().unwrap();
        assert_eq!(board.profile.macros.keys().collect::<Vec<_>>(), ["hello"]);
        assert_eq!(board.action("f1".parse().unwrap()), Some(&Action::Macro("hello".into())));
        assert!(board.profile.changes(Part::Keys).is_ok());

        board.draft = Draft { name: "hello".into(), text: "x".into(), ..Draft::default() };
        assert!(board.keep_macro().unwrap_err().contains("already"));
        board.draft = Draft { name: "bad".into(), text: "+x".into(), ..Draft::default() };
        assert!(board.keep_macro().unwrap_err().contains("without releasing"));
    }
}
