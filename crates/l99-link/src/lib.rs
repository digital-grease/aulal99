// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Finds the AULA L99 and exchanges packets with it.
//!
//! Only [`Keyboard::apply`] changes anything on the keyboard, and only
//! [`Screen::store`] and [`UpdateMode::install`] on the screen.
//! [`Screen::open_first_if_dark`] can change the page it shows.

mod keyboard;
mod screen;
mod update;

pub use keyboard::{Cable, Dongle, Keyboard, is_wired};
pub use screen::{Screen, ScreenState, screen_connection, screen_state};
pub use update::{Identity, Progress, UpdateMode};

use l99_proto::ReplyError;

/// Something went wrong while talking to the keyboard or its screen.
#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    /// The device is not connected this way.
    #[error("{0} not found")]
    NotFound(&'static str),
    /// The dongle is there, but the keyboard is not listening.
    #[error(
        "the keyboard is not answering on 2.4G. Press a key to wake it, and check that it is on and set to 2.4G"
    )]
    Asleep,
    /// The touchscreen takes no data or gives no answers.
    #[error("the touchscreen does not answer. If that goes on, switch the keyboard off and on")]
    Silent,
    /// The device did not answer in time.
    #[error("no answer to {0}")]
    NoAnswer(String),
    /// Some packets of a change were never answered.
    #[error("{what}: the keyboard did not answer packet {packet}. The change may be incomplete; try again")]
    Incomplete {
        /// The change being made.
        what: &'static str,
        /// Which packet, counting from 1.
        packet: usize,
    },
    /// The device answered, but not as expected.
    #[error("{what}: {reason}")]
    Reply {
        /// What was being done.
        what: String,
        /// What was wrong with the answer.
        reason: ReplyError,
    },
    /// The keyboard interface failed.
    #[error(transparent)]
    Hid(#[from] hidapi::HidError),
    /// The screen's serial port could not be used.
    #[error(transparent)]
    Serial(#[from] serialport::Error),
    /// Reading or writing failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl LinkError {
    /// Whether the touchscreen is there but silent. Once its serial port has locked up,
    /// even opening that can time out.
    #[must_use]
    pub fn is_silence(&self) -> bool {
        let timed_out = std::io::ErrorKind::TimedOut;
        match self {
            Self::Silent | Self::NoAnswer(_) => true,
            Self::Serial(e) => e.kind() == serialport::ErrorKind::Io(timed_out),
            Self::Io(e) => e.kind() == timed_out,
            _ => false,
        }
    }
}
