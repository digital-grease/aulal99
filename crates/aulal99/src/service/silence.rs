// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Notices when the touchscreen no longer answers over the cable.
//!
//! Its serial port can lock up, and only starting the keyboard anew helps then. Asking
//! again and again does not, and keeps the USB controller busy. So each wait is longer
//! than the last one, and somebody has to hear of it.

use std::time::{Duration, Instant};

const SHORTEST: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_mins(1);
/// A screen that is busy or has just started answers sooner than this.
const TOO_LONG: Duration = Duration::from_secs(30);

/// What the last answer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// The screen has been silent for too long. This comes once for each connection.
    LockedUp,
    /// It answers again after that.
    Back,
}

#[derive(Default)]
pub struct Silence {
    /// The screen's connection over the cable. A new one starts from the beginning.
    cable: Option<String>,
    since: Option<Instant>,
    wait: Duration,
    until: Option<Instant>,
    told: bool,
}

impl Silence {
    /// Whether the screen may be asked something now.
    pub fn is_over(&mut self, cable: Option<String>, now: Instant) -> bool {
        if self.cable != cable {
            *self = Self { cable, ..Self::default() };
        }
        self.until.is_none_or(|until| now >= until)
    }

    /// Notes whether the screen has answered.
    pub fn note(&mut self, answered: bool, now: Instant) -> Option<News> {
        if answered {
            let told = self.told;
            *self = Self { cable: self.cable.take(), ..Self::default() };
            return told.then_some(News::Back);
        }
        let since = *self.since.get_or_insert(now);
        self.wait = (self.wait * 2).clamp(SHORTEST, LONGEST);
        self.until = Some(now + self.wait);
        let locked_up = now >= since + TOO_LONG && !self.told;
        self.told |= locked_up;
        locked_up.then_some(News::LockedUp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks a screen every second. Returns when it was asked, and what there was to tell.
    fn ask(
        silence: &mut Silence,
        start: Instant,
        seconds: std::ops::Range<u64>,
        answers: bool,
    ) -> (Vec<u64>, Vec<(u64, News)>) {
        let (mut asked, mut news) = (Vec::new(), Vec::new());
        for second in seconds {
            let now = start + Duration::from_secs(second);
            if silence.is_over(Some("6".into()), now) {
                asked.push(second);
                news.extend(silence.note(answers, now).map(|new| (second, new)));
            }
        }
        (asked, news)
    }

    #[test]
    fn a_silent_screen_is_asked_less_and_less_and_reported_once() {
        let (mut silence, start) = (Silence::default(), Instant::now());
        let (asked, news) = ask(&mut silence, start, 0..300, false);
        assert_eq!(asked, [0, 2, 6, 14, 30, 62, 122, 182, 242]);
        assert_eq!(news, [(30, News::LockedUp)]);
        let (asked, news) = ask(&mut silence, start, 300..304, true);
        assert_eq!((asked, news), (vec![302, 303], vec![(302, News::Back)]));
    }

    #[test]
    fn a_short_silence_is_nothing_to_report() {
        let (mut silence, start) = (Silence::default(), Instant::now());
        assert_eq!(ask(&mut silence, start, 0..10, false).0, [0, 2, 6]);
        assert_eq!(ask(&mut silence, start, 14..16, true), (vec![14, 15], vec![]));
        // The next one starts from the beginning.
        assert_eq!(
            ask(&mut silence, start, 20..60, false),
            (vec![20, 22, 26, 34, 50], vec![(50, News::LockedUp)])
        );
    }

    #[test]
    fn a_new_connection_is_asked_at_once() {
        let (mut silence, now) = (Silence::default(), Instant::now());
        assert!(silence.is_over(Some("6".into()), now));
        assert_eq!(silence.note(false, now), None);
        assert!(!silence.is_over(Some("6".into()), now));
        assert!(silence.is_over(Some("7".into()), now));
    }
}
