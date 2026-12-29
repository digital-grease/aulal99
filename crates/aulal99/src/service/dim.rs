// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Dims the keyboard's screen while nobody uses the computer, which spares its backlight.
//!
//! The brightness from before always has to come back. So it is also kept in a file while
//! the screen is dim, in case the service is cut off.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use super::config::Dim;

/// The keyboard can make the screen bright again when somebody touches it, and the computer
/// does not hear of that. So look now and then, but not often: the screen's serial port can
/// lock up.
const LOOK_AGAIN: Duration = Duration::from_mins(1);

/// The screen's light.
pub trait Light {
    /// From 0 to 63. Nothing if the screen does not answer.
    fn get(&mut self) -> Option<u8>;
    /// Whether it worked.
    fn set(&mut self, brightness: u8) -> bool;
}

/// The brightness from before, and the one that was set instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dimmed {
    before: u8,
    to: u8,
}

pub struct Dimmer {
    dimmed: Option<Dimmed>,
    /// There is nothing to do for a while, or until somebody is back or the screen was away.
    /// This is how long the computer had not been used then.
    settled: Option<Duration>,
    /// Somebody has touched the screen meanwhile.
    touched: bool,
    file: Option<PathBuf>,
}

impl Default for Dimmer {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Dimmer {
    /// Goes on where the last run stopped, if the screen was dim then.
    pub fn new(file: Option<PathBuf>) -> Self {
        let kept = file.as_ref().and_then(|file| fs::read_to_string(file).ok());
        let dimmed = kept.and_then(|text| {
            let (before, to) = text.trim().split_once(' ')?;
            Some(Dimmed { before: before.parse().ok()?, to: to.parse().ok()? })
        });
        Self { dimmed, settled: None, touched: false, file }
    }

    /// Dims the screen when it is time, and undoes that. Asks the screen only when the
    /// answer matters. Without the cable, it cannot be reached.
    pub fn update(&mut self, dim: Option<Dim>, unused: Duration, cable: bool, light: &mut impl Light) {
        if !cable {
            self.settled = None;
            return;
        }
        let Some(to) = dim.filter(|dim| unused >= dim.after()).map(|dim| dim.brightness) else {
            self.settled = None;
            self.undo(light);
            return;
        };
        if self.settled.is_some_and(|last| unused < last + LOOK_AGAIN) {
            return;
        }
        let Some(now) = light.get() else { return };
        // Whoever touched it gets some time to look at it.
        let looked_before = self.settled.replace(unused).is_some();
        if looked_before && now > to && !self.touched {
            self.touched = true;
            return;
        }
        self.touched = false;
        // It may have been darker before, or the screen comes back and is still dim.
        if now > to {
            let last = self.dimmed;
            self.keep(Some(Dimmed { before: now, to }));
            if !light.set(to) {
                self.keep(last);
                self.settled = None;
                return;
            }
            say!("Dimmed the keyboard's screen from {now} to {to}");
        }
    }

    /// Brings the brightness back, unless somebody has changed it meanwhile.
    pub fn undo(&mut self, light: &mut impl Light) {
        let Some(Dimmed { before, to }) = self.dimmed else { return };
        let Some(now) = light.get() else { return };
        if now == to {
            if !light.set(before) {
                return;
            }
            say!("The keyboard's screen is as bright as before");
        }
        self.keep(None);
    }

    fn keep(&mut self, dimmed: Option<Dimmed>) {
        self.dimmed = dimmed;
        let Some(file) = &self.file else { return };
        let result = match dimmed {
            Some(Dimmed { before, to }) => file
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(file, format!("{before} {to}\n"))),
            None => fs::remove_file(file),
        };
        if let Err(e) = result {
            eprintln!("Cannot note the brightness in {}: {e}", file.display());
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A screen that can be silent, and counts what it is told.
    struct Fake {
        brightness: u8,
        silent: bool,
        asked: usize,
        set: Vec<u8>,
    }

    impl Light for Fake {
        fn get(&mut self) -> Option<u8> {
            self.asked += 1;
            (!self.silent).then_some(self.brightness)
        }

        fn set(&mut self, brightness: u8) -> bool {
            if !self.silent {
                self.brightness = brightness;
                self.set.push(brightness);
            }
            !self.silent
        }
    }

    const DIM: Option<Dim> = Some(Dim { minutes: 1, brightness: 6 });

    fn fake(brightness: u8) -> Fake {
        Fake { brightness, silent: false, asked: 0, set: Vec::new() }
    }

    fn after(dimmer: &mut Dimmer, screen: &mut Fake, seconds: u64) -> u8 {
        dimmer.update(DIM, Duration::from_secs(seconds), true, screen);
        screen.brightness
    }

    #[test]
    fn it_is_dim_while_nobody_is_there() {
        let (mut dimmer, mut screen) = (Dimmer::new(None), fake(63));
        for (seconds, brightness) in
            [(0, 63), (59, 63), (60, 6), (61, 6), (119, 6), (0, 63), (1, 63), (60, 6), (0, 63)]
        {
            assert_eq!(after(&mut dimmer, &mut screen, seconds), brightness, "after {seconds} s");
        }
        assert_eq!(screen.set, [6, 63, 6, 63]);
        assert_eq!(screen.asked, 4, "only when the answer matters");
    }

    #[test]
    fn a_change_by_hand_stays() {
        let (mut dimmer, mut screen) = (Dimmer::new(None), fake(50));
        after(&mut dimmer, &mut screen, 60);
        screen.brightness = 30;
        assert_eq!(after(&mut dimmer, &mut screen, 0), 30);
        assert_eq!((after(&mut dimmer, &mut screen, 60), after(&mut dimmer, &mut screen, 0)), (6, 30));
        // It never gets brighter.
        screen.brightness = 4;
        assert_eq!((after(&mut dimmer, &mut screen, 60), after(&mut dimmer, &mut screen, 0)), (4, 4));
    }

    #[test]
    fn a_touch_makes_it_bright_for_a_while() {
        let (mut dimmer, mut screen) = (Dimmer::new(None), fake(63));
        after(&mut dimmer, &mut screen, 60);
        screen.brightness = 63;
        for (seconds, brightness) in [(119, 63), (120, 63), (179, 63), (180, 6), (240, 6), (300, 6)] {
            assert_eq!(after(&mut dimmer, &mut screen, seconds), brightness, "after {seconds} s");
        }
        assert_eq!(screen.asked, 5, "once a minute");
        // Darker is fine, and every touch gets its time.
        screen.brightness = 40;
        assert_eq!([360, 420, 421].map(|seconds| after(&mut dimmer, &mut screen, seconds)), [40, 6, 6]);
        assert_eq!(after(&mut dimmer, &mut screen, 0), 40);
    }

    #[test]
    fn a_silent_screen_is_tried_again() {
        let (mut dimmer, mut screen) = (Dimmer::new(None), fake(63));
        screen.silent = true;
        assert_eq!(after(&mut dimmer, &mut screen, 60), 63);
        screen.silent = false;
        assert_eq!(after(&mut dimmer, &mut screen, 61), 6);
        screen.silent = true;
        assert_eq!(after(&mut dimmer, &mut screen, 0), 6);
        screen.silent = false;
        assert_eq!(after(&mut dimmer, &mut screen, 1), 63);
    }

    #[test]
    fn the_cable_can_come_and_go() {
        let (mut dimmer, mut screen) = (Dimmer::new(None), fake(63));
        after(&mut dimmer, &mut screen, 60);
        // Still dim when it comes back, and then after a restart at full brightness.
        dimmer.update(DIM, Duration::from_secs(70), false, &mut screen);
        assert_eq!(after(&mut dimmer, &mut screen, 80), 6);
        dimmer.update(DIM, Duration::from_secs(90), false, &mut screen);
        screen.brightness = 63;
        assert_eq!(after(&mut dimmer, &mut screen, 100), 6);
        dimmer.update(DIM, Duration::ZERO, false, &mut screen);
        assert_eq!(screen.brightness, 6, "it cannot be reached");
        assert_eq!(after(&mut dimmer, &mut screen, 5), 63);
    }

    #[test]
    fn it_comes_back_after_the_service_was_cut_off() {
        let folder = std::env::temp_dir().join(format!("aulal99-dim-{}", std::process::id()));
        let file = folder.join("dimmed");
        let mut screen = fake(41);
        after(&mut Dimmer::new(Some(file.clone())), &mut screen, 60);
        assert_eq!((screen.brightness, fs::read_to_string(&file).unwrap().as_str()), (6, "41 6\n"));
        let mut next = Dimmer::new(Some(file.clone()));
        assert_eq!(after(&mut next, &mut screen, 0), 41);
        assert!(!file.exists());
        // Switched off in the settings, and when the service ends.
        after(&mut next, &mut screen, 60);
        next.update(None, Duration::from_secs(70), true, &mut screen);
        assert_eq!(screen.brightness, 41);
        after(&mut next, &mut screen, 80);
        next.undo(&mut screen);
        assert_eq!((screen.brightness, file.exists()), (41, false));
        fs::write(&file, "nonsense").unwrap();
        assert!(Dimmer::new(Some(file)).dimmed.is_none());
        fs::remove_dir_all(folder).unwrap();
    }
}
