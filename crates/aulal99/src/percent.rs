// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Progress on the terminal.

use std::io::{IsTerminal as _, Write as _, stderr};

/// One line that counts up to 100%. Shows nothing outside of a terminal.
pub struct Percent {
    label: &'static str,
    visible: bool,
    shown: Option<usize>,
}

impl Percent {
    pub fn new(label: &'static str) -> Self {
        Self { label, visible: stderr().is_terminal(), shown: None }
    }

    pub const fn label(&self) -> &'static str {
        self.label
    }

    pub fn show(&mut self, done: usize, total: usize) {
        let percent = done * 100 / total.max(1);
        if self.visible && self.shown != Some(percent) {
            self.shown = Some(percent);
            _ = write!(stderr(), "\r{}: {percent}%", self.label);
        }
    }
}

/// Ends the line, so that other text starts on a new one.
impl Drop for Percent {
    fn drop(&mut self) {
        if self.shown.is_some() {
            _ = writeln!(stderr());
        }
    }
}
