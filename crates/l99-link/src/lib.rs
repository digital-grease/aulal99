// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Finds the AULA L99 and exchanges packets with it.
//!
//! Nothing in this crate sends a command that changes the keyboard, except
//! [`Dongle::send`], whose callers choose the packet.

mod keyboard;
mod screen;

pub use keyboard::{Cable, Dongle};
pub use screen::Screen;

use l99_proto::ReplyError;

/// Something went wrong while talking to the keyboard or its screen.
#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    /// The device is not connected this way.
    #[error("{0} not found")]
    NotFound(&'static str),
    /// The device did not answer in time.
    #[error("no answer to {0}")]
    NoAnswer(String),
    /// The device answered, but not as expected.
    #[error("{what}: {source}")]
    Reply {
        /// What was being done.
        what: String,
        /// What was wrong with the answer.
        source: ReplyError,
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
