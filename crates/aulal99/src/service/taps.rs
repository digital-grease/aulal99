// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Taps on the screen's buttons, reported by the helper `aulal99-taps`.
//!
//! The screen can only send the keys of a numpad. The helper gets those from the
//! kernel, and no others, so nothing here can see what is typed. It works the same on
//! every desktop.
//!
//! Our own pages use the same keys as the screen's Numpad. To tell them apart, the
//! screen presses one more key on the way to our pages, and another one on the way back,
//! see [`Signals`]. A press can get lost while the keyboard changes its connection. So
//! after that, the screen itself is asked if the cable is in.

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use l99_link::is_wired;

use super::config::{Button, Times};
use super::{RETRY, lock};
use crate::layout::{KEYS, Signals};

/// Where the helper can be. It needs rights that it only has if root installed it.
const PLACES: [&str; 2] = ["/usr/local/bin/aulal99-taps", "/usr/bin/aulal99-taps"];
/// How often to see whether the helper is needed.
const AGAIN: Duration = Duration::from_secs(1);

/// USB HID usages of the Numpad's keys, in the order of the [`Button`]s.
const NUMPAD: [u8; 16] =
    [0x62, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x61, 0x63, 0x54, 0x55, 0x56, 0x57, 0x58];
/// The same for [`KEYS`], which the buttons on our pages send.
const PAGE: [u8; KEYS.len()] = [0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x61, 0x62, 0x63];

/// Something on the screen that was tapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// A key of the Numpad.
    Numpad(Button),
    /// A button on our own page, counting from 0.
    Page(usize),
}

impl std::fmt::Display for Tap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Numpad(button) => write!(f, "Button {button}"),
            Self::Page(index) => write!(f, "Page button {}", index + 1),
        }
    }
}

/// Whether the helper is installed.
pub fn is_installed() -> bool {
    program().is_some()
}

fn program() -> Option<&'static Path> {
    PLACES.map(Path::new).into_iter().find(|path| path.is_file())
}

/// What is on the screen, as far as taps are concerned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Shown {
    /// The signals of our own pages, if there are any.
    pages: Option<Signals>,
    /// The screen starts with one of them.
    first: bool,
    /// One of them is open.
    open: bool,
    /// The Numpad's keys that do something else than type.
    numpad: Vec<Button>,
}

impl Shown {
    /// The keys that the desktop should not get.
    fn taken(&self) -> Vec<u8> {
        if self.open {
            // Our pages do not have all of them. The others say that this is wrong.
            return (0x53..=0x63).collect();
        }
        let numpad = self.numpad.iter().map(|button| NUMPAD[button.index()]);
        self.pages.map(|signals| signals.open.usage()).into_iter().chain(numpad).collect()
    }

    /// What a press of this key means.
    fn tap(&mut self, usage: u8) -> Option<Tap> {
        if self.pages.is_some_and(|signals| signals.open.usage() == usage) {
            self.open = true;
            return None;
        }
        if !self.open {
            return Button::all().find(|button| NUMPAD[button.index()] == usage).map(Tap::Numpad);
        }
        let button = PAGE.iter().position(|key| *key == usage);
        // Our pages have no other key but the signal that they close. If it is another one,
        // that signal was lost, and this is the Numpad.
        self.open = button.is_some();
        button.map(Tap::Page)
    }
}

#[derive(Default)]
struct State {
    shown: Shown,
    /// Which page is open is not known yet.
    fresh: bool,
    times: Times,
    /// Where the running helper reads its commands.
    helper: Option<ChildStdin>,
    /// The keyboard is in wired mode.
    wired: bool,
    /// When to ask the screen which page is open.
    ask: Vec<Instant>,
    /// Counts the lines from the helper, to see whether an answer is still true.
    heard: usize,
    /// The last tap. The desktop does not hear of it.
    tapped: Option<Instant>,
}

impl State {
    /// Changes what is shown, and tells the helper.
    fn change<T>(&mut self, change: impl FnOnce(&mut Shown) -> T) -> T {
        let before = self.shown.clone();
        let result = change(&mut self.shown);
        if self.shown != before {
            if self.shown.open != before.open {
                remember(self.shown.open);
            }
            self.tell();
        }
        result
    }

    fn tell(&mut self) {
        let Some(helper) = &mut self.helper else { return };
        let Times { look_ms, settle_ms, .. } = self.times;
        let taken: Vec<_> = self.shown.taken().iter().map(|usage| format!("{usage:02x}")).collect();
        // Without Num Lock, the Numpad would not type digits.
        let num_lock = if self.shown.pages.is_some() && !self.shown.open { "num-lock\n" } else { "" };
        let commands = format!("look {look_ms}\nsettle {settle_ms}\ntake {}\n{num_lock}", taken.join(" "));
        // Fails only if the helper has just ended. The next one is told again.
        _ = helper.write_all(commands.as_bytes());
    }

    /// Handles a line from the helper.
    fn hear(&mut self, line: &str, now: Instant) -> Result<Option<Tap>> {
        self.heard += 1;
        if let Some((change @ ("connected" | "disconnected"), connection)) = line.split_once(' ') {
            self.ask = self.times.ask_ms.iter().map(|ms| now + Duration::from_millis(*ms)).collect();
            let wired = change == "connected";
            if connection == "cable" && std::mem::replace(&mut self.wired, wired) != wired {
                // The connection is chosen on one of AULA's pages.
                self.change(|shown| shown.open = shown.first);
            }
            // A signal that came before the helper was ready has reached the desktop. If it
            // was Num Lock, that has to be put right.
            self.tell();
            return Ok(None);
        }
        let usage = u8::from_str_radix(line, 16).with_context(|| format!("aulal99-taps said {line:?}"))?;
        self.tapped = Some(now);
        Ok(self.change(|shown| shown.tap(usage)))
    }
}

/// The taps, and what they mean at the moment.
pub struct Taps(Mutex<State>);

impl Default for Taps {
    fn default() -> Self {
        // The screen does not notice when this service starts again.
        let noted = note().and_then(|note| fs::read_to_string(note).ok());
        let shown = Shown { open: noted.as_deref() == Some(OPEN), ..Shown::default() };
        Self(Mutex::new(State { shown, fresh: noted.is_none(), ..State::default() }))
    }
}

impl Taps {
    /// Takes over the settings: the signals of our own pages, if there are any, whether the
    /// screen starts with one of them, and the keys of the Numpad that have an action.
    pub fn update(&self, times: Times, pages: Option<Signals>, first: bool, numpad: Vec<Button>) {
        let mut state = lock(&self.0);
        if state.times != times {
            state.times = times;
            state.tell();
        }
        let fresh = std::mem::take(&mut state.fresh) || state.shown.first != first;
        state.change(|shown| {
            let open = if fresh { first } else { shown.open };
            *shown = Shown { pages, first, open: open && pages.is_some(), numpad };
        });
    }

    /// The screen went back to its first page by itself. Returns whether that makes a
    /// difference.
    pub fn at_first(&self) -> bool {
        lock(&self.0).change(|shown| std::mem::replace(&mut shown.open, shown.first) != shown.first)
    }

    /// When something was last tapped.
    pub fn last(&self) -> Option<Instant> {
        lock(&self.0).tapped
    }

    /// Whether it is time to ask the screen for its page. What this returns goes to
    /// [`Taps::learn`], together with the answer.
    pub fn is_unsure(&self, now: Instant) -> Option<usize> {
        let mut state = lock(&self.0);
        let before = state.ask.len();
        state.ask.retain(|time| *time > now);
        (state.ask.len() < before && state.shown.pages.is_some()).then_some(state.heard)
    }

    /// Takes over what the screen said, unless something was tapped meanwhile. Returns
    /// whether it was a surprise.
    pub fn learn(&self, asked: usize, open: bool) -> bool {
        let mut state = lock(&self.0);
        state.heard == asked && state.change(|shown| std::mem::replace(&mut shown.open, open)) != open
    }

    /// Passes taps on for as long as the service runs.
    pub fn listen(&self, taps: &mpsc::Sender<Tap>) {
        let mut problem = None;
        loop {
            // Nobody needs the helper before there are buttons.
            if lock(&self.0).shown.taken().is_empty() {
                sleep(AGAIN);
                continue;
            }
            let new = self.run(taps).err().map(|e| format!("Screen buttons are not available: {e:#}"));
            if new.is_some() && new != problem {
                eprintln!("{}", new.as_deref().unwrap_or_default());
            }
            sleep(if new.is_some() { RETRY } else { AGAIN });
            problem = new;
        }
    }

    /// Runs the helper until it ends.
    fn run(&self, taps: &mpsc::Sender<Tap>) -> Result<()> {
        let program = program().context("aulal99-taps is not installed, see Set up in the README")?;
        let mut helper = Command::new(program).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let output = helper.stdout.take().context("no output")?;
        {
            let mut state = lock(&self.0);
            state.wired = is_wired();
            state.helper = helper.stdin.take();
            state.tell();
        }
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let tap = lock(&self.0).hear(&line, Instant::now())?;
            if let Some(tap) = tap {
                // Fails only while the whole service is stopping.
                _ = taps.send(tap);
            }
        }
        lock(&self.0).helper = None;
        let status = helper.wait()?;
        ensure!(status.success(), "aulal99-taps failed: {status}");
        Ok(())
    }
}

/// What the file below says while one of our pages is open, and while none is.
const OPEN: &str = "open\n";
const CLOSED: &str = "closed\n";

/// A file that remembers whether one of our pages is open. It goes away with the session.
fn note() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?).join("aulal99-page-is-open"))
}

fn remember(open: bool) {
    // The tests must not leave anything behind for the real service.
    if !cfg!(test)
        && let Some(note) = note()
    {
        // Matters only if the service starts again meanwhile.
        _ = fs::write(note, if open { OPEN } else { CLOSED });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const IN: u8 = 0x53;
    const OUT: u8 = 0x57;

    fn button(name: &str) -> Button {
        name.parse().unwrap()
    }

    #[test]
    fn the_numpad_types_unless_a_key_has_an_action() {
        let mut shown = Shown::default();
        assert_eq!(shown.taken(), [0; 0]);
        shown.numpad = vec![button("7"), button("+")];
        assert_eq!(shown.taken(), [0x5F, 0x57]);
        assert_eq!(shown.tap(0x5F), Some(Tap::Numpad(button("7"))));
        // Without pages of our own, the signals are ordinary keys.
        assert_eq!((shown.tap(OUT), shown.open), (Some(Tap::Numpad(button("+"))), false));
    }

    #[test]
    fn the_signals_tell_our_pages_from_the_numpad() {
        let mut shown =
            Shown { pages: Some(Signals::default()), numpad: vec![button("1")], ..Shown::default() };
        assert_eq!(shown.taken(), [IN, 0x59]);
        assert_eq!(shown.tap(0x59), Some(Tap::Numpad(button("1"))));
        // It also comes on the way from our second page to the first.
        assert_eq!([shown.tap(IN), shown.tap(IN)], [None, None]);
        assert_eq!(shown.taken().len(), 17);
        let taps = [0x59, 0x61, 0x62, 0x63].map(|usage| shown.tap(usage));
        assert_eq!(taps, [0, 8, 9, 10].map(|index| Some(Tap::Page(index))));
        assert_eq!(shown.tap(OUT), None);
        assert_eq!(shown.taken(), [IN, 0x59]);
    }

    #[test]
    fn a_lost_signal_has_no_lasting_effect() {
        let mut shown = Shown { pages: Some(Signals::default()), ..Shown::default() };
        // The way in was lost. After the way back and in again, all is well.
        assert_eq!(shown.tap(0x59), Some(Tap::Numpad(button("1"))));
        shown.tap(OUT);
        shown.tap(IN);
        assert_eq!(shown.tap(0x59), Some(Tap::Page(0)));
        // The way back was lost. A key that our pages do not have says so.
        assert_eq!(shown.tap(0x58), None);
        assert_eq!(shown.taken(), [IN]);
        // And so do the next way in and back.
        shown.tap(IN);
        shown.tap(IN);
        shown.tap(OUT);
        assert!(!shown.open);
    }

    #[test]
    fn the_screen_is_asked_after_a_change_of_the_connection() {
        let taps = Taps(Mutex::default());
        let times = Times { ask_ms: vec![2000, 6000], ..Times::default() };
        taps.update(times, Some(Signals::default()), false, vec![]);
        let start = Instant::now();
        let hear = |line: &str| lock(&taps.0).hear(line, start).unwrap();
        let at = |ms| taps.is_unsure(start + Duration::from_millis(ms));
        let is_open = || lock(&taps.0).shown.open;
        assert_eq!(at(9000), None);
        hear("connected dongle");
        assert_eq!([1999, 2000, 2001, 6000, 9000].map(at), [None, Some(1), None, Some(1), None]);
        // Wired mode is chosen on one of AULA's pages, whatever came before.
        hear("53");
        assert!(is_open());
        hear("connected cable");
        assert!(!is_open());
        // The signal is lost, but the screen knows.
        let asked = at(2000).unwrap();
        assert!(taps.learn(asked, true) && is_open());
        assert!(!taps.learn(asked, true), "nothing new");
        // Something was tapped before the answer came.
        let asked = at(6000).unwrap();
        hear("57");
        assert!(!taps.learn(asked, true) && !is_open());
        // The dongle comes back with the same page, such as after the computer has slept.
        hear("53");
        hear("disconnected dongle");
        hear("connected dongle");
        assert!(is_open());
        hear("disconnected cable");
        assert!(!is_open());
        assert!(lock(&taps.0).hear("x", start).is_err());
    }

    #[test]
    fn our_pages_can_be_the_usual_ones() {
        let taps = Taps(Mutex::new(State { fresh: true, ..State::default() }));
        let update = |first| taps.update(Times::default(), Some(Signals::default()), first, vec![]);
        let hear = |line: &str| lock(&taps.0).hear(line, Instant::now()).unwrap();
        let is_open = || lock(&taps.0).shown.open;
        update(true);
        assert!(hear("connected dongle").is_none() && taps.last().is_none());
        assert_eq!(hear("59"), Some(Tap::Page(0)));
        assert!(taps.last().is_some());
        // The Numpad opens, and stays open when the settings change.
        hear("57");
        update(true);
        assert!(!is_open());
        // After a start and in another mode, the first page is there again.
        assert!(taps.at_first() && is_open() && !taps.at_first());
        hear("57");
        hear("connected cable");
        assert!(is_open());
        // Other pages were installed.
        update(false);
        assert!(!is_open() && !taps.at_first());
    }

    #[test]
    fn every_key_of_the_numpad_is_there_once() {
        assert_eq!(NUMPAD.into_iter().collect::<BTreeSet<_>>(), (0x54..=0x63).collect::<BTreeSet<_>>());
        assert_eq!(NUMPAD.len(), Button::all().count());
        assert_eq!(["1", "9", "0", "."].map(|name| NUMPAD[button(name).index()]), [0x59, 0x61, 0x62, 0x63]);
        assert_eq!(["/", "*", "-", "+"].map(|name| NUMPAD[button(name).index()]), [0x54, 0x55, 0x56, 0x57]);
        assert_eq!([PAGE[0], PAGE[8], PAGE[9], PAGE[10]], [0x59, 0x61, 0x62, 0x63]);
    }

    #[test]
    fn the_helper_is_told_what_to_take() {
        let told = |shown: Shown| {
            let mut cat = Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            State { shown, helper: cat.stdin.take(), ..State::default() }.tell();
            String::from_utf8(cat.wait_with_output().unwrap().stdout).unwrap()
        };
        let times = "look 500\nsettle 700\n";
        let home = Shown { pages: Some(Signals::default()), numpad: vec![button("0")], ..Shown::default() };
        assert_eq!(told(home.clone()), format!("{times}take 53 62\nnum-lock\n"));
        assert!(told(Shown { open: true, ..home.clone() }).ends_with(" 62 63\n"));
        // Without pages of our own, Num Lock is none of our business.
        assert_eq!(told(Shown { pages: None, ..home }), format!("{times}take 62\n"));
    }
}
