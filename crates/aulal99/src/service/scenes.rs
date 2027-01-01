// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Scenes for when the keyboard goes to sleep, and when it is used again.
//!
//! In wired mode the keyboard never sleeps while the computer is on. So this goes by the
//! time that nobody has used the computer, and opens the pages over the cable. Without
//! the cable, only the keyboard itself could do that.

use std::time::{Duration, Instant};

use crate::layout::Scenes;

/// How long to look for the screen after somebody is back. It starts again if the
/// keyboard had slept.
const RETURN: Duration = Duration::from_secs(20);
/// The page with the start animation, and the one before it.
const STARTING: [u16; 2] = [0, 29];

/// Decides which page to open.
#[derive(Default)]
pub struct Stage {
    /// Nobody has used the computer for a while.
    away: bool,
    /// The sleeping scene had its turn.
    played: bool,
    /// The screen went off meanwhile.
    off: bool,
    /// Somebody is back. Until then, see whether the screen still sleeps.
    returning: Option<Instant>,
}

/// What is known at some moment.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    pub now: Instant,
    /// Nobody has used the computer for a while, and for how long.
    pub away: bool,
    pub unused: Duration,
    /// How long that has to be before the keyboard would sleep.
    pub sleeps_after: Duration,
    /// The screen can be reached over the cable.
    pub cable: bool,
}

impl Stage {
    /// Returns the page to open now, if any. `page` asks the screen for the one that is
    /// open. That happens only when the answer matters.
    pub fn next(
        &mut self,
        scenes: &Scenes,
        moment: Moment,
        page: impl FnOnce() -> Option<u16>,
    ) -> Option<u8> {
        let Moment { now, away, unused, sleeps_after, cable } = moment;
        let asleep = |page| scenes.asleep.iter().any(|number| u16::from(*number) == page);
        if std::mem::replace(&mut self.away, away) && !away {
            self.returning = Some(now + RETURN);
            self.played = false;
        }
        if away {
            self.returning = None;
            self.off |= !cable;
            if self.played || !cable || unused < sleeps_after {
                return None;
            }
            let page = page()?;
            self.played = true;
            return (!asleep(page) && !STARTING.contains(&page)).then_some(scenes.sleep);
        }
        if !cable || self.returning.is_none() {
            return None;
        }
        self.returning = self.returning.filter(|until| now < *until);
        let page = page()?;
        if page == STARTING[1] {
            // Its own start comes first.
            return None;
        }
        let was_off = std::mem::take(&mut self.off);
        self.returning = None;
        (asleep(page) || was_off && page == STARTING[0]).then_some(scenes.wake)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenes() -> Scenes {
        Scenes { file: "x".into(), main: 19, sleep: 25, asleep: vec![25, 28], wake: 26, minutes: None }
    }

    /// The second, minutes unused, cable, the page on the screen, and what should be opened.
    type Step = (u64, u64, bool, Option<u16>, Option<u8>);

    fn play(story: &[Step]) {
        let (mut stage, start) = (Stage::default(), Instant::now());
        for (second, minutes, cable, page, expected) in story {
            let moment = Moment {
                now: start + Duration::from_secs(*second),
                away: *minutes > 0,
                unused: Duration::from_mins(*minutes),
                sleeps_after: Duration::from_mins(5),
                cable: *cable,
            };
            assert_eq!(stage.next(&scenes(), moment, || *page), *expected, "at {second} s");
        }
    }

    #[test]
    fn a_scene_comes_once_and_ends_when_somebody_is_back() {
        play(&[
            (0, 0, true, Some(19), None),
            (60, 1, true, Some(19), None),
            (300, 5, true, Some(19), Some(25)),
            (301, 5, true, Some(25), None),
            (900, 15, true, Some(28), None),
            (901, 0, true, Some(28), Some(26)),
            (902, 0, true, Some(26), None),
            // And again the next time.
            (1300, 5, true, Some(1), Some(25)),
        ]);
    }

    #[test]
    fn a_silent_screen_is_asked_again() {
        play(&[
            (300, 5, true, None, None),
            (301, 5, true, Some(19), Some(25)),
            (400, 0, true, None, None),
            (401, 0, true, Some(28), Some(26)),
        ]);
    }

    #[test]
    fn a_scene_that_was_opened_by_hand_ends_too() {
        // Before it was time, and after somebody touched the screen.
        play(&[(60, 1, true, Some(28), None), (90, 0, true, Some(28), Some(26))]);
        play(&[
            (300, 5, true, Some(28), None),
            (301, 0, true, Some(19), None),
            (302, 0, true, Some(28), None),
        ]);
    }

    #[test]
    fn a_screen_that_was_off_wakes_with_the_scene_instead_of_its_start() {
        play(&[
            (300, 5, true, Some(19), Some(25)),
            (360, 6, false, None, None),
            (900, 0, false, None, None),
            (902, 0, true, Some(29), None),
            (903, 0, true, Some(0), Some(26)),
            (904, 0, true, Some(26), None),
        ]);
        // It was on all the time, so this is a real start.
        play(&[(100, 1, true, Some(19), None), (200, 0, true, Some(0), None)]);
    }

    #[test]
    fn without_the_cable_nothing_happens() {
        play(&[
            (300, 5, false, Some(19), None),
            (400, 0, false, Some(19), None),
            // One last look, because the screen still sleeps.
            (430, 0, true, Some(28), Some(26)),
            (431, 0, true, Some(28), None),
        ]);
        play(&[(300, 5, true, Some(0), None), (301, 5, true, Some(19), None)]);
    }
}
