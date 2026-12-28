// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! App for the AULA L99 keyboard and its touchscreen.

mod board;
mod desktop;
mod draw;
mod jobs;
mod keyboard;
mod pages;
mod pictures;
mod service;
mod style;

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Duration;

use anyhow::Result;
use aulal99::Event;
use aulal99::layout::Layout;
use iced::widget::image::Handle;
use iced::widget::{button, column, container, progress_bar, row, space, text};
use iced::{Center, Element, Fill, Size, Subscription, Task, Theme, theme, window};
use l99_link::{Cable, Dongle, LinkError, ScreenState, screen_state};
use l99_profile::Profile;

use desktop::Catalog;
use jobs::News;

/// How often to look whether the screen is there. This only reads a few files.
const LOOK: Duration = Duration::from_secs(1);

/// The parts of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Pages,
    Pictures,
    Light,
    Keys,
    Macros,
    Settings,
}

impl Section {
    const ALL: [(Self, &str); 6] = [
        (Self::Pages, "Screen buttons"),
        (Self::Pictures, "Pictures"),
        (Self::Light, "Lighting"),
        (Self::Keys, "Keys"),
        (Self::Macros, "Macros"),
        (Self::Settings, "Settings"),
    ];
}

struct App {
    section: Section,
    mode: theme::Mode,
    draw: Sender<draw::Request>,
    /// Drawn icons by name. Nothing while they are being drawn, or if that fails.
    icons: HashMap<String, Option<Handle>>,
    catalog: Catalog,
    pages: pages::Editor,
    pictures: pictures::Pictures,
    board: board::Board,
    service: service::Service,
    screen: ScreenState,
    /// How the keyboard is connected, and its battery.
    connection: String,
    work: Option<Work>,
    /// The last result, and whether it is a problem.
    notice: Option<(String, bool)>,
}

/// Something that is running. There is only one at a time.
struct Work {
    title: &'static str,
    note: String,
    progress: Option<(&'static str, usize, usize)>,
    /// Closing the window now would do harm.
    locked: bool,
    /// The keyboard has this profile if it works.
    sends: Option<Box<Profile>>,
    /// Everything has to be loaded again afterwards.
    reloads: bool,
}

impl Work {
    const fn new(title: &'static str, locked: bool) -> Self {
        Self { title, note: String::new(), progress: None, locked, sends: None, reloads: false }
    }
}

#[derive(Debug, Clone)]
enum Message {
    Ignore,
    Go(Section),
    Mode(theme::Mode),
    Look,
    Check,
    Checked(String, bool),
    Loaded(Catalog),
    Drawn(draw::Reply),
    Pages(pages::Message),
    Pictures(pictures::Message),
    Board(board::Message),
    Service(service::Message),
    FactoryChosen(Option<rfd::FileHandle>),
    Work(News),
    Dismiss,
    Close(window::Id),
}

impl App {
    /// Loads everything from disk.
    fn new() -> Result<(Self, Task<Message>)> {
        let pages = pages::Editor::new(Layout::load(&Layout::path()?)?)?;
        let (draw, drawn) = draw::start();
        let mut app = Self::with(pages, board::Board::load()?, service::Service::load()?, draw);
        app.screen = screen_state();
        app.draw_pages();
        app.refresh_icons();
        let tasks = Task::batch([
            Task::stream(drawn).map(Message::Drawn),
            board::quick(Catalog::load).map(Message::Loaded),
            iced::system::theme().map(Message::Mode),
            check(),
        ]);
        Ok((app, tasks))
    }

    fn with(
        pages: pages::Editor,
        board: board::Board,
        service: service::Service,
        draw: Sender<draw::Request>,
    ) -> Self {
        Self {
            section: Section::Pages,
            mode: theme::Mode::None,
            draw,
            icons: HashMap::new(),
            catalog: Catalog::default(),
            pages,
            pictures: pictures::Pictures::default(),
            board,
            service,
            screen: ScreenState::Absent,
            connection: "Looking for the keyboard…".into(),
            work: None,
            notice: None,
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Ignore | Message::FactoryChosen(None) => {}
            Message::Go(section) => (self.section, self.notice) = (section, None),
            Message::Mode(mode) => self.mode = mode,
            Message::Look => {
                let screen = screen_state();
                if screen != self.screen {
                    self.screen = screen;
                    // The keyboard may have changed its connection.
                    if self.work.is_none() && screen != ScreenState::Updating {
                        return check();
                    }
                }
            }
            Message::Check => return check(),
            Message::Checked(connection, active) => {
                (self.connection, self.service.active) = (connection, Some(active));
            }
            Message::Loaded(catalog) => {
                self.catalog = catalog;
                self.refresh_icons();
            }
            Message::Drawn(draw::Reply::Page(index, result)) => match result {
                Ok(picture) => self.pages.pictures[index] = Some(picture),
                Err(problem) => self.pages.problem = Some(problem),
            },
            Message::Drawn(draw::Reply::Icon(name, picture)) => _ = self.icons.insert(name, picture),
            Message::Pages(message) => return self.update_pages(message),
            Message::Pictures(message) => return self.update_pictures(message),
            Message::Board(message) => return self.update_board(message),
            Message::Service(message) => return self.update_service(message),
            Message::FactoryChosen(Some(file)) => return self.keep_factory(file.path().to_owned()),
            Message::Work(news) => return self.hear(news),
            Message::Dismiss => self.notice = None,
            Message::Close(window) => {
                if self.work.as_ref().is_some_and(|work| work.locked) {
                    self.complain("An install cannot be stopped halfway. Please wait until it is done.");
                } else {
                    return window::close(window);
                }
            }
        }
        Task::none()
    }

    fn hear(&mut self, news: News) -> Task<Message> {
        match (news, &mut self.work) {
            (News::Event(Event::Note(note)), Some(work)) => (work.note, work.progress) = (note, None),
            (News::Event(Event::Progress { what, done, total }), Some(work)) => {
                work.progress = Some((what, done, total));
            }
            (News::Done(result), work) => {
                let work = work.take();
                let done = result.is_ok();
                self.notice = Some(match result {
                    Ok(text) => (text, false),
                    Err(problem) => (problem, true),
                });
                if let Some(Work { sends, reloads, .. }) = work.filter(|_| done) {
                    if let Some(profile) = sends {
                        self.board.saved = *profile;
                    }
                    if reloads {
                        match board::Board::load() {
                            Ok(board) => self.board = board,
                            Err(e) => self.complain(format!("{e:#}")),
                        }
                    }
                }
            }
            (News::Event(_), None) => {}
        }
        Task::none()
    }

    fn work_on(
        &mut self,
        title: &'static str,
        work: impl FnOnce(&mut dyn FnMut(Event)) -> Result<String> + Send + 'static,
    ) -> Task<Message> {
        self.work_with(Work::new(title, false), work)
    }

    fn work_with(
        &mut self,
        about: Work,
        work: impl FnOnce(&mut dyn FnMut(Event)) -> Result<String> + Send + 'static,
    ) -> Task<Message> {
        if self.work.is_some() {
            return Task::none();
        }
        (self.work, self.notice) = (Some(about), None);
        jobs::run(work).map(Message::Work)
    }

    fn tell(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), false));
    }

    fn complain(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), true));
    }

    fn view(&self) -> Element<'_, Message> {
        let section = match self.section {
            Section::Pages => self.view_pages(),
            Section::Pictures => self.view_pictures(),
            Section::Light => self.view_light(),
            Section::Keys => self.view_keys(),
            Section::Macros => self.view_macros(),
            Section::Settings => self.view_settings(),
        };
        let unsent =
            matches!(self.section, Section::Light | Section::Keys | Section::Macros | Section::Settings)
                .then(|| self.view_unsent())
                .flatten();
        let unsaved = (self.section == Section::Pages && self.pages.changed()).then(|| self.view_unsaved());
        let content = column![self.view_news(), container(section).height(Fill), unsent, unsaved].spacing(14);
        row![self.view_side(), container(content).padding(24).width(Fill)].into()
    }

    fn view_side(&self) -> Element<'_, Message> {
        let sections = Section::ALL.map(|(section, name)| {
            button(text(name).size(15))
                .padding([10, 14])
                .width(Fill)
                .style(style::choice(section == self.section))
                .on_press(Message::Go(section))
                .into()
        });
        let screen = match self.screen {
            ScreenState::Absent => "Cable not connected",
            ScreenState::Normal => "Cable connected",
            ScreenState::Updating => "Screen in update mode",
        };
        let state = column![
            text(&self.connection).size(13),
            text(screen).size(13).style(style::muted),
            style::press("Check again", Message::Check)
        ]
        .spacing(8);
        let side = column![
            text("AULA L99").size(20).style(style::accent),
            column(sections).spacing(4),
            space::vertical(),
            state
        ]
        .spacing(18);
        container(side)
            .padding(18)
            .width(210)
            .height(Fill)
            .style(|theme: &Theme| container::background(theme.extended_palette().background.weakest.color))
            .into()
    }

    /// What is running, or how the last thing went.
    fn view_news(&self) -> Option<Element<'_, Message>> {
        let content: Element<'_, Message> = if let Some(work) = &self.work {
            let (what, done, total) = work.progress.unwrap_or(("", 0, 1));
            let percent = u8::try_from(done * 100 / total.max(1)).unwrap_or(100);
            let label = if work.progress.is_some() { format!("{what}: {percent}%") } else { String::new() };
            column![
                row![
                    text(work.title).size(15),
                    text(&work.note).size(13).style(style::muted),
                    space::horizontal(),
                    text(label).size(13)
                ]
                .spacing(14)
                .align_y(Center),
                progress_bar(0.0..=100.0, f32::from(percent)).girth(6)
            ]
            .spacing(8)
            .into()
        } else {
            let (notice, problem) = self.notice.as_ref()?;
            let shown = text(notice).size(14).width(Fill);
            row![
                if *problem { shown.style(style::problem) } else { shown },
                style::press("OK", Message::Dismiss)
            ]
            .spacing(12)
            .align_y(Center)
            .into()
        };
        Some(container(content).style(style::card).padding(12).width(Fill).into())
    }

    fn view_unsaved(&self) -> Element<'_, Message> {
        let old = self.pages.saved.is_some();
        let bar = row![
            text(if old {
                "Your changes are not saved yet."
            } else {
                "This is an example. Save it to start with it."
            })
            .size(14)
            .width(Fill),
            old.then(|| style::press("Discard", pages::Message::Discard)),
            style::press("Save", pages::Message::Save).style(style::strong)
        ]
        .spacing(10)
        .align_y(Center);
        Element::from(container(bar).style(style::bar).padding(12)).map(Message::Pages)
    }

    fn subscription(&self) -> Subscription<Message> {
        let next = self.pictures.time().filter(|_| self.section == Section::Pictures);
        Subscription::batch([
            iced::time::every(LOOK).map(|_| Message::Look),
            next.map_or_else(Subscription::none, |time| {
                iced::time::every(time).map(|_| Message::Pictures(pictures::Message::Next))
            }),
            iced::system::theme_changes().map(Message::Mode),
            window::close_requests().map(Message::Close),
        ])
    }

    fn theme(&self) -> Theme {
        style::theme(self.mode)
    }
}

/// Asks the keyboard how it is connected. This wakes it, so it only happens when
/// there is a reason.
fn check() -> Task<Message> {
    board::quick(|| {
        let connection = match Cable::open() {
            Ok(_) => "Wired mode".into(),
            Err(_) => match Dongle::open().and_then(|dongle| dongle.battery()) {
                Ok(battery) => format!("2.4G, battery {battery}%"),
                Err(LinkError::Asleep) => "Not answering on 2.4G. Press a key to wake it".into(),
                Err(LinkError::NotFound(_)) => "No keyboard found".into(),
                Err(e) => e.to_string(),
            },
        };
        (connection, service::is_active())
    })
    .map(|(connection, active)| Message::Checked(connection, active))
}

fn main() -> Result<()> {
    // Problems with files are easier to read here than in a window.
    let first = App::new()?;
    let first = std::cell::RefCell::new(Some(first));
    let boot = move || first.borrow_mut().take().map_or_else(|| App::new().map_err(|e| e.to_string()), Ok);
    let boot = move || boot().unwrap_or_else(|_| std::process::exit(1));
    let window = window::Settings {
        size: Size::new(1240.0, 820.0),
        min_size: Some(Size::new(1100.0, 700.0)),
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: "aulal99".into(),
            ..window::settings::PlatformSpecific::default()
        },
        ..window::Settings::default()
    };
    iced::application(boot, App::update, App::view)
        .title("AULA L99")
        .subscription(App::subscription)
        .theme(App::theme)
        .window(window)
        .run()?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use aulal99::design::Painter;
    use aulal99::service::config::Config;
    use iced::mouse;
    use iced_test::simulator::Simulator;
    use iced_test::{Error, simulator};

    use super::*;

    /// The app with the example pages, without anything from this computer.
    pub fn app() -> (App, Receiver<draw::Request>) {
        let (draw, asked) = channel();
        let pages = pages::Editor::new(Some(Layout::example().unwrap())).unwrap();
        let board = board::Board::with("default", Profile::default());
        (App::with(pages, board, service::Service::with(Config::default()), draw), asked)
    }

    fn window(app: &App) -> Simulator<'_, Message> {
        Simulator::with_size(iced::Settings::default(), Size::new(1240.0, 820.0), app.view())
    }

    /// Clicks something with this text and handles what follows.
    fn click(app: &mut App, what: &str) -> Result<(), Error> {
        let mut window = window(app);
        window.click(what)?;
        let messages: Vec<_> = window.into_messages().collect();
        for message in messages {
            _ = app.update(message);
        }
        Ok(())
    }

    #[test]
    fn every_section_can_be_opened() {
        let (mut app, _asked) = app();
        for (section, name) in Section::ALL {
            click(&mut app, name).unwrap();
            assert!(app.section == section, "{name}");
        }
    }

    #[test]
    fn a_button_can_be_added_and_named() {
        let (mut app, asked) = app();
        click(&mut app, "Add button").unwrap();
        let buttons = &app.pages.layout.pages[0].buttons;
        assert_eq!((buttons.len(), buttons[6].label.as_str()), (7, "New button"));
        assert!(app.pages.changed());
        assert!(asked.try_iter().any(|request| matches!(request, draw::Request::Page(0, _))));
        assert!(window(&app).find("Your changes are not saved yet.").is_ok());
        click(&mut app, "Discard").unwrap();
        assert!(!app.pages.changed());
    }

    #[test]
    fn an_install_needs_the_screen_in_update_mode() {
        let (mut app, _asked) = app();
        click(&mut app, "Install on keyboard…").unwrap();
        // Without AULA's file there is no such button yet.
        if aulal99::pages::has_factory() {
            assert!(simulator(app.view()).click("Install").is_ok());
            click(&mut app, "Install").unwrap();
        }
        assert!(app.work.is_none());
    }

    #[test]
    fn changes_to_the_keys_wait_until_they_are_sent() {
        let (mut app, _asked) = app();
        click(&mut app, "Lighting").unwrap();
        assert!(window(&app).find("Send to keyboard").is_err());
        click(&mut app, "Ripples").unwrap();
        assert!(window(&app).find("Send to keyboard").is_ok());
        click(&mut app, "Discard").unwrap();
        assert!(app.board.unsent().is_empty());
    }

    #[test]
    fn a_button_can_be_dragged_to_another_place() {
        let (mut app, _asked) = app();
        let drag = |app: &mut App, from: (f32, f32), to: (f32, f32)| {
            let mut window = window(app);
            let left = iced::mouse::Button::Left;
            window.point_at(from);
            window.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(left))]);
            window.point_at(to);
            window.simulate([iced::Event::Mouse(mouse::Event::CursorMoved { position: to.into() })]);
            window.simulate([iced::Event::Mouse(mouse::Event::ButtonReleased(left))]);
            let messages: Vec<_> = window.into_messages().collect();
            for message in messages {
                _ = app.update(message);
            }
        };
        let labels = |app: &App, page: usize| -> Vec<String> {
            app.pages.layout.pages[page].buttons.iter().map(|button| button.label.clone()).collect()
        };
        let (terminal, browser, settings) = ((314.0, 220.0), (423.0, 220.0), (665.0, 439.0));
        drag(&mut app, terminal, browser);
        assert_eq!(labels(&app, 0)[..2], ["Browser", "Terminal"]);
        drag(&mut app, terminal, settings);
        assert_eq!(labels(&app, 1), ["Overview", "Show desktop", "Browser", "Settings"]);
        // A click without a drag only chooses.
        drag(&mut app, terminal, (terminal.0 + 2.0, terminal.1));
        assert_eq!(labels(&app, 0)[0], "Terminal");
    }

    /// For looking at the app without opening it. Saves a picture of every section.
    #[test]
    #[ignore = "writes pictures to the folder in AULA_SHOTS"]
    fn every_section_can_be_drawn() {
        let folder = std::path::PathBuf::from(std::env::var("AULA_SHOTS").unwrap());
        let (mut app, asked) = app();
        let painter = Painter::new();
        app.catalog = Catalog::load();
        app.connection = "2.4G, battery 100%".into();
        app.service.active = Some(true);
        let save = |app: &mut App, name: &str| {
            for request in asked.try_iter() {
                let reply = match request {
                    draw::Request::Page(index, layout) => {
                        draw::Reply::Page(index, Ok(draw::picture(&painter.preview(&layout, index).unwrap())))
                    }
                    draw::Request::Icon(name) => {
                        let icon = painter.icon(&name, 40).ok().map(|art| draw::picture(&art));
                        draw::Reply::Icon(name, icon)
                    }
                };
                _ = app.update(Message::Drawn(reply));
            }
            for (mode, theme) in [("dark", theme::Mode::Dark), ("light", theme::Mode::Light)] {
                window(app)
                    .snapshot(&style::theme(theme))
                    .unwrap()
                    .matches_image(folder.join(format!("{name}-{mode}")))
                    .unwrap();
            }
        };
        app.draw_pages();
        app.refresh_icons();
        save(&mut app, "pages");
        for (chooser, name) in [
            (pages::Chooser::Icon, "icons"),
            (pages::Chooser::Program, "programs"),
            (pages::Chooser::Shortcut, "shortcuts"),
        ] {
            _ = app.update(Message::Pages(pages::Message::Choose(Some(chooser))));
            save(&mut app, name);
        }
        _ = app.update(Message::Pages(pages::Message::Choose(None)));
        _ = app.update(Message::Pages(pages::Message::Prepare(true)));
        app.screen = ScreenState::Updating;
        app.work = Some(Work::new("Installing the pages", true));
        _ = app.update(Message::Work(News::Event(Event::Progress { what: "Writing", done: 3, total: 10 })));
        save(&mut app, "install");
        (app.work, app.screen) = (None, ScreenState::Normal);
        for (section, name) in Section::ALL.into_iter().skip(1) {
            _ = app.update(Message::Go(section));
            save(&mut app, name);
        }
        _ = app.update(Message::Go(Section::Light));
        _ = app.update(Message::Board(board::Message::Effect("custom".parse().unwrap())));
        for (key, color) in
            [("w", "e53935"), ("a", "e53935"), ("s", "e53935"), ("d", "e53935"), ("space", "ffffff")]
        {
            _ = app.update(Message::Board(board::Message::Brush(color.into())));
            _ = app.update(Message::Board(board::Message::PaintKey(key.parse().unwrap())));
        }
        save(&mut app, "painted");
        _ = app.update(Message::Go(Section::Keys));
        _ = app.update(Message::Board(board::Message::PickKey("capslock".parse().unwrap())));
        _ = app.update(Message::Board(board::Message::Kind(board::Kind::Press)));
        _ = app.update(Message::Board(board::Message::Keys("ctrl+shift+t".into())));
        save(&mut app, "key");
    }
}
