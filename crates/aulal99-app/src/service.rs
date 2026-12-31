// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the background service does. Changes take effect at once.

use std::ops::RangeInclusive;
use std::process::{Command, Stdio};

use anyhow::{Result, ensure};
use aulal99::service::config::{ColorSet, Config, Dim, Lights, Music, Times, Weather};
use aulal99::service::{helper_is_installed, weather};
use iced::widget::{button, column, container, pick_list, row, scrollable, slider, text};
use iced::{Center, Element, Fill, Task};
use l99_proto::music::COLORS;

use crate::{App, Message as Main, jobs, style};

/// The service's settings.
pub struct Service {
    pub config: Config,
    place: String,
    searching: bool,
    /// Nothing until that is known.
    pub state: Option<State>,
}

/// What the screen's buttons need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    pub active: bool,
    pub helper: bool,
}

impl State {
    pub fn check() -> Self {
        Self { active: is_active(), helper: helper_is_installed() }
    }

    /// Why the buttons do nothing.
    pub const fn problem(self) -> Option<&'static str> {
        if !self.active {
            Some("The background service is not running, so the screen's buttons do nothing.")
        } else if !self.helper {
            Some("The screen's buttons need aulal99-taps, which is not installed. See Set up in the README.")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Tray(bool),
    Live(bool),
    Dim(bool),
    Place(String),
    Find,
    Found(Result<Weather, String>),
    NoWeather,
    Fahrenheit(bool),
    Music(Option<Lights>),
    Colors(ColorSet),
    /// Only shown until [`Message::Save`], because a slider sends many of them.
    Times(Times),
    Save,
    Usual,
    Start,
}

impl Service {
    pub fn load() -> Result<Self> {
        Ok(Self::with(Config::load(&Config::path()?)?))
    }

    pub fn with(config: Config) -> Self {
        let place = config.weather.as_ref().map(|weather| weather.place.clone()).unwrap_or_default();
        Self { config, place, searching: false, state: None }
    }
}

fn is_active() -> bool {
    let check = Command::new("systemctl").args(["--user", "--quiet", "is-active", "aulal99"]).status();
    check.is_ok_and(|status| status.success())
}

fn start() -> Result<()> {
    let output = Command::new("systemctl")
        .args(["--user", "enable", "--now", "aulal99"])
        .stdin(Stdio::null())
        .output()?;
    ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr).trim());
    Ok(())
}

impl App {
    pub fn update_service(&mut self, message: Message) -> Task<Main> {
        let service = &mut self.service;
        let old = service.config.clone();
        let save = matches!(message, Message::Save);
        let config = &mut service.config;
        match message {
            Message::Tray(on) => config.tray = on,
            Message::Live(on) => config.live.enabled = on,
            Message::Dim(on) => config.dim = on.then(Dim::default),
            Message::Place(place) => service.place = place,
            Message::Find => {
                service.searching = true;
                let place = service.place.clone();
                let fahrenheit = config.weather.as_ref().is_some_and(|weather| weather.fahrenheit);
                return jobs::once(move || {
                    let found = weather::find(place.trim(), fahrenheit).map_err(|e| format!("{e:#}"));
                    Main::Service(Message::Found(found))
                });
            }
            Message::Found(result) => {
                service.searching = false;
                match result {
                    Ok(found) => {
                        service.place.clone_from(&found.place);
                        config.weather = Some(found);
                    }
                    Err(e) => self.complain(format!("Weather: {e}")),
                }
            }
            Message::NoWeather => (config.weather, service.place) = (None, String::new()),
            Message::Fahrenheit(on) => _ = config.weather.as_mut().map(|weather| weather.fahrenheit = on),
            Message::Music(lights) => {
                let old = config.music.unwrap_or_default();
                config.music =
                    Some(Music { enabled: lights.is_some(), lights: lights.unwrap_or(old.lights), ..old });
            }
            Message::Colors(colors) => _ = config.music.as_mut().map(|music| music.colors = colors),
            Message::Times(times) => {
                config.taps = times;
                return Task::none();
            }
            Message::Save => {}
            Message::Usual => config.taps = Times::default(),
            Message::Start => {
                match start() {
                    Ok(()) => self.service.state = Some(State::check()),
                    Err(e) => self.complain(format!("The service did not start: {e:#}")),
                }
                return Task::none();
            }
        }
        if self.service.config != old || save {
            let new = self.service.config.clone();
            let result = Config::edit(|config| {
                *config = new;
                Ok(())
            });
            if let Err(e) = result {
                self.service.config = old;
                self.complain(format!("Not saved: {e:#}"));
            }
        }
        Task::none()
    }

    pub fn view_settings(&self) -> Element<'_, Main> {
        let content = column![self.view_board_settings(), self.view_service()].spacing(20);
        column![
            style::heading("Settings", "The keyboard itself, and what runs in the background."),
            scrollable(content).spacing(8).height(Fill)
        ]
        .spacing(18)
        .into()
    }

    fn view_service(&self) -> Element<'_, Main> {
        let service = &self.service;
        let config = &service.config;
        let state = match service.state.map(|state| (state.problem(), state.active)) {
            Some((None, _)) => row![text("It is running.").size(14).style(text::success)],
            Some((Some(problem), active)) => row![
                text(problem).size(14).style(style::problem),
                (!active).then(|| style::press("Start it", Message::Start))
            ],
            None => row![],
        };
        let find = (!service.searching && !service.place.trim().is_empty()).then_some(Message::Find);
        let weather = config.weather.as_ref();
        let place = row![
            style::field("Town or city", &service.place, Message::Place).on_submit(Message::Find).width(300),
            style::press(if service.searching { "Searching…" } else { "Find" }, find),
            weather.is_some().then(|| style::press("No weather", Message::NoWeather)),
            weather.map(|weather| style::switch("Fahrenheit", weather.fahrenheit, Message::Fahrenheit))
        ]
        .spacing(10)
        .align_y(Center);
        let shown = weather.map_or("No weather is shown.", |weather| weather.place.as_str());
        let lights = config.followed().map(|music| music.lights);
        let modes = [
            (Some(Lights::Up), "Up from the bottom"),
            (Some(Lights::Down), "Down from the top"),
            (Some(Lights::Off), "Only on the screen"),
            (None, "Off"),
        ];
        let modes = modes.map(|(mode, name)| {
            button(text(name).size(14))
                .padding([7, 12])
                .style(style::choice(mode == lights))
                .on_press(Message::Music(mode))
                .into()
        });
        let sets: Vec<ColorSet> = COLORS.iter().filter_map(|colors| colors.name.parse().ok()).collect();
        let colors = config.followed().filter(|music| music.lights != Lights::Off).map(|music| {
            style::labelled(
                "Colours",
                pick_list(sets, Some(music.colors), Message::Colors).text_size(14).padding(9).width(180),
            )
        });
        let dim = "Dim the keyboard's screen while nobody uses the computer (with the cable in)";
        let content = column![
            row![text("Background service").size(18), state.spacing(10).align_y(Center)].spacing(16).align_y(Center),
            style::switch("Show the battery level in the system tray", config.tray, Message::Tray),
            style::switch("Show load, clock and weather on the Real-time page", config.live.enabled, Message::Live),
            style::switch(dim, config.dim.is_some(), Message::Dim),
            style::labelled(
                "Weather for",
                column![
                    place,
                    text(format!(
                        "{shown} The weather comes from Open-Meteo, which gets the place rounded to about 11 km. \
                         The unit on the screen itself changes with the next install of the pages."
                    ))
                    .size(12)
                    .style(style::muted)
                ]
                .spacing(6)
            ),
            style::labelled("Bars that follow the music", row(modes).spacing(6)),
            colors,
            view_times(&config.taps)
        ]
        .spacing(20);
        Element::from(container(content).style(style::card).padding(20).width(Fill)).map(Main::Service)
    }
}

/// The times around the taps on the screen.
fn view_times(times: &Times) -> Element<'_, Message> {
    let line =
        |name: String, range: RangeInclusive<u64>, value: u64, change: fn(&mut Times, usize, u64), index| {
            // Sliders have no large numbers.
            let small = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
            let changed = move |value: u32| {
                let mut times = times.clone();
                change(&mut times, index, value.into());
                Message::Times(times)
            };
            row![
                text(name).size(14).width(330),
                slider(small(*range.start())..=small(*range.end()), small(value), changed)
                    .step(100_u32)
                    .on_release(Message::Save)
                    .width(220),
                text(format!("{value} ms")).size(14)
            ]
            .spacing(12)
            .align_y(Center)
        };
    let look = |times: &mut Times, _, value| times.look_ms = value;
    let settle = |times: &mut Times, _, value| times.settle_ms = value;
    let count = u64::try_from(times.ask_ms.len()).unwrap_or(1).max(1);
    let asks = times.ask_ms.iter().zip(0_u64..).enumerate().map(|(index, (value, place))| {
        // Room for those before and after it.
        let first = Times::ASK.start() + place * Times::APART;
        let last = Times::ASK.end() - (count - 1 - place) * Times::APART;
        let name = if index == 0 { "Ask the screen for its page after" } else { "and again after" };
        line(name.into(), first..=last, *value, Times::set_ask, index).into()
    });
    let usual = (*times != Times::default()).then(|| style::press("Usual times", Message::Usual));
    style::labelled(
        "When the keyboard comes or changes its connection",
        column![
            line("Look for it every".into(), Times::LOOK, times.look_ms, look, 0),
            line("Leave it to the desktop first for".into(), Times::SETTLE, times.settle_ms, settle, 0),
            column(asks).spacing(8),
            text("The screen can only be asked while the cable is in.").size(12).style(style::muted),
            usual
        ]
        .spacing(8),
    )
}
