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
mod single;
mod style;

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use anyhow::Result;
use aulal99::Event;
use aulal99::layout::Layout;
use futures_util::{Stream, StreamExt as _, stream};
use iced::widget::image::Handle;
use iced::widget::{button, column, container, progress_bar, row, space, text};
use iced::{Center, Element, Fill, Size, Subscription, Task, Theme, theme, window};
use l99_link::{Cable, Dongle, LinkError, ScreenState, is_wired, screen_state};
use l99_profile::Profile;

use desktop::Catalog;
use jobs::News;

/// How often to look whether the screen is there. This only reads a few files.
const LOOK: Duration = Duration::from_secs(1);
/// How often to ask a keyboard that does not answer. That does not wake it.
const RETRY: Duration = Duration::from_secs(15);
/// How often to ask for the battery level while the window is in use. Every question
/// restarts the keyboard's sleep timer.
const REFRESH: Duration = Duration::from_mins(1);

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
    keyboard: Keyboard,
    work: Option<Work>,
    /// An install is done, and the screen has yet to leave update mode.
    leaving: bool,
    /// A newer version is installed than the one that is running.
    outdated: bool,
    /// The last result, and whether it is a problem.
    notice: Option<(String, bool)>,
}

/// While the screen leaves update mode, which looks as if nothing happened.
const RESTARTING: &str = "The screen is restarting, which takes about 10 seconds. Do not press the keys again \
    meanwhile, or it goes back into update mode.";
const BACK_AGAIN: &str = "The screen is in update mode again, because the keys were pressed twice. Hold Fn, press \
    X, 0, 6 once, and wait about 10 seconds.";

/// What is known about the keyboard, and when it was asked.
struct Keyboard {
    connection: Connection,
    /// It is in wired mode.
    wired: bool,
    /// It is being asked at the moment.
    checking: bool,
    checked: Instant,
    /// How it was connected when it was asked.
    asked: Option<(ScreenState, bool)>,
    /// The app's window is the one in use.
    focused: bool,
}

/// How the keyboard is connected.
#[derive(Debug, Clone)]
struct Connection {
    text: String,
    answered: bool,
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
    /// The screen has to leave update mode afterwards.
    leaves: bool,
}

impl Connection {
    fn find() -> Self {
        let result = match Cable::open() {
            Ok(_) => Ok("Wired mode".into()),
            Err(_) => match Dongle::open().and_then(|dongle| dongle.battery()) {
                Ok(battery) => Ok(format!("2.4G, battery {battery}%")),
                Err(LinkError::Asleep) => Err("Not answering on 2.4G. Press a key to wake it".into()),
                Err(LinkError::NotFound(_)) => Err("No keyboard found".into()),
                Err(e) => Err(e.to_string()),
            },
        };
        let answered = result.is_ok();
        Self { text: result.unwrap_or_else(|problem| problem), answered }
    }
}

impl Work {
    const fn new(title: &'static str, locked: bool) -> Self {
        Self {
            title,
            note: String::new(),
            progress: None,
            locked,
            sends: None,
            reloads: false,
            leaves: false,
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    Ignore,
    Go(Section),
    Mode(theme::Mode),
    Look,
    /// The screen's state, and whether the keyboard is in wired mode.
    Seen(ScreenState, bool),
    Focused(bool),
    Check,
    Checked(Connection, service::State),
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
    /// Another window wants to take the place of this one.
    MakeWay(single::Question),
    Leave,
}

impl App {
    /// Loads everything from disk.
    fn new(others: impl Stream<Item = single::Question> + Send + 'static) -> Result<(Self, Task<Message>)> {
        let pages = pages::Editor::new(Layout::load(&Layout::path()?)?)?;
        let (draw, drawn) = draw::start();
        let mut app = Self::with(pages, board::Board::load()?, service::Service::load()?, draw);
        (app.screen, app.keyboard.wired) = (screen_state(), is_wired());
        app.draw_pages();
        app.refresh_icons();
        let tasks = Task::batch([
            Task::stream(drawn).map(Message::Drawn),
            board::quick(Catalog::load).map(Message::Loaded),
            iced::system::theme().map(Message::Mode),
            app.check(),
            Task::stream(others).map(Message::MakeWay),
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
            keyboard: Keyboard {
                connection: Connection { text: "Looking for the keyboard…".into(), answered: true },
                wired: false,
                checking: false,
                checked: Instant::now(),
                asked: None,
                focused: true,
            },
            work: None,
            leaving: false,
            outdated: false,
            notice: None,
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Ignore | Message::FactoryChosen(None) => {}
            Message::Go(section) => (self.section, self.notice) = (section, None),
            Message::Mode(mode) => self.mode = mode,
            Message::Look => {
                self.outdated = self.outdated || is_replaced(std::env::current_exe().ok().as_deref());
                return self.update(Message::Seen(screen_state(), is_wired()));
            }
            Message::Seen(screen, wired) => {
                let before = std::mem::replace(&mut self.screen, screen);
                self.keyboard.wired = wired;
                if self.leaving && screen != before {
                    match screen {
                        ScreenState::Normal => {
                            self.leaving = false;
                            self.tell("The screen is back, with your new pages.");
                        }
                        ScreenState::Absent => self.tell(RESTARTING),
                        ScreenState::Updating => self.tell(BACK_AGAIN),
                    }
                }
                if self.is_check_due() {
                    return self.check();
                }
            }
            Message::Focused(focused) => self.keyboard.focused = focused,
            Message::Check => return self.check(),
            Message::Checked(connection, state) => {
                (self.keyboard.connection, self.service.state) = (connection, Some(state));
                (self.keyboard.checking, self.keyboard.checked) = (false, Instant::now());
            }
            Message::Loaded(catalog) => {
                self.catalog = catalog;
                self.refresh_icons();
            }
            Message::Drawn(draw::Reply::Page(index, result)) => match result {
                Ok(picture) => _ = self.pages.pictures.insert(index, picture),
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
            Message::MakeWay(question) => {
                let stays = self.is_busy();
                question.answer(!stays);
                if stays {
                    self.tell("You opened the app again. This window stays, because it has unsaved changes.");
                    let attention = Some(window::UserAttention::Informational);
                    return window::latest()
                        .and_then(move |window| window::request_user_attention(window, attention));
                }
                // The answer has to get out first.
                return board::quick(|| std::thread::sleep(Duration::from_millis(200)))
                    .map(|()| Message::Leave);
            }
            Message::Leave => return iced::exit(),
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

    /// Whether what is known about the keyboard is too old.
    fn is_check_due(&self) -> bool {
        let Keyboard { connection: Connection { answered, .. }, focused, .. } = self.keyboard;
        let wait = if answered { REFRESH } else { RETRY };
        self.keyboard.asked != Some((self.screen, self.keyboard.wired))
            || ((focused || !answered) && self.keyboard.checked.elapsed() >= wait)
    }

    /// Asks the keyboard how it is connected, unless something else needs it.
    fn check(&mut self) -> Task<Message> {
        if self.keyboard.checking || self.work.is_some() || self.screen == ScreenState::Updating {
            return Task::none();
        }
        self.keyboard.checking = true;
        self.keyboard.asked = Some((self.screen, self.keyboard.wired));
        board::quick(|| (Connection::find(), service::State::check()))
            .map(|(connection, state)| Message::Checked(connection, state))
    }

    /// Whether something would be lost if this window closed now.
    fn is_busy(&self) -> bool {
        self.work.is_some() || self.pages.has_edits() || self.board.has_edits()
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
                if let Some(Work { sends, reloads, leaves, .. }) = work.filter(|_| done) {
                    self.leaving = leaves;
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
            text(&self.keyboard.connection.text).size(13),
            text(screen).size(13).style(style::muted),
            self.outdated.then(|| {
                text("A newer version is installed. Close this window and open the app again.")
                    .size(13)
                    .style(style::accent)
            }),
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
            window::events().map(|(_, event)| match event {
                window::Event::Focused => Message::Focused(true),
                window::Event::Unfocused => Message::Focused(false),
                _ => Message::Ignore,
            }),
        ])
    }

    fn theme(&self) -> Theme {
        style::theme(self.mode)
    }
}

/// Whether this program's file was replaced. Linux then marks the path of the old one.
fn is_replaced(program: Option<&Path>) -> bool {
    program.is_some_and(|path| path.to_string_lossy().ends_with(" (deleted)"))
}

fn main() -> Result<()> {
    let (_place, others) = match single::enter() {
        single::Entry::Alone(connection, others) => (Some(connection), Some(others)),
        single::Entry::Unknown => (None, None),
        single::Entry::Occupied => {
            println!("The app is open already, with unsaved changes.");
            return Ok(());
        }
    };
    // Problems with files are easier to read here than in a window.
    let others = stream::iter(others).flatten();
    let first = std::cell::RefCell::new(Some(App::new(others)?));
    // It is only called once.
    let boot = move || first.borrow_mut().take().unwrap_or_else(|| std::process::exit(1));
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
    use aulal99::layout::Scenes;
    use aulal99::service::config::Config;
    use iced::mouse;
    use iced_test::simulator::Simulator;
    use iced_test::{Error, simulator};

    use super::*;

    const READY: service::State = service::State { active: true, helper: true };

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
    fn after_an_install_the_app_waits_for_the_screen() {
        let (mut app, _asked) = app();
        app.screen = ScreenState::Updating;
        app.work = Some(Work { leaves: true, ..Work::new("Installing the pages", true) });
        _ = app.update(Message::Work(News::Done(Ok(aulal99::pages::LEAVE.into()))));
        assert!(window(&app).find(aulal99::pages::LEAVE).is_ok());
        // The keys were pressed again too early.
        for (screen, text) in [
            (ScreenState::Updating, aulal99::pages::LEAVE),
            (ScreenState::Absent, RESTARTING),
            (ScreenState::Updating, BACK_AGAIN),
            (ScreenState::Absent, RESTARTING),
        ] {
            _ = app.update(Message::Seen(screen, true));
            assert!(app.leaving && window(&app).find(text).is_ok(), "{text}");
        }
        _ = app.update(Message::Seen(ScreenState::Normal, true));
        assert!(window(&app).find("The screen is back, with your new pages.").is_ok());
        assert!(!app.leaving);
    }

    #[test]
    fn the_connection_is_checked_until_the_keyboard_answers() {
        let (mut app, _asked) = app();
        let ago = |time| Instant::now().checked_sub(time).unwrap();
        let answer =
            |text: &str, answered| Message::Checked(Connection { text: text.into(), answered }, READY);
        let seen = Message::Seen(ScreenState::Absent, false);
        _ = app.update(seen.clone());
        assert!(app.keyboard.checking, "nobody has asked yet");
        _ = app.update(answer("Not answering", false));
        assert!(window(&app).find("Not answering").is_ok());
        assert!(!app.is_check_due(), "it was asked a moment ago");
        app.keyboard.checked = ago(RETRY);
        _ = app.update(Message::Focused(false));
        _ = app.update(seen.clone());
        assert!(app.keyboard.checking, "even while another window is in use");

        _ = app.update(answer("2.4G, battery 90%", true));
        assert!(window(&app).find("Not answering").is_err());
        assert!(window(&app).find("2.4G, battery 90%").is_ok());
        app.keyboard.checked = ago(REFRESH);
        assert!(!app.is_check_due(), "this would keep the keyboard awake for nobody");
        _ = app.update(Message::Focused(true));
        assert!(app.is_check_due());

        // A change while it is being asked counts too.
        _ = app.update(seen);
        _ = app.update(Message::Seen(ScreenState::Normal, true));
        _ = app.update(answer("2.4G, battery 90%", true));
        assert!(app.is_check_due(), "it is wired now");
        app.work = Some(Work::new("Installing the pages", true));
        _ = app.check();
        assert!(!app.keyboard.checking, "nothing may disturb an install");
    }

    #[test]
    fn only_a_window_without_changes_makes_way() {
        let (mut app, _asked) = app();
        let ask = |app: &mut App| {
            let (question, mut answer) = single::Question::new();
            _ = app.update(Message::MakeWay(question));
            answer.try_recv().unwrap()
        };
        assert_eq!(ask(&mut app), Some(true));
        click(&mut app, "Add button").unwrap();
        assert_eq!(ask(&mut app), Some(false));
        assert!(app.notice.is_some());
        click(&mut app, "Discard").unwrap();
        assert_eq!(ask(&mut app), Some(true));
        app.work = Some(Work::new("Installing the pages", true));
        assert_eq!(ask(&mut app), Some(false));
    }

    #[test]
    fn lighting_can_only_be_adjusted_once_there_is_an_effect() {
        let (mut app, _asked) = app();
        click(&mut app, "Lighting").unwrap();
        assert!(window(&app).find("Brightness").is_err());
        click(&mut app, "Breath").unwrap();
        assert!(window(&app).find("Brightness").is_ok());
    }

    #[test]
    fn an_old_window_says_so() {
        assert!(is_replaced(Some(Path::new("/x/aulal99-app (deleted)"))));
        assert!(!is_replaced(std::env::current_exe().ok().as_deref()));
        let (mut app, _asked) = app();
        let text = "A newer version is installed. Close this window and open the app again.";
        assert!(window(&app).find(text).is_err());
        app.outdated = true;
        assert!(window(&app).find(text).is_ok());
    }

    #[test]
    fn changes_to_the_keys_wait_until_they_are_sent() {
        let (mut app, _asked) = app();
        click(&mut app, "Lighting").unwrap();
        assert!(window(&app).find("Send to keyboard").is_err());
        click(&mut app, "Ripples").unwrap();
        assert!(window(&app).find("Send to keyboard").is_ok());
        click(&mut app, "Discard").unwrap();
        assert_eq!(app.board.unsent(), vec![]);
    }

    /// Moves the mouse from one point to another with its button held down.
    fn drag(app: &mut App, from: (f32, f32), to: (f32, f32)) {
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
    }

    fn labels(layout: &Layout, page: usize) -> Vec<&str> {
        layout.pages[page].buttons.iter().map(|button| button.label.as_str()).collect()
    }

    const TERMINAL: (f32, f32) = (314.0, 220.0);
    const BROWSER: (f32, f32) = (423.0, 220.0);
    const SETTINGS: (f32, f32) = (665.0, 439.0);

    #[test]
    fn a_button_can_be_dragged_to_another_place() {
        let (mut app, _asked) = app();
        drag(&mut app, TERMINAL, BROWSER);
        assert_eq!(labels(&app.pages.layout, 0)[..2], ["Browser", "Terminal"]);
        drag(&mut app, TERMINAL, SETTINGS);
        assert_eq!(labels(&app.pages.layout, 1), ["Louder", "Quieter", "Browser", "Sleep"]);
        // A click without a drag only chooses.
        drag(&mut app, TERMINAL, (TERMINAL.0 + 2.0, TERMINAL.1));
        assert_eq!(labels(&app.pages.layout, 0)[0], "Terminal");
    }

    /// Two more pages than we can make ourselves.
    fn made_elsewhere() -> pages::Editor {
        let mut layout = Layout::example().unwrap();
        layout.pages.extend(layout.pages.clone());
        let (file, asleep) = ("pages.bin".into(), vec![2]);
        layout.scenes = Some(Scenes { file, main: 19, sleep: 2, asleep, wake: 26, minutes: None });
        pages::Editor::new(Some(layout)).unwrap()
    }

    #[test]
    fn buttons_of_pages_made_elsewhere_keep_their_places() {
        let (mut app, _asked) = app();
        app.pages = made_elsewhere();
        let old = app.pages.layout.clone();
        for page in 0..old.pages.len() {
            let picture = draw::picture(&Painter::new().preview(&old, page).unwrap());
            _ = app.update(Message::Drawn(draw::Reply::Page(page, Ok(picture))));
        }
        for gone in ["Add button", "Remove button", "Remove page", "Move on", "Choose icon"] {
            assert!(window(&app).find(gone).is_err(), "{gone}");
        }
        drag(&mut app, TERMINAL, BROWSER);
        drag(&mut app, TERMINAL, SETTINGS);
        assert_eq!(app.pages.layout, old);
        // The third page is below the first one.
        let third = (BROWSER.0, BROWSER.1 + 432.0);
        drag(&mut app, third, third);
        _ = app.update(Message::Pages(pages::Message::Label("Changed".into())));
        assert_eq!(labels(&app.pages.layout, 2)[..3], ["Terminal", "Changed", "Files"]);
        assert_eq!([0, 1, 3].map(|page| labels(&app.pages.layout, page) == labels(&old, page)), [true; 3]);
    }

    /// For looking at the app without opening it. Saves a picture of every section.
    #[test]
    #[ignore = "writes pictures to the folder in AULA_SHOTS"]
    fn every_section_can_be_drawn() {
        let folder = std::path::PathBuf::from(std::env::var("AULA_SHOTS").unwrap());
        let (mut app, asked) = app();
        let painter = Painter::new();
        app.catalog = Catalog::load();
        app.keyboard.connection.text = "2.4G, battery 100%".into();
        app.service.state = Some(READY);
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
        let usual = std::mem::replace(&mut app.pages, made_elsewhere());
        app.draw_pages();
        save(&mut app, "elsewhere");
        app.pages = usual;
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

    #[test]
    fn it_says_why_buttons_do_nothing() {
        let (mut app, _asked) = app();
        let connection = || Connection { text: "Wired mode".into(), answered: true };
        for (state, words) in [
            (service::State { active: false, ..READY }, "not running"),
            (service::State { helper: false, ..READY }, "aulal99-taps"),
        ] {
            _ = app.update(Message::Checked(connection(), state));
            let problem = state.problem().unwrap();
            assert!(problem.contains(words));
            for section in [Section::Pages, Section::Settings] {
                _ = app.update(Message::Go(section));
                assert!(window(&app).find(problem).is_ok(), "{problem}");
            }
        }
        _ = app.update(Message::Checked(connection(), READY));
        assert!(window(&app).find("It is running.").is_ok());
    }
}
