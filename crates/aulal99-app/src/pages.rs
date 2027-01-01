// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The editor for the touchscreen's own pages of buttons.

use std::collections::HashMap;

use anyhow::Result;
use aulal99::design::areas;
use aulal99::layout::{KEYS, Known, Layout, Page, PageButton};
use aulal99::pages::{self, Source};
use aulal99::service::config::Task as Do;
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Canvas, Event, Frame, Geometry, Path, Stroke};
use iced::widget::image::Handle;
use iced::widget::{button, column, container, image, row, scrollable, slider, stack, text, tooltip};
use iced::{Center, Color, Element, Fill, Point, Rectangle, Renderer, Size, Task, Theme, Vector};
use l99_link::ScreenState;
use l99_profile::Color as Paint;
use l99_proto::resource::FREE_PAGES;
use l99_proto::upload::{HEIGHT, WIDTH};

use crate::desktop::{NIRI, matches};
use crate::draw::Request;
use crate::jobs::{self, News};
use crate::{App, Message as Main, Work, service, style};

/// How large the pages are on the computer.
const SCALE: f32 = 0.85;
const APART: f32 = 24.0;
/// How many pages are next to each other. We make no more, but others can.
const ACROSS: usize = 2;
/// How far the mouse moves before a click becomes a drag.
const THRESHOLD: f32 = 6.0;
/// The start of a command that opens an installed program.
const LAUNCH: &str = "gtk-launch ";
const NEW: &str = "New button";
/// More would be slow, and nobody looks through them.
const SHOWN: usize = 60;

/// Which button: its page and its place there.
pub type Place = (usize, usize);

/// What the editor knows.
pub struct Editor {
    pub layout: Layout,
    /// As it is on disk. Nothing if there is no such file yet.
    pub saved: Option<Layout>,
    /// The drawn pages by number.
    pub pictures: HashMap<usize, Handle>,
    pub problem: Option<String>,
    selected: Option<Place>,
    chooser: Option<Chooser>,
    search: String,
    color: String,
    installing: bool,
}

/// A list that takes the place of a button's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chooser {
    Icon,
    Program,
    Shortcut,
}

/// The kinds of action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Nothing,
    Program,
    Command,
    Address,
    Shortcut,
}

impl Kind {
    const ALL: [(Self, &str); 5] = [
        (Self::Program, "Program"),
        (Self::Address, "Website"),
        (Self::Shortcut, "Desktop"),
        (Self::Command, "Command"),
        (Self::Nothing, "Nothing"),
    ];

    fn of(action: Option<&Do>) -> Self {
        match action {
            None => Self::Nothing,
            Some(Do::Run(command)) if command.starts_with(LAUNCH) && !command.contains('$') => Self::Program,
            Some(Do::Run(command)) if command.starts_with(NIRI) => Self::Shortcut,
            Some(Do::Run(_)) => Self::Command,
            Some(Do::Open(_)) => Self::Address,
            // What Home Assistant does can only be changed in the file.
            Some(Do::Kde { .. } | Do::Home(_)) => Self::Shortcut,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Select(Option<Place>),
    Move(Place, Place),
    Add(usize),
    Remove,
    AddPage,
    RemovePage(usize),
    Title(usize, String),
    Label(String),
    Color(String),
    Kind(Kind),
    Command(String),
    Choose(Option<Chooser>),
    Search(String),
    Icon(Option<String>),
    BrowseIcon,
    Program(String),
    Shortcut(Do),
    Edge(u16),
    Row(Known, bool),
    Save,
    Discard,
    Prepare(bool),
    Factory,
    Install,
}

impl Editor {
    pub fn new(saved: Option<Layout>) -> Result<Self> {
        let layout = saved.clone().map_or_else(Layout::example, Ok)?;
        Ok(Self {
            layout,
            saved,
            pictures: HashMap::new(),
            problem: None,
            selected: Some((0, 0)),
            chooser: None,
            search: String::new(),
            color: String::new(),
            installing: false,
        }
        .synced())
    }

    pub fn changed(&self) -> bool {
        self.saved.as_ref() != Some(&self.layout)
    }

    /// Whether there is work that is not saved. The untouched example does not count.
    pub fn has_edits(&self) -> bool {
        match &self.saved {
            Some(saved) => *saved != self.layout,
            None => Layout::example().ok().as_ref() != Some(&self.layout),
        }
    }

    /// The pages are finished, and only what their buttons do is up to us. In another order
    /// they would do what belongs to their neighbours.
    fn fixed(&self) -> bool {
        self.layout.scenes.is_some()
    }

    fn button(&self) -> Option<&PageButton> {
        let (page, index) = self.selected?;
        self.layout.pages.get(page)?.buttons.get(index)
    }

    fn button_mut(&mut self) -> Option<&mut PageButton> {
        let (page, index) = self.selected?;
        self.layout.pages.get_mut(page)?.buttons.get_mut(index)
    }

    fn select(&mut self, place: Option<Place>) {
        self.selected = place;
        self.chooser = None;
        self.color = self.button().map(|button| button.color.to_string()).unwrap_or_default();
    }

    fn synced(mut self) -> Self {
        self.select(self.selected);
        self
    }

    fn full(&self) -> bool {
        self.layout.buttons().count() >= KEYS.len()
    }

    /// Takes a button out and puts it in front of the one at `to`. The last button of a
    /// page stays, because a page cannot be empty.
    fn shift(&mut self, from: Place, to: Place) {
        let pages = &mut self.layout.pages;
        if from == to || to.0 >= pages.len() || (from.0 != to.0 && pages[from.0].buttons.len() < 2) {
            return;
        }
        let button = pages[from.0].buttons.remove(from.1);
        let index = to.1.min(pages[to.0].buttons.len());
        pages[to.0].buttons.insert(index, button);
        self.select(Some((to.0, index)));
    }
}

impl App {
    /// Draws all pages again.
    pub fn draw_pages(&mut self) {
        for index in 0..self.pages.layout.pages.len() {
            _ = self.draw.send(Request::Page(index, Box::new(self.pages.layout.clone())));
        }
    }

    /// Asks for pictures of these icons, unless they are there already.
    fn want_icons(&mut self, names: Vec<String>) {
        for name in names {
            if !self.icons.contains_key(&name) {
                self.icons.insert(name.clone(), None);
                _ = self.draw.send(Request::Icon(name));
            }
        }
    }

    fn shown_icons(&self) -> impl Iterator<Item = &String> {
        self.catalog.icons.iter().filter(|name| matches(name, &self.pages.search)).take(SHOWN)
    }

    fn shown_programs(&self) -> impl Iterator<Item = &crate::desktop::Program> {
        self.catalog.programs.iter().filter(|program| matches(&program.name, &self.pages.search))
    }

    #[allow(clippy::too_many_lines, reason = "one short arm for each message")]
    pub fn update_pages(&mut self, message: Message) -> Task<Main> {
        let editor = &mut self.pages;
        match message {
            Message::Select(place) => editor.select(place),
            Message::Move(from, to) => editor.shift(from, to),
            Message::Add(page) => {
                if !editor.full() {
                    let button = PageButton {
                        label: NEW.into(),
                        icon: None,
                        color: Paint([0x3D, 0x5A, 0xFE]),
                        action: None,
                        twice: false,
                    };
                    editor.layout.pages[page].buttons.push(button);
                    editor.select(Some((page, editor.layout.pages[page].buttons.len() - 1)));
                }
            }
            Message::Remove => {
                if let Some((page, index)) = editor.selected
                    && editor.layout.pages[page].buttons.len() > 1
                {
                    editor.layout.pages[page].buttons.remove(index);
                    editor.select(Some((page, index.min(editor.layout.pages[page].buttons.len() - 1))));
                }
            }
            Message::AddPage => {
                if editor.layout.pages.len() < FREE_PAGES.len() && !editor.full() {
                    editor.layout.pages.push(Page { title: "More".into(), buttons: Vec::new() });
                    return self.update_pages(Message::Add(self.pages.layout.pages.len() - 1));
                }
            }
            Message::RemovePage(page) => {
                if editor.layout.pages.len() > 1 {
                    editor.layout.pages.remove(page);
                    editor.pictures.clear();
                    editor.select(Some((0, 0)));
                }
            }
            Message::Title(page, title) => editor.layout.pages[page].title = title,
            Message::Label(label) => _ = editor.button_mut().map(|button| button.label = label),
            Message::Color(typed) => {
                if let Ok(color) = typed.parse::<Paint>() {
                    _ = editor.button_mut().map(|button| button.color = color);
                }
                editor.color = typed;
            }
            Message::Kind(kind) => {
                if Kind::of(editor.button().and_then(|button| button.action.as_ref())) != kind {
                    let action = match kind {
                        Kind::Nothing => None,
                        // An empty one cannot be saved, so start with something useful.
                        Kind::Command => Some(Do::Run("true".into())),
                        Kind::Address => Some(Do::Open("https://".into())),
                        Kind::Program => return self.update_pages(Message::Choose(Some(Chooser::Program))),
                        Kind::Shortcut => return self.update_pages(Message::Choose(Some(Chooser::Shortcut))),
                    };
                    _ = editor.button_mut().map(|button| button.action = action);
                }
            }
            Message::Command(command) => {
                if let Some(button) = editor.button_mut() {
                    button.action = match button.action.take() {
                        Some(Do::Open(_)) => Some(Do::Open(command)),
                        _ => Some(Do::Run(command)),
                    };
                }
            }
            Message::Choose(chooser) => {
                editor.chooser = chooser;
                editor.search.clear();
            }
            Message::Search(search) => editor.search = search,
            Message::Icon(icon) => {
                editor.chooser = None;
                _ = editor.button_mut().map(|button| button.icon = icon);
            }
            Message::BrowseIcon => {
                let dialog = rfd::AsyncFileDialog::new()
                    .set_title("Choose a picture for the button")
                    .add_filter("Pictures", &["png", "svg", "jpg", "jpeg", "webp", "gif"]);
                return Task::perform(dialog.pick_file(), |file| match file {
                    Some(file) => Main::Pages(Message::Icon(file.path().to_str().map(Into::into))),
                    None => Main::Ignore,
                });
            }
            Message::Program(id) => {
                editor.chooser = None;
                if let Some(program) = self.catalog.program(&id).cloned()
                    && let Some(button) = editor.button_mut()
                {
                    let old = match &button.action {
                        Some(Do::Run(command)) => {
                            command.strip_prefix(LAUNCH).and_then(|id| self.catalog.program(id))
                        }
                        _ => None,
                    };
                    // Keep a name that was typed.
                    if button.label == NEW || old.is_some_and(|old| old.name == button.label) {
                        button.label = program.name;
                    }
                    button.icon = program.icon.or_else(|| button.icon.take());
                    button.action = Some(Do::Run(format!("{LAUNCH}{id}")));
                }
            }
            Message::Shortcut(action) => {
                editor.chooser = None;
                _ = editor.button_mut().map(|button| button.action = Some(action));
            }
            Message::Edge(edge) => editor.layout.edge = edge.into(),
            Message::Row(known, on) => {
                editor.layout.left.retain(|other| *other != known);
                if on {
                    editor.layout.left.push(known);
                }
            }
            Message::Save => return self.save_pages(),
            Message::Discard => {
                if let Some(saved) = editor.saved.clone() {
                    editor.layout = saved;
                    editor.pictures.clear();
                    editor.select(Some((0, 0)));
                }
            }
            Message::Prepare(open) => editor.installing = open,
            Message::Factory => {
                let dialog = rfd::AsyncFileDialog::new()
                    .set_title("Choose AULA's screen reset program")
                    .add_filter("AULA's program or its pages", &["exe", "bin"]);
                return Task::perform(dialog.pick_file(), Main::FactoryChosen);
            }
            Message::Install => return self.install_pages(),
        }
        self.pages.problem = None;
        self.refresh_icons();
        self.draw_pages();
        Task::none()
    }

    /// Asks for the icons that are visible now.
    pub fn refresh_icons(&mut self) {
        let mut names: Vec<String> = match self.pages.chooser {
            Some(Chooser::Icon) => self.shown_icons().cloned().collect(),
            Some(Chooser::Program) => {
                self.shown_programs().filter_map(|program| program.icon.clone()).collect()
            }
            _ => Vec::new(),
        };
        names.extend(self.pages.button().and_then(|button| button.icon.clone()));
        self.want_icons(names);
    }

    fn save_pages(&mut self) -> Task<Main> {
        match Layout::path().and_then(|path| self.pages.layout.save(&path)) {
            Ok(()) => {
                self.pages.saved = Some(self.pages.layout.clone());
                self.tell(
                    "Saved. What the buttons do is active now. Their look changes with the next install.",
                );
            }
            Err(e) => self.complain(format!("Not saved: {e:#}")),
        }
        Task::none()
    }

    fn install_pages(&mut self) -> Task<Main> {
        // The button is only there in update mode, and tests never have a real screen.
        if self.work.is_some() || self.screen != ScreenState::Updating {
            return Task::none();
        }
        if self.pages.changed() {
            _ = self.save_pages();
            if self.pages.changed() {
                return Task::none();
            }
        }
        self.work = Some(Work { leaves: true, ..Work::new("Installing the pages", true) });
        self.pages.installing = false;
        jobs::run(|report| {
            pages::install(&Source::default(), false, None, report)?;
            Ok(format!("The pages are installed. {}", pages::LEAVE))
        })
        .map(Main::Work)
    }

    /// Reads AULA's pages out of the chosen file and keeps them.
    pub fn keep_factory(&mut self, file: std::path::PathBuf) -> Task<Main> {
        self.work = Some(Work::new("Reading AULA's file", false));
        jobs::run(move |_| {
            pages::factory(Some(&file))?;
            Ok("AULA's pages are ready. This was only needed once.".into())
        })
        .map(|news: News| Main::Work(news))
    }

    pub fn view_pages(&self) -> Element<'_, Main> {
        let editor = &self.pages;
        let (titles, row) =
            if editor.fixed() { (None, None) } else { (Some(self.view_titles()), Some(self.view_row())) };
        let left = column![self.view_canvas(), titles, row].spacing(16);
        let right: Element<'_, Message> = if editor.installing {
            self.view_install()
        } else {
            match editor.chooser {
                Some(chooser) => self.view_chooser(chooser),
                None => self.view_button(),
            }
        };
        let right = container(right).style(style::card).padding(18).width(Fill).height(Fill);
        let content = row![scrollable(left).spacing(8), right].spacing(20);
        let problem = self.service.state.and_then(service::State::problem);
        let hint = if editor.fixed() {
            "These pages were made elsewhere. Click a button to change what it does."
        } else {
            "Drag buttons to rearrange them. Click one to change it."
        };
        Element::from(
            column![
                row![
                    style::heading("Screen buttons", hint),
                    iced::widget::space::horizontal(),
                    style::press("Install on keyboard…", Message::Prepare(true)).style(style::strong)
                ]
                .align_y(Center),
                problem.map(|problem| text(problem).size(13).style(style::problem)),
                content.height(Fill)
            ]
            .spacing(18),
        )
        .map(Main::Pages)
    }

    fn view_canvas(&self) -> Element<'_, Message> {
        let editor = &self.pages;
        let size = page_size();
        let count = editor.layout.pages.len();
        let picture = |index| {
            let content: Element<'_, Message> = match editor.pictures.get(&index) {
                Some(picture) => image(picture.clone()).width(size.width).height(size.height).into(),
                None => text("Drawing…").style(style::muted).into(),
            };
            container(content)
                .center_x(size.width)
                .center_y(size.height)
                .style(|_| container::background(Color::BLACK))
                .into()
        };
        let rows = (0..count)
            .step_by(ACROSS)
            .map(|first| row((first..count.min(first + ACROSS)).map(picture)).spacing(APART).into());
        let overlay = Overlay { layout: &editor.layout, selected: editor.selected };
        let corner = |page| page_place(page).position() + Vector::new(size.width, size.height);
        let (width, height) = (corner(count.min(ACROSS) - 1).x, corner(count - 1).y);
        let pages = stack![column(rows).spacing(APART), Canvas::new(overlay).width(width).height(height)];
        let problem = editor.problem.as_ref().map(|problem| text(problem).size(13).style(style::problem));
        column![pages, problem].spacing(8).into()
    }

    fn view_titles(&self) -> Element<'_, Message> {
        let editor = &self.pages;
        let more = editor.layout.pages.len() > 1;
        let pages = editor.layout.pages.iter().enumerate().map(|(index, page)| {
            let title = style::field("Title", &page.title, move |title| Message::Title(index, title));
            let add = (!editor.full()).then_some(Message::Add(index));
            let remove = more.then(|| style::press("Remove page", Message::RemovePage(index)));
            column![title, row![style::press("Add button", add), remove].spacing(8)]
                .spacing(8)
                .width(page_size().width)
                .into()
        });
        let second = (!more && !editor.full()).then(|| style::press("Add a second page", Message::AddPage));
        let count = editor.layout.buttons().count();
        column![
            row(pages).spacing(APART),
            row![second, text(format!("{count} of {} buttons", KEYS.len())).size(13).style(style::muted)]
                .spacing(12)
                .align_y(Center)
        ]
        .spacing(10)
        .into()
    }

    fn view_row(&self) -> Element<'_, Message> {
        let layout = &self.pages.layout;
        let known = [(Known::RealTime, "Real-time"), (Known::Play, "Play"), (Known::Photos, "Photos")];
        let switches = known.map(|(page, name)| {
            style::switch(name, layout.left.contains(&page), move |on| Message::Row(page, on))
        });
        let edge = u16::try_from(layout.edge).unwrap_or(u16::MAX);
        column![
            style::labelled("Swiping right from Home leads to", row(switches).spacing(20)),
            style::labelled(
                "Width of the edge where a swipe starts",
                row![
                    slider(10..=60, edge, Message::Edge).width(260),
                    text(format!("{edge} pixels")).size(14)
                ]
                .spacing(12)
                .align_y(Center)
            )
        ]
        .spacing(16)
        .into()
    }

    fn view_button(&self) -> Element<'_, Message> {
        let editor = &self.pages;
        let (Some(chosen), Some((page, index))) = (editor.button(), editor.selected) else {
            return text("Click a button on the left to change it.").style(style::muted).into();
        };
        let icon: Element<'_, Message> = match chosen.icon.as_ref().and_then(|icon| self.icons.get(icon)) {
            Some(Some(picture)) => image(picture.clone()).width(32).height(32).into(),
            _ => text("None").size(13).style(style::muted).into(),
        };
        let icon = container(icon).center(48).style(move |_| container::Style {
            background: Some(style::paint(chosen.color).into()),
            border: iced::Border { radius: 10.0.into(), ..iced::Border::default() },
            ..container::Style::default()
        });
        let icons = row![
            icon,
            style::press("Choose icon", Message::Choose(Some(Chooser::Icon))),
            style::press("Picture…", Message::BrowseIcon),
            chosen.icon.is_some().then(|| style::press("None", Message::Icon(None)))
        ]
        .spacing(8)
        .align_y(Center);
        let kind = Kind::of(chosen.action.as_ref());
        // Only some desktops tell what they can do.
        let desktop = self.catalog.desktop;
        let known = move |this: &Kind| *this != Kind::Shortcut || desktop.is_some() || kind == *this;
        let kinds = Kind::ALL.into_iter().filter(move |(this, _)| known(this)).map(move |(this, name)| {
            let name = if this == Kind::Shortcut { desktop.unwrap_or(name) } else { name };
            button(text(name).size(14))
                .padding([7, 12])
                .style(style::choice(this == kind))
                .on_press(Message::Kind(this))
                .into()
        });
        let last = editor.layout.pages[page].buttons.len() - 1;
        let (earlier, later) = (
            (index > 0).then(|| Message::Move((page, index), (page, index - 1))),
            (index < last).then(|| Message::Move((page, index), (page, index + 1))),
        );
        let look = (!editor.fixed()).then(|| {
            column![
                style::labelled("Icon", icons),
                style::labelled("Colour", style::colors(chosen.color, &editor.color, Message::Color))
            ]
            .spacing(20)
        });
        let order = (!editor.fixed()).then(|| {
            row![
                style::press("Move back", earlier),
                style::press("Move on", later),
                iced::widget::space::horizontal(),
                style::press("Remove button", (last > 0).then_some(Message::Remove))
            ]
            .spacing(8)
        });
        scrollable(
            column![
                style::labelled("Name", style::field("Name", &chosen.label, Message::Label)),
                look,
                style::labelled(
                    "What it does",
                    column![row(kinds).spacing(6).wrap(), self.view_action(chosen, kind)].spacing(12)
                ),
                order
            ]
            .spacing(20),
        )
        .spacing(8)
        .into()
    }

    fn view_action<'a>(&'a self, chosen: &'a PageButton, kind: Kind) -> Element<'a, Message> {
        let change = |what: String, chooser| -> Element<'a, Message> {
            row![text(what).size(14).width(Fill), style::press("Change", Message::Choose(Some(chooser)))]
                .spacing(8)
                .align_y(Center)
                .into()
        };
        match (&chosen.action, kind) {
            (Some(Do::Run(command)), Kind::Program) => {
                let id = command.strip_prefix(LAUNCH).unwrap_or(command);
                let name = self.catalog.program(id).map_or(id, |program| &program.name);
                change(format!("Opens {name}"), Chooser::Program)
            }
            (Some(action), Kind::Shortcut) => {
                let known = self.catalog.shortcuts.iter().find(|shortcut| shortcut.action == *action);
                let name = known.map_or_else(|| action.to_string(), |shortcut| shortcut.name.clone());
                change(name, Chooser::Shortcut)
            }
            (Some(Do::Run(command)), _) => column![
                style::field("Command", command, Message::Command),
                text("Runs in a shell, as you.").size(12).style(style::muted)
            ]
            .spacing(6)
            .into(),
            (Some(Do::Open(address)), _) => column![
                style::field("https://", address, Message::Command),
                text("A website, or the path of a file or folder.").size(12).style(style::muted)
            ]
            .spacing(6)
            .into(),
            _ => text("A tap does nothing.").size(13).style(style::muted).into(),
        }
    }

    fn view_chooser(&self, chooser: Chooser) -> Element<'_, Message> {
        let editor = &self.pages;
        let small = |icon: Option<&String>| -> Element<'_, Message> {
            match icon.and_then(|icon| self.icons.get(icon)) {
                Some(Some(picture)) => image(picture.clone()).width(28).height(28).into(),
                _ => iced::widget::space().width(28).height(28).into(),
            }
        };
        let line = |content: Element<'static, Message>, message| {
            button(content).padding([6, 10]).width(Fill).style(button::text).on_press(message).into()
        };
        let list: Element<'_, Message> = match chooser {
            Chooser::Icon => {
                // As they will look on the button.
                let color = editor.button().map_or(Color::BLACK, |button| style::paint(button.color));
                let icons = self.shown_icons().map(|name| {
                    let icon = button(small(Some(name))).padding(8).style(style::tile(color));
                    tooltip(
                        icon.on_press(Message::Icon(Some(name.clone()))),
                        text(name).size(12),
                        tooltip::Position::Bottom,
                    )
                    .style(style::card)
                    .into()
                });
                container(row(icons).spacing(8).wrap()).width(Fill).into()
            }
            Chooser::Program => column(self.shown_programs().map(|program| {
                button(
                    row![small(program.icon.as_ref()), text(&program.name).size(14)]
                        .spacing(12)
                        .align_y(Center),
                )
                .padding([6, 10])
                .width(Fill)
                .style(button::text)
                .on_press(Message::Program(program.id.clone()))
                .into()
            }))
            .into(),
            Chooser::Shortcut => {
                let shown =
                    self.catalog.shortcuts.iter().filter(|s| matches(&s.name, &editor.search)).take(200);
                column(shown.map(|shortcut| {
                    let message = Message::Shortcut(shortcut.action.clone());
                    line(text(shortcut.name.clone()).size(14).into(), message)
                }))
                .into()
            }
        };
        let (title, hint) = match chooser {
            Chooser::Icon => ("Choose an icon", "Search, for example music or mail"),
            Chooser::Program => ("Choose a program", "Search programs"),
            Chooser::Shortcut => ("Choose a desktop action", "Search, for example window or volume"),
        };
        column![
            row![
                text(title).size(18),
                iced::widget::space::horizontal(),
                style::press("Back", Message::Choose(None))
            ]
            .align_y(Center),
            style::field(hint, &editor.search, Message::Search),
            scrollable(list).spacing(8).height(Fill)
        ]
        .spacing(14)
        .into()
    }

    fn view_install(&self) -> Element<'_, Message> {
        let title = row![
            text("Install on the keyboard").size(18),
            iced::widget::space::horizontal(),
            style::press("Back", Message::Prepare(false))
        ]
        .align_y(Center);
        if !pages::has_factory() {
            return column![
                title,
                text(
                    "Your pages are added to AULA's own ones. Those come from AULA's screen reset program, \
                     in the package \"L99 reset firmware 2026.5.25\" from AULA's download page. The program is \
                     only read, never run, and only needed this once."
                )
                .size(14),
                style::press("Choose the file…", Message::Factory).style(style::strong)
            ]
            .spacing(16)
            .into();
        }
        let ready = self.screen == ScreenState::Updating;
        let step = |number: &'static str, what: &'static str| {
            row![text(number).size(16).style(style::accent), text(what).size(14)].spacing(12)
        };
        let state = match self.screen {
            ScreenState::Absent => text("The screen is not connected. Is the cable in?").style(style::muted),
            ScreenState::Normal if !self.keyboard.wired => {
                text("The keyboard is not in wired mode yet. Until then, the keys in step 2 do nothing.")
                    .style(style::problem)
            }
            ScreenState::Normal => text("Waiting for the screen to show Bootloader.").style(style::muted),
            ScreenState::Updating => text("The screen is ready.").style(text::success),
        };
        let go = (ready && self.work.is_none()).then_some(Message::Install);
        column![
            title,
            step("1", "Plug the cable in, and choose wired on the screen under Settings > Connection."),
            step("2", "Hold Fn and press X, 0, 6. The screen then shows \"Bootloader\"."),
            step("3", "Click Install. Only what has changed is written, which usually takes about a minute."),
            step("4", "Hold Fn and press X, 0, 6 once more, and wait about 10 seconds for the new pages."),
            state.size(14),
            style::press("Install", go).style(style::strong),
            text(
                "This replaces the pages on the screen, at your own risk. The screen's own program is never \
                 touched, so an install that fails can be repeated."
            )
            .size(12)
            .style(style::muted)
        ]
        .spacing(16)
        .into()
    }
}

fn length(value: usize) -> f32 {
    u16::try_from(value).map_or(f32::from(u16::MAX), f32::from)
}

fn page_size() -> Size {
    Size::new(length(WIDTH) * SCALE, length(HEIGHT) * SCALE)
}

/// Where a page is on the canvas.
fn page_place(page: usize) -> Rectangle {
    let size = page_size();
    let (column, row) = (length(page % ACROSS), length(page / ACROSS));
    Rectangle::new(Point::new(column * (size.width + APART), row * (size.height + APART)), size)
}

/// Draws what is not part of the pages themselves, and follows the mouse.
struct Overlay<'a> {
    layout: &'a Layout,
    selected: Option<Place>,
}

#[derive(Default)]
struct Drag {
    from: Option<(Place, Point)>,
    moving: bool,
}

impl Overlay<'_> {
    fn places(&self, page: usize) -> Vec<Rectangle> {
        let offset = page_place(page).position() - Point::ORIGIN;
        let areas = areas(self.layout.pages[page].buttons.len(), self.layout.edge);
        let scaled = |area: &l99_proto::resource::Area| {
            let place = Point::new(length(area.x) * SCALE, length(area.y) * SCALE);
            Rectangle::new(place + offset, Size::new(length(area.width) * SCALE, length(area.height) * SCALE))
        };
        areas.iter().map(scaled).collect()
    }

    fn at(&self, point: Point) -> Option<Place> {
        (0..self.layout.pages.len())
            .find_map(|page| Some((page, self.places(page).iter().position(|place| place.contains(point))?)))
    }

    /// Where a button goes that is dropped here: in front of another one, or to the end.
    fn target(&self, point: Point) -> Option<Place> {
        let page = (0..self.layout.pages.len()).find(|page| page_place(*page).contains(point));
        self.at(point).or_else(|| page.map(|page| (page, self.layout.pages[page].buttons.len())))
    }
}

impl canvas::Program<Message> for Overlay<'_> {
    type State = Drag;

    fn update(
        &self,
        drag: &mut Drag,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<Message>> {
        let Event::Mouse(event) = event else { return None };
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let point = cursor.position_in(bounds)?;
                let place = self.at(point);
                let from = place.filter(|_| self.layout.scenes.is_none()).map(|place| (place, point));
                *drag = Drag { from, moving: false };
                Some(Action::publish(Message::Select(place)).and_capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                let Drag { from, moving } = std::mem::take(drag);
                let ((from, _), true) = (from?, moving) else { return None };
                let to = cursor.position_in(bounds).and_then(|point| self.target(point));
                Some(to.map_or_else(Action::request_redraw, |to| Action::publish(Message::Move(from, to))))
            }
            mouse::Event::CursorMoved { .. } => {
                let (_, start) = drag.from?;
                let point = cursor.position_from(bounds.position())?;
                drag.moving |= start.distance(point) > THRESHOLD;
                drag.moving.then(|| Action::request_redraw().and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        drag: &Drag,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let shape =
            |place: Rectangle| Path::rounded_rectangle(place.position(), place.size(), (14.0 * SCALE).into());
        let accent = Stroke::default().with_color(theme.palette().primary).with_width(3.0);
        let place = |(page, index): Place| {
            (page < self.layout.pages.len()).then(|| self.places(page).get(index).copied()).flatten()
        };
        let moving = drag.from.filter(|_| drag.moving).map(|(from, _)| from);
        if let (Some(place), None) = (self.selected.and_then(place), moving) {
            frame.stroke(&shape(place), accent);
        }
        if let (Some(from), Some(point)) = (moving, cursor.position_from(bounds.position())) {
            if let Some(gone) = place(from) {
                frame.fill(&shape(gone), Color::BLACK.scale_alpha(0.65));
            }
            match self.target(point) {
                Some(to) if to != from => match place(to) {
                    Some(target) => frame.stroke(&shape(target), accent),
                    None => frame.stroke(&shape(page_place(to.0).shrink(4.0)), accent),
                },
                _ => {}
            }
            let button = &self.layout.pages[from.0].buttons[from.1];
            let size = place(from).map_or(Size::new(80.0, 80.0), |place| place.size());
            let corner = point - Vector::new(size.width / 2.0, size.height / 2.0);
            let ghost = Rectangle::new(corner, size);
            frame.fill(&shape(ghost), style::paint(button.color).scale_alpha(0.85));
            frame.stroke(&shape(ghost), Stroke::default().with_color(Color::WHITE).with_width(1.5));
            frame.fill_text(canvas::Text {
                content: button.label.clone(),
                position: point,
                color: Color::WHITE,
                size: 13.0.into(),
                align_x: text::Alignment::Center,
                align_y: iced::alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(&self, drag: &Drag, bounds: Rectangle, cursor: Cursor) -> mouse::Interaction {
        if drag.moving {
            mouse::Interaction::Grabbing
        } else if cursor.position_in(bounds).is_some_and(|point| self.at(point).is_some()) {
            if self.layout.scenes.is_some() { mouse::Interaction::Pointer } else { mouse::Interaction::Grab }
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn labels(editor: &Editor) -> Vec<Vec<&str>> {
        editor
            .layout
            .pages
            .iter()
            .map(|page| page.buttons.iter().map(|b| b.label.as_str()).collect())
            .collect()
    }

    #[test]
    fn buttons_move_within_a_page_and_to_the_other_one() {
        let mut editor = Editor::new(None).unwrap();
        editor.shift((0, 0), (0, 2));
        assert_eq!(labels(&editor)[0][..3], ["Browser", "Files", "Terminal"]);
        assert_eq!(editor.selected, Some((0, 2)));
        editor.shift((0, 2), (1, 1));
        assert_eq!(labels(&editor)[1], ["Louder", "Terminal", "Quieter", "Sleep"]);
        // Dropped on the empty part of a page, it goes to the end.
        editor.shift((1, 0), (1, 4));
        assert_eq!(labels(&editor)[1], ["Terminal", "Quieter", "Sleep", "Louder"]);
        for _ in 0..9 {
            editor.shift((1, 0), (0, 0));
        }
        assert_eq!(labels(&editor)[1], ["Louder"], "a page cannot become empty");
        assert_eq!(editor.layout.buttons().count(), 9);
    }

    #[test]
    fn the_overlay_matches_the_drawn_pages() {
        let layout = Layout::example().unwrap();
        let overlay = Overlay { layout: &layout, selected: None };
        for (page, drawn) in layout.pages.iter().enumerate() {
            for (index, place) in overlay.places(page).iter().enumerate() {
                assert_eq!(overlay.at(place.center()), Some((page, index)));
                assert_eq!(overlay.target(place.center()), Some((page, index)));
            }
            let below = page_place(page).position() + Vector::new(136.0, 60.0);
            assert_eq!(overlay.at(below), None);
            assert_eq!(overlay.target(below), Some((page, drawn.buttons.len())));
        }
        assert_eq!(overlay.target(Point::new(page_size().width + APART / 2.0, 100.0)), None);
    }

    #[test]
    fn kinds_of_action_are_recognised() {
        let kind = |text: &str| Kind::of(Some(&text.parse().unwrap()));
        assert_eq!(kind("run:gtk-launch firefox"), Kind::Program);
        assert_eq!(kind("run:gtk-launch \"$(xdg-settings get default-web-browser)\""), Kind::Command);
        assert_eq!(kind("open:https://example.com"), Kind::Address);
        assert_eq!(kind("kde:kwin/Overview"), Kind::Shortcut);
        assert_eq!(kind("run:niri msg action toggle-overview"), Kind::Shortcut);
        assert_eq!(Kind::of(None), Kind::Nothing);
    }
}
