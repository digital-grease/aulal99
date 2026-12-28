// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pictures and animations for the touchscreen.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aulal99::{Event, picture};
use iced::widget::image::Handle;
use iced::widget::{button, column, container, image, row, text};
use iced::{Center, Color, Element, Fill, Task};
use l99_link::ScreenState;
use l99_proto::upload::{HEIGHT, Slot, Upload, WIDTH};

use crate::{App, Message as Main, jobs, style};

/// What has been chosen so far.
pub struct Pictures {
    slot: Slot,
    file: Option<PathBuf>,
    whole: bool,
    ready: Option<Arc<Ready>>,
    /// Which picture of an animation is shown.
    frame: usize,
    problem: Option<String>,
    /// Counts conversions, so that an old one cannot replace a newer one.
    number: u64,
    working: bool,
}

/// A converted picture.
#[derive(Debug)]
pub struct Ready {
    upload: Upload,
    frames: Vec<Handle>,
    time: Duration,
}

#[derive(Debug, Clone)]
pub enum Message {
    Slot(Slot),
    Browse,
    Picked(Option<PathBuf>),
    Whole(bool),
    Converted(u64, Result<Arc<Ready>, String>),
    Next,
    Upload,
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            slot: Slot::Photo,
            file: None,
            whole: false,
            ready: None,
            frame: 0,
            problem: None,
            number: 0,
            working: false,
        }
    }
}

impl Pictures {
    /// How long each picture of the animation is shown, if there is one.
    pub fn time(&self) -> Option<Duration> {
        self.ready.as_ref().filter(|ready| ready.frames.len() > 1).map(|ready| ready.time)
    }

    fn convert(&mut self) -> Task<Main> {
        let Some(file) = self.file.clone() else { return Task::none() };
        self.number += 1;
        (self.ready, self.problem, self.working) = (None, None, true);
        let (slot, whole, number) = (self.slot, self.whole, self.number);
        jobs::once(move || {
            let result = picture::convert(slot, &file, whole).and_then(|upload| {
                let (pictures, time) = picture::frames(&upload)?;
                let frames = pictures.into_iter().map(|picture| {
                    let (width, height) = picture.dimensions();
                    Handle::from_rgba(
                        width,
                        height,
                        ::image::DynamicImage::from(picture).into_rgba8().into_raw(),
                    )
                });
                Ok(Arc::new(Ready { frames: frames.collect(), upload, time }))
            });
            Main::Pictures(Message::Converted(number, result.map_err(|e| format!("{e:#}"))))
        })
    }
}

impl App {
    pub fn update_pictures(&mut self, message: Message) -> Task<Main> {
        let pictures = &mut self.pictures;
        match message {
            Message::Slot(slot) => {
                pictures.slot = slot;
                return pictures.convert();
            }
            Message::Browse => {
                let dialog = rfd::AsyncFileDialog::new()
                    .set_title("Choose a picture for the keyboard's screen")
                    .add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "webp"]);
                return Task::perform(dialog.pick_file(), |file| {
                    Main::Pictures(Message::Picked(file.map(|file| file.path().to_owned())))
                });
            }
            Message::Picked(Some(file)) => {
                pictures.file = Some(file);
                return pictures.convert();
            }
            Message::Whole(whole) => {
                pictures.whole = whole;
                return pictures.convert();
            }
            Message::Converted(number, result) if number == pictures.number => {
                (pictures.working, pictures.frame) = (false, 0);
                match result {
                    Ok(ready) => pictures.ready = Some(ready),
                    Err(problem) => pictures.problem = Some(problem),
                }
            }
            Message::Picked(None) | Message::Converted(..) => {}
            Message::Next => {
                let count = pictures.ready.as_ref().map_or(1, |ready| ready.frames.len());
                pictures.frame = (pictures.frame + 1) % count.max(1);
            }
            Message::Upload => {
                if let Some(ready) = pictures.ready.clone() {
                    return self.work_on("Storing the picture", move |report| {
                        let total = ready.upload.len();
                        picture::upload(&ready.upload, |done| {
                            report(Event::Progress { what: "Storing", done, total });
                            true
                        })?;
                        Ok(format!("The picture is on the keyboard. {}", picture::REOPEN))
                    });
                }
            }
        }
        Task::none()
    }

    pub fn view_pictures(&self) -> Element<'_, Main> {
        let pictures = &self.pictures;
        let places = [
            (Slot::Photo, "Photo", "On the Photos page."),
            (Slot::Animation, "Animation", "Fills the screen. Opened with Effects on the Home page."),
            (
                Slot::Background,
                "Background",
                "Behind the Home page, when it is chosen in the screen's settings.",
            ),
        ];
        let buttons = places.map(|(slot, name, _)| {
            let button =
                button(text(name).size(14)).padding([7, 14]).style(style::choice(slot == pictures.slot));
            button.on_press(Message::Slot(slot)).into()
        });
        let hint = places.iter().find(|(slot, ..)| *slot == pictures.slot).map_or("", |(.., hint)| hint);
        let chosen =
            pictures.file.as_ref().and_then(|file| file.file_name()?.to_str()).unwrap_or("No file chosen");
        let state: Element<'_, Message> = if pictures.working {
            text("Converting…").size(14).style(style::muted).into()
        } else if let Some(problem) = &pictures.problem {
            text(problem).size(14).style(style::problem).into()
        } else {
            let count = pictures.ready.as_ref().map_or(0, |ready| ready.frames.len());
            text(if count > 1 { format!("An animation with {count} pictures") } else { String::new() })
                .size(14)
                .style(style::muted)
                .into()
        };
        let connected = self.screen == ScreenState::Normal;
        let go = (connected && pictures.ready.is_some() && self.work.is_none()).then_some(Message::Upload);
        let left = column![
            style::labelled("Where it goes", column![row(buttons).spacing(6), text(hint).size(12).style(style::muted)].spacing(8)),
            style::labelled(
                "File",
                row![style::press("Choose a file…", Message::Browse), text(chosen).size(14)].spacing(12).align_y(Center)
            ),
            style::switch("Show all of it, with black around it", pictures.whole, Message::Whole),
            state,
            style::press("Store on the keyboard", go).style(style::strong),
            text(if connected {
                "Open the Home page on the keyboard's screen first. The picture that is there now is replaced, and cannot be read back."
            } else {
                "This needs the cable."
            })
            .size(12)
            .style(style::muted)
        ]
        .spacing(20)
        .width(420);
        let (width, height) = (
            0.95 * f32::from(u16::try_from(WIDTH).unwrap_or(0)),
            0.95 * f32::from(u16::try_from(HEIGHT).unwrap_or(0)),
        );
        let preview: Element<'_, Message> =
            match pictures.ready.as_ref().and_then(|ready| ready.frames.get(pictures.frame)) {
                Some(frame) => image(frame.clone()).width(width).height(height).into(),
                None => {
                    text("The preview appears here.").size(14).color(Color::from_rgb8(140, 140, 150)).into()
                }
            };
        let preview = container(preview)
            .center_x(width)
            .center_y(height)
            .style(|_| container::background(Color::BLACK));
        let content = row![left, preview].spacing(40).width(Fill);
        Element::from(
            column![
                style::heading("Pictures", "Your own pictures and animations on the keyboard's screen."),
                content
            ]
            .spacing(18),
        )
        .map(Main::Pictures)
    }
}
