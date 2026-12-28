// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the background service does. Changes take effect at once.

use std::process::{Command, Stdio};

use anyhow::{Result, ensure};
use aulal99::service::config::{ColorSet, Config, Lights, Music, Weather};
use aulal99::service::weather;
use iced::widget::{button, column, container, pick_list, row, scrollable, text};
use iced::{Center, Element, Fill, Task};
use l99_proto::music::COLORS;

use crate::{App, Message as Main, jobs, style};

/// The service's settings.
pub struct Service {
    pub config: Config,
    place: String,
    searching: bool,
    /// Whether it runs. Nothing until that is known.
    pub active: Option<bool>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tray(bool),
    Live(bool),
    Place(String),
    Find,
    Found(Result<Weather, String>),
    NoWeather,
    Fahrenheit(bool),
    Music(Option<Lights>),
    Colors(ColorSet),
    Start,
}

impl Service {
    pub fn load() -> Result<Self> {
        Ok(Self::with(Config::load(&Config::path()?)?))
    }

    pub fn with(config: Config) -> Self {
        let place = config.weather.as_ref().map(|weather| weather.place.clone()).unwrap_or_default();
        Self { config, place, searching: false, active: None }
    }
}

/// Whether the service runs.
pub fn is_active() -> bool {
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
        let config = &mut service.config;
        match message {
            Message::Tray(on) => config.tray = on,
            Message::Live(on) => config.live.enabled = on,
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
                let colors = config.music.map(|music| music.colors).unwrap_or_default();
                config.music = lights.map(|lights| Music { lights, colors });
            }
            Message::Colors(colors) => _ = config.music.as_mut().map(|music| music.colors = colors),
            Message::Start => {
                match start() {
                    Ok(()) => self.service.active = Some(true),
                    Err(e) => self.complain(format!("The service did not start: {e:#}")),
                }
                return Task::none();
            }
        }
        if self.service.config != old {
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
        let state = match service.active {
            Some(true) => row![text("It is running.").size(14).style(text::success)],
            Some(false) => row![
                text("It is not running, so the screen's buttons do nothing.").size(14).style(style::problem),
                style::press("Start it", Message::Start)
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
        let lights = config.music.map(|music| music.lights);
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
        let colors = config.music.filter(|music| music.lights != Lights::Off).map(|music| {
            style::labelled(
                "Colours",
                pick_list(sets, Some(music.colors), Message::Colors).text_size(14).padding(9).width(180),
            )
        });
        let content = column![
            row![text("Background service").size(18), state.spacing(10).align_y(Center)].spacing(16).align_y(Center),
            style::switch("Show the battery level in the system tray", config.tray, Message::Tray),
            style::switch("Show load, clock and weather on the Real-time page", config.live.enabled, Message::Live),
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
            colors
        ]
        .spacing(20);
        Element::from(container(content).style(style::card).padding(20).width(Fill)).map(Main::Service)
    }
}
