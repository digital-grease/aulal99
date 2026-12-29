// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Notices when the screen starts, and decides when to look whether it did so properly.
//!
//! After sleep, the keyboard signals the screen to start and does not check whether
//! that arrived. If it did not, the screen stays dark. Over the cable we can help.

use std::time::{Duration, Instant};

/// A normal start takes about two seconds.
const SETTLED: Duration = Duration::from_secs(5);
/// The same with a start animation that is longer than AULA's.
const SETTLED_SLOWLY: Duration = Duration::from_secs(15);

/// Asks for one look at the screen each time it has started.
#[derive(Default)]
pub struct Starts {
    /// The screen's connection over the cable, if there is one.
    cable: Option<String>,
    due: Option<Instant>,
}

impl Starts {
    /// Whether the time for that look has come.
    pub fn look_now(&mut self, cable: Option<&str>, slow: bool, now: Instant) -> bool {
        if self.cable.as_deref() != cable {
            self.cable = cable.map(Into::into);
            self.due = cable.map(|_| now + if slow { SETTLED_SLOWLY } else { SETTLED });
        }
        self.due.take_if(|due| *due <= now).is_some()
    }
}

/// What is known about the keyboard at some moment.
#[derive(Debug, Clone, Default)]
pub struct Moment {
    /// The screen's connection over the cable, if there is one.
    pub cable: Option<String>,
    /// The keyboard does not answer on 2.4G.
    pub silent: bool,
    /// How long nobody has used the computer.
    pub unused: Duration,
    /// How long the keyboard waits before it sleeps, unless it never does.
    pub sleeps_after: Option<Duration>,
}

/// Notices when the screen turns off. When it starts again, it shows the Home page.
#[derive(Default)]
pub struct Watch {
    cable: Option<String>,
    off: bool,
}

impl Watch {
    /// Whether the screen has turned off since the last time.
    pub fn turned_off(&mut self, now: Moment) -> bool {
        if now.cable.is_some() || self.cable.is_some() {
            // The cable tells it at once and for certain.
            let changed = self.cable.is_some() && self.cable != now.cable;
            self.cable = now.cable;
            self.off = false;
            return changed;
        }
        let off = now.silent || now.sleeps_after.is_some_and(|after| now.unused >= after);
        let turned_off = off && !self.off;
        self.off = off;
        turned_off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_start_of_the_screen_gets_one_look() {
        let (mut starts, start) = (Starts::default(), Instant::now());
        let mut at = |second, cable| starts.look_now(cable, false, start + Duration::from_secs(second));
        assert_eq!([0, 4, 5, 6, 600].map(|s| at(s, Some("84"))), [false, false, true, false, false]);
        // It went away before its turn came, and then stayed.
        assert_eq!([601, 603].map(|s| at(s, Some("85"))), [false, false]);
        assert_eq!([604, 700].map(|s| at(s, None)), [false, false]);
        assert_eq!([701, 706, 707].map(|s| at(s, Some("86"))), [false, true, false]);
        let mut at = |second| starts.look_now(Some("87"), true, start + Duration::from_secs(second));
        assert_eq!([800, 814, 815, 816].map(&mut at), [false, false, true, false]);
    }

    #[test]
    fn a_new_connection_means_that_the_screen_started_again() {
        let mut watch = Watch::default();
        let mut cable = |number: Option<&str>| {
            // The radio is silent in wired mode, which means nothing here.
            watch.turned_off(Moment { cable: number.map(Into::into), silent: true, ..Moment::default() })
        };
        assert_eq!(["5", "5", "6", "6"].map(|number| cable(Some(number))), [false, false, true, false]);
        assert_eq!([None, Some("7"), Some("7")].map(cable), [true, false, false]);
    }

    #[test]
    fn without_the_cable_silence_and_long_breaks_count() {
        let mut watch = Watch::default();
        let mut after = |silent, minutes| {
            let sleeps_after = Some(Duration::from_mins(5));
            watch.turned_off(Moment {
                cable: None,
                silent,
                unused: Duration::from_mins(minutes),
                sleeps_after,
            })
        };
        assert_eq!(
            [(false, 0), (true, 0), (true, 0), (false, 0)].map(|(s, m)| after(s, m)),
            [false, true, false, false]
        );
        assert_eq!(
            [(false, 4), (false, 5), (true, 6), (false, 0)].map(|(s, m)| after(s, m)),
            [false, true, false, false]
        );
        assert!(!watch.turned_off(Moment { unused: Duration::from_hours(9), ..Moment::default() }));
    }
}
