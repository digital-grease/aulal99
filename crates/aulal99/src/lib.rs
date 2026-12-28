// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the command line tool and the app share.

#![allow(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    reason = "only the two programs of this project use it"
)]

/// Prints a line, and carries on if nobody is reading, as with `| head`.
#[macro_export]
macro_rules! say {
    ($($text:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($text)*);
    }};
}

pub mod design;
pub mod edit;
pub mod layout;
pub mod pages;
pub mod picture;
pub mod service;

/// What a longer job has to say while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Something to know.
    Note(String),
    /// How far it is.
    Progress { what: &'static str, done: usize, total: usize },
}

impl Event {
    fn note(text: impl Into<String>) -> Self {
        Self::Note(text.into())
    }
}
