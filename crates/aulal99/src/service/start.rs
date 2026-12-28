// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Decides when to look whether the screen has started properly.
//!
//! After sleep, the keyboard signals the screen to start and does not check whether
//! that arrived. If it did not, the screen stays dark. Over the cable we can help.

use std::time::{Duration, Instant};

/// A normal start takes about two seconds.
const SETTLED: Duration = Duration::from_secs(5);

/// Asks for one look at the screen each time it has started.
#[derive(Default)]
pub struct Starts {
    /// The screen's connection over the cable, if there is one.
    cable: Option<String>,
    due: Option<Instant>,
}

impl Starts {
    /// Whether the time for that look has come.
    pub fn look_now(&mut self, cable: Option<&str>, now: Instant) -> bool {
        if self.cable.as_deref() != cable {
            self.cable = cable.map(Into::into);
            self.due = cable.map(|_| now + SETTLED);
        }
        self.due.take_if(|due| *due <= now).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_start_of_the_screen_gets_one_look() {
        let (mut starts, start) = (Starts::default(), Instant::now());
        let mut at = |second, cable| starts.look_now(cable, start + Duration::from_secs(second));
        assert_eq!([0, 4, 5, 6, 600].map(|s| at(s, Some("84"))), [false, false, true, false, false]);
        // It went away before its turn came, and then stayed.
        assert_eq!([601, 603].map(|s| at(s, Some("85"))), [false, false]);
        assert_eq!([604, 700].map(|s| at(s, None)), [false, false]);
        assert_eq!([701, 706, 707].map(|s| at(s, Some("86"))), [false, true, false]);
    }
}
