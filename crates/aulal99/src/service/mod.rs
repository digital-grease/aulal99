// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The background service: live data for the screen, and its buttons.

mod buttons;
pub mod config;
mod dim;
pub mod home;
mod live;
mod presence;
mod scenes;
mod silence;
mod sound;
mod start;
mod taps;
mod tray;
pub mod weather;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail, ensure};
use l99_link::{Cable, Keyboard, LinkError, Screen, screen_connection};
use l99_proto::change::{Change, Stats};
use l99_proto::music::{BANDS, Frame, Lights};
use l99_proto::resource::{FREE_PAGES, NUMPAD};
use l99_proto::screen::{BRIGHTNESS, HOME, PAGE};

use crate::edit;
use crate::layout::{Layout, Scenes};
use config::{Config, Music};
use dim::Dimmer;
use sound::{Bars, Sound};
pub use taps::is_installed as helper_is_installed;
use taps::{Tap, Taps};

const TICK: Duration = Duration::from_millis(250);
/// How often to look whether the screen is still there.
const SCREEN_CHECK: Duration = Duration::from_secs(1);
/// How long to leave the screen alone after a tap. Its serial port can lock up when it is
/// used while somebody touches the screen.
const TOUCHED: Duration = Duration::from_secs(1);
/// How long to leave a keyboard alone that did not answer.
const RETRY: Duration = Duration::from_secs(15);
/// How often the weather is sent again as if it had changed.
const NUDGE: Duration = Duration::from_secs(20);
/// How long every figure is refreshed after the screen may have started anew. That
/// has to outlast its start animation.
const FRESH: Duration = Duration::from_secs(30);
/// The same for the weather's icon at other times, where a change is easier to see.
const NUDGE_ALL: Duration = Duration::from_mins(5);
/// When the keyboard sleeps, unless its settings are known.
const SLEEPS_AFTER: Duration = Duration::from_mins(5);
/// Long enough for the keyboard to pass one update on before the next.
const NUDGE_GAP: Duration = Duration::from_millis(300);
/// How long the computer goes unused before wireless updates pause.
const AWAY: Duration = Duration::from_mins(1);
/// Time between two frames of music. AULA's driver manages twice as many over
/// the dongle, which would leave less room for keystrokes.
const FRAME: Duration = Duration::from_millis(25);
/// Empty frames at the end, a few in case the radio loses one.
const LAST_FRAMES: usize = 8;
/// How long music keeps the keyboard to itself before others get a turn.
const TURN: Duration = Duration::from_secs(1);
/// Give up after this many turns without an answer.
const SILENT_TURNS: usize = 3;
/// Each update makes the key lights blink during music, so send fewer of them.
const LIVE_DURING_MUSIC: Duration = Duration::from_secs(30);
/// The keyboard goes back to its usual lighting 5 seconds after the last frame.
/// An update before that lights up every row.
const AFTER_MUSIC: Duration = Duration::from_secs(6);
const WEATHER_AGE: Duration = Duration::from_mins(15);
const WEATHER_RETRY: Duration = Duration::from_mins(1);

/// Settings and results that the threads share.
#[derive(Default)]
struct Shared {
    config: Mutex<Config>,
    /// Our own page for the screen, if there is one.
    layout: Mutex<Option<Layout>>,
    taps: Taps,
    weather: Mutex<weather::Now>,
    /// The keyboard's battery level, and when it was read.
    battery: Mutex<Option<(u8, Instant)>>,
    /// The keyboard did not answer the last time.
    silent: AtomicBool,
    /// The screen has started anew, so it has forgotten all figures.
    screen_new: AtomicBool,
    /// Nobody is using the computer.
    away: Arc<AtomicBool>,
    /// What the buttons have switched in Home Assistant.
    orders: home::Orders,
    /// Until then, the keyboard is following music.
    music_until: Mutex<Option<Instant>>,
    /// Updates to send between two frames of music, which hides them best.
    queued: Mutex<VecDeque<Stats>>,
}

impl Shared {
    /// Notes the battery level if this keyboard has just told it.
    fn learn_battery(&self, keyboard: &Keyboard) {
        if let Some(percent) = keyboard.battery() {
            *lock(&self.battery) = Some((percent, Instant::now()));
        }
    }
}

impl Shared {
    /// Taps mean something else when the settings or the pages change.
    fn update_taps(&self) {
        let layout = lock(&self.layout).as_ref().map(|layout| (layout.signals, layout.scenes.is_some()));
        let (times, numpad) = {
            let config = lock(&self.config);
            (config.taps.clone(), config.buttons.keys().copied().collect())
        };
        let (signals, first) = layout.unzip();
        self.taps.update(times, signals, first.unwrap_or(false), numpad);
    }

    fn scenes(&self) -> Option<Scenes> {
        lock(&self.layout).as_ref()?.scenes.clone()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // The data is replaced as a whole, so it is usable even after a panic.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs until it is told to stop.
pub fn run() -> Result<()> {
    let (path, page) = (Config::path()?, Layout::path()?);
    let shared = Arc::new(Shared::default());
    *lock(&shared.config) = Config::load(&path)?;
    *lock(&shared.layout) = Layout::load(&page)?;
    shared.update_taps();
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }

    // Actions run on their own thread, so that a slow one cannot delay the next tap.
    let (send, taps) = mpsc::channel();
    let [for_taps, for_actions, for_weather, for_presence, for_music, for_tray] =
        std::array::from_fn(|_| Arc::clone(&shared));
    let helpers = [
        thread::spawn(move || for_taps.taps.listen(&send)),
        thread::spawn(move || perform_taps(&for_actions, &taps)),
        thread::spawn(move || watch_weather(&for_weather)),
        thread::spawn(move || watch_presence(&for_presence.away)),
        thread::spawn(move || follow_music(&for_music)),
        thread::spawn(move || tray::show(&for_tray)),
    ];
    say!("Running. Settings: {}", path.display());

    let mut live = LiveFeed::default();
    let mut screen = ScreenWatch { dimmer: Dimmer::new(noted_brightness()), ..ScreenWatch::default() };
    let modified = |path: &Path| path.metadata().and_then(|m| m.modified()).ok();
    let mut seen: [Option<SystemTime>; 2] = [modified(&path), modified(&page)];
    while !stop.load(Ordering::Relaxed) {
        let now = [modified(&path), modified(&page)];
        if now != seen {
            seen = now;
            match Config::load(&path).and_then(|config| Ok((config, Layout::load(&page)?))) {
                Ok((config, layout)) => {
                    (*lock(&shared.config), *lock(&shared.layout)) = (config, layout);
                    shared.update_taps();
                }
                Err(e) => eprintln!("Keeping the old settings: {e:#}"),
            }
        }
        // None of them ends by itself. Failing makes systemd start us again.
        ensure!(!helpers.iter().any(thread::JoinHandle::is_finished), "part of the service stopped");
        live.update(&shared);
        screen.update(&shared, live.silent);
        sleep(TICK);
    }
    if screen_connection().is_some() {
        screen.dimmer.undo(&mut Backlight(&screen.silence));
    }
    Ok(())
}

/// Helps a screen that stays dark after sleep. Also notices when the screen leaves our
/// own pages because it turned off.
#[derive(Default)]
struct ScreenWatch {
    silence: RefCell<silence::Silence>,
    starts: start::Starts,
    watch: start::Watch,
    due: Option<Instant>,
    stage: scenes::Stage,
    dimmer: Dimmer,
    /// Since when nobody uses the computer, and when the keyboard sleeps.
    unused: Option<(Instant, Option<Duration>)>,
}

impl ScreenWatch {
    fn update(&mut self, shared: &Shared, silent: bool) {
        // A tap is as good as input, but the desktop does not hear of it.
        let away =
            shared.away.load(Ordering::Relaxed) && shared.taps.last().is_none_or(|tap| tap.elapsed() >= AWAY);
        // Somebody who is back should not have to wait.
        let back = self.unused.is_some() && !away;
        if self.due.is_some_and(|due| Instant::now() < due) && !back {
            return;
        }
        if shared.taps.last().is_some_and(|tap| tap.elapsed() < TOUCHED) {
            return;
        }
        self.due = Some(Instant::now() + SCREEN_CHECK);
        let cable = screen_connection();
        let scenes = shared.scenes();
        let first = scenes.as_ref().map_or(HOME, |scenes| scenes.main);
        let slow = scenes.is_some();
        let opened = self.starts.look_now(cable.as_deref(), slow, Instant::now())
            && open_first_if_dark(&self.silence, first);
        self.unused = away.then(|| self.unused.unwrap_or_else(|| (Instant::now(), edit::sleeps_after())));
        let unused = self.unused.map_or(Duration::ZERO, |(since, _)| since.elapsed() + AWAY);
        let dim = lock(&shared.config).dim;
        self.dimmer.update(dim, unused, cable.is_some(), &mut Backlight(&self.silence));
        if lock(&shared.layout).is_none() {
            return;
        }
        if let Some(scenes) = scenes {
            self.play(&scenes, cable.is_some());
        }
        let now =
            start::Moment { cable, silent, unused, sleeps_after: self.unused.and_then(|(_, after)| after) };
        if self.watch.turned_off(now) || opened {
            shared.screen_new.store(true, Ordering::Relaxed);
            if shared.taps.at_first() {
                say!("The keyboard's screen started anew, so it shows its first page again");
            }
        }
        if let Some(asked) = shared.taps.is_unsure(Instant::now()) {
            ask_for_page(shared, &self.silence, asked);
        }
    }
}

/// Asks the screen something, unless it has just been silent.
fn ask<T>(
    silence: &RefCell<silence::Silence>,
    question: impl FnOnce(&mut Screen) -> Result<T, LinkError>,
) -> Result<T, LinkError> {
    let mut silence = silence.borrow_mut();
    if !silence.is_over(screen_connection(), Instant::now()) {
        return Err(LinkError::Silent);
    }
    let result = Screen::open().and_then(|mut screen| question(&mut screen));
    let answered = match &result {
        Ok(_) => true,
        Err(e) if e.is_silence() => false,
        // It is gone, or another program uses it.
        Err(_) => return result,
    };
    match silence.note(answered, Instant::now()) {
        Some(silence::News::LockedUp) => {
            let text = "The keyboard's screen no longer answers over the cable. Pull out the cable, \
                        switch the keyboard off and on, and plug it in again.";
            eprintln!("{text}");
            if let Err(e) = zbus::block_on(tray::notify("input-keyboard", text, -1)) {
                eprintln!("{e:#}");
            }
        }
        Some(silence::News::Back) => say!("The keyboard's screen answers again"),
        None => {}
    }
    result
}

/// The light of the real screen.
struct Backlight<'a>(&'a RefCell<silence::Silence>);

impl dim::Light for Backlight<'_> {
    fn get(&mut self) -> Option<u8> {
        let words = ask(self.0, |screen| screen.read(BRIGHTNESS, 1)).ok()?;
        u8::try_from(*words.first()?).ok()
    }

    fn set(&mut self, brightness: u8) -> bool {
        let result = ask(self.0, |screen| screen.set_brightness(brightness));
        result.inspect_err(|e| eprintln!("Cannot change the screen's brightness: {e}")).is_ok()
    }
}

/// Where the brightness from before is noted while the screen is dim.
fn noted_brightness() -> Option<PathBuf> {
    Some(edit::data_dir().ok()?.join("dimmed"))
}

impl ScreenWatch {
    /// Opens the scene for sleeping or for waking when it is time.
    fn play(&mut self, scenes: &Scenes, cable: bool) {
        let usual = self.unused.and_then(|(_, after)| after).unwrap_or(SLEEPS_AFTER);
        let moment = scenes::Moment {
            now: Instant::now(),
            away: self.unused.is_some(),
            unused: self.unused.map_or(Duration::ZERO, |(since, _)| since.elapsed() + AWAY),
            sleeps_after: scenes.minutes.map_or(usual, |minutes| Duration::from_mins(minutes.into())),
            cable,
        };
        let page = || ask(&self.silence, |screen| screen.read(PAGE, 1)).ok()?.first().copied();
        let Some(page) = self.stage.next(scenes, moment, page) else { return };
        match ask(&self.silence, |screen| screen.open_page(page)) {
            Ok(()) => say!("Opened page {page} of the keyboard's screen"),
            Err(e) => eprintln!("Cannot open page {page} of the keyboard's screen: {e}"),
        }
    }
}

/// Finds out whether one of our pages is open. Only possible over the cable.
fn ask_for_page(shared: &Shared, silence: &RefCell<silence::Silence>, asked: usize) {
    match ask(silence, Screen::page) {
        Ok(Some(page)) => {
            let page = usize::from(page);
            // With scenes, only the Numpad is AULA's.
            let ours = if shared.scenes().is_some() { page != NUMPAD } else { FREE_PAGES.contains(&page) };
            if shared.taps.learn(asked, ours) {
                say!("The screen shows {}", if ours { "one of our pages" } else { "one of AULA's pages" });
            }
        }
        Ok(None) | Err(LinkError::NotFound(_)) => {}
        Err(e) => eprintln!("Cannot tell which page the screen shows: {e}"),
    }
}

/// Returns whether the screen was dark and shows its first page now.
fn open_first_if_dark(silence: &RefCell<silence::Silence>, first: u8) -> bool {
    match ask(silence, |screen| screen.open_first_if_dark(first)) {
        Ok(true) => {
            say!("The keyboard's screen had stayed dark after its start. Opened its first page");
            true
        }
        // It is gone again, or in update mode.
        Ok(false) | Err(LinkError::NotFound(_)) => false,
        Err(e) => {
            eprintln!("Cannot tell whether the keyboard's screen has started: {e}");
            false
        }
    }
}

fn perform_taps(shared: &Shared, taps: &mpsc::Receiver<Tap>) {
    let mut second = Second::default();
    for tap in taps {
        let (task, twice, label) = match tap {
            Tap::Numpad(button) => (lock(&shared.config).buttons.get(&button).cloned(), false, None),
            Tap::Page(index) => lock(&shared.layout)
                .as_ref()
                .and_then(|layout| layout.buttons().nth(index))
                .map_or((None, false, None), |button| {
                    (button.action.clone(), button.twice, Some(button.label.clone()))
                }),
        };
        let Some(task) = task else {
            say!("{tap} has no action");
            continue;
        };
        if !second.is_enough(tap, twice, Instant::now()) {
            say!("{tap}: waiting for a second tap");
            let text = format!("Tap {} once more to do it.", label.unwrap_or_else(|| tap.to_string()));
            let time = i32::try_from(SECOND.as_millis()).unwrap_or(-1);
            if let Err(e) = zbus::block_on(tray::notify("input-touchpad", &text, time)) {
                eprintln!("{tap}: {e:#}");
            }
            continue;
        }
        say!("{tap}: {task}");
        let home = lock(&shared.config).home.clone();
        if let Err(e) = buttons::perform(&task, home.as_ref(), &shared.orders) {
            eprintln!("{tap}: {e:#}");
        }
    }
}

/// How long the second tap may take.
const SECOND: Duration = Duration::from_secs(4);
/// The finger of the first tap may still be there: one that bounces counts as two touches.
const FIRST: Duration = Duration::from_millis(250);

/// Lets some buttons act only when they are tapped twice, because a swipe can hit one.
#[derive(Default)]
struct Second(Option<(Tap, Instant)>);

impl Second {
    fn is_enough(&mut self, tap: Tap, twice: bool, now: Instant) -> bool {
        if !twice {
            self.0 = None;
            return true;
        }
        match self.0 {
            Some((first, at)) if first == tap && now < at + FIRST => false,
            Some((first, at)) if first == tap && now < at + SECOND => {
                self.0 = None;
                true
            }
            _ => {
                self.0 = Some((tap, now));
                false
            }
        }
    }
}

fn watch_weather(shared: &Shared) {
    let mut last: Option<(config::Weather, Instant)> = None;
    loop {
        let place = lock(&shared.config).weather.clone();
        match place {
            None => *lock(&shared.weather) = weather::Now::default(),
            Some(place) => {
                let fresh = last.as_ref().is_some_and(|(at, due)| *at == place && Instant::now() < *due);
                if !fresh {
                    let wait = match weather::now(&place) {
                        Ok(now) => {
                            let weather::Now { temperature, humidity, .. } = now;
                            say!("Weather in {}: {temperature} degrees, {humidity}%", place.place);
                            *lock(&shared.weather) = now;
                            WEATHER_AGE
                        }
                        Err(e) => {
                            eprintln!("Weather: {e:#}");
                            WEATHER_RETRY
                        }
                    };
                    last = Some((place, Instant::now() + wait));
                }
            }
        }
        sleep(Duration::from_secs(1));
    }
}

fn watch_presence(away: &Arc<AtomicBool>) {
    let mut reported = false;
    loop {
        let result = presence::watch(AWAY, away);
        // Without this information, keep the screen up to date.
        away.store(false, Ordering::Relaxed);
        if let Err(e) = result
            && !reported
        {
            eprintln!("Cannot tell when the computer is unused, so updates never pause: {e:#}");
            reported = true;
        }
        sleep(RETRY);
    }
}

/// Opens the keyboard, unless that would keep it awake for nobody.
fn reach(shared: &Shared) -> Result<Option<Keyboard>, LinkError> {
    // Every packet over the dongle restarts the keyboard's sleep timer.
    if !shared.away.load(Ordering::Relaxed) {
        return if in_music(shared) { Keyboard::find() } else { Keyboard::open() }.map(Some);
    }
    match Cable::open() {
        Err(LinkError::NotFound(_)) => Ok(None),
        cable => cable.map(|cable| Some(Keyboard::Cable(cable))),
    }
}

fn follow_music(shared: &Shared) {
    let mut problem = None;
    loop {
        let music = lock(&shared.config).followed();
        if let Some(music) = music {
            let result = listen_to_music(shared, music);
            let new = result.err().map(|e| format!("Music: {e:#}"));
            if new.is_some() && new != problem {
                eprintln!("{}", new.as_deref().unwrap_or_default());
            }
            if new.is_some() {
                sleep(RETRY);
            }
            problem = new;
        }
        sleep(TICK);
    }
}

/// Whether the keyboard is following music, or did a moment ago. Asking it
/// anything then disturbs the key lights.
fn in_music(shared: &Shared) -> bool {
    lock(&shared.music_until).is_some_and(|until| Instant::now() < until)
}

/// Listens until the settings change.
fn listen_to_music(shared: &Shared, music: Music) -> Result<()> {
    let sound = Sound::listen(None)?;
    let mut bars = Bars::new();
    while lock(&shared.config).followed() == Some(music) {
        ensure!(!sound.ended(), "pw-record stopped");
        if sound.playing()
            && let Some(keyboard) = reach(shared)?
        {
            show_music(shared, &sound, &mut bars, music.lights(), keyboard)?;
        }
        sleep(TICK);
    }
    Ok(())
}

/// Sends frames until the music ends, or something else needs attention.
fn show_music(
    shared: &Shared,
    sound: &Sound,
    bars: &mut Bars,
    lights: Lights,
    mut keyboard: Keyboard,
) -> Result<()> {
    let mut last = Instant::now();
    let mut updated = Instant::now();
    let (mut silent_turns, mut empty) = (0, 0);
    lock(&shared.queued).clear();
    loop {
        let mut answered = false;
        let turn = Instant::now();
        *lock(&shared.music_until) = Some(turn + TURN + AFTER_MUSIC);
        while turn.elapsed() < TURN {
            sleep(FRAME.saturating_sub(last.elapsed()));
            let levels = bars.update(&sound.samples(), last.elapsed());
            last = Instant::now();
            answered |= keyboard.play(&Frame { lights, levels })?;
            // Stop soon, because the keyboard waits a while by itself. If the
            // music goes on before that, nobody sees the difference.
            empty = if levels == [0; BANDS] { empty + 1 } else { 0 };
            if empty == LAST_FRAMES {
                return Ok(());
            }
            // Only while enough frames will follow to cover it up.
            if sound.playing()
                && updated.elapsed() > NUDGE_GAP
                && let Some(stats) = lock(&shared.queued).pop_front()
            {
                // A lost update does not matter, the next one comes soon.
                _ = keyboard.apply(&Change::Clock(edit::clock_now()?, Some(stats)));
                updated = Instant::now();
            }
        }
        let wireless = matches!(keyboard, Keyboard::Dongle(_));
        silent_turns = if answered { 0 } else { silent_turns + 1 };
        if silent_turns == SILENT_TURNS {
            ensure!(!wireless, LinkError::Asleep);
            bail!("the keyboard keeps refusing");
        }
        let changed = lock(&shared.config).followed().map(Music::lights) != Some(lights);
        let keep_awake = !wireless || !shared.away.load(Ordering::Relaxed);
        if changed || !keep_awake {
            // The keyboard shows the last frame for a while, so leave it empty.
            for _ in 0..LAST_FRAMES {
                sleep(FRAME);
                keyboard.play(&Frame { lights, levels: [0; BANDS] })?;
            }
            return Ok(());
        }
        drop(keyboard);
        // Whoever is waiting for the keyboard gets it now.
        sleep(FRAME);
        keyboard = Keyboard::find()?;
    }
}

/// Sends the clock and load to the screen at intervals.
#[derive(Default)]
struct LiveFeed {
    cpu: live::Cpu,
    gpu: live::Gpu,
    due: Option<Instant>,
    sent: Option<Instant>,
    nudge_due: Option<Instant>,
    nudge_all_due: Option<Instant>,
    /// Until then, the screen may lack some figures.
    fresh_until: Option<Instant>,
    /// The last problem, so that it is reported once and not every time.
    problem: Option<String>,
    /// The keyboard did not answer the last time.
    silent: bool,
    paused: bool,
}

impl LiveFeed {
    fn update(&mut self, shared: &Shared) {
        let settings = lock(&shared.config).live.clone();
        if !settings.enabled || self.due.is_some_and(|due| Instant::now() < due) {
            return;
        }
        if in_music(shared) {
            if self.sent.is_none_or(|sent| sent.elapsed() > LIVE_DURING_MUSIC) {
                *lock(&shared.queued) = self.measure(shared, Nudge::Numbers).into();
                self.sent = Some(Instant::now());
            }
            return;
        }
        let wait = match self.send(shared) {
            Ok(sent) => {
                self.silent &= !sent;
                shared.silent.store(self.silent, Ordering::Relaxed);
                if sent && self.problem.take().is_some() {
                    say!("The keyboard is back");
                }
                if sent == self.paused {
                    self.paused = !sent;
                    say!("{} wireless updates", if sent { "Resuming" } else { "Computer unused, pausing" });
                }
                Duration::from_secs(settings.seconds)
            }
            Err(e) => {
                let asleep = matches!(e.downcast_ref(), Some(LinkError::Asleep));
                self.silent |= asleep;
                shared.silent.store(self.silent, Ordering::Relaxed);
                let problem =
                    if asleep { "The keyboard is asleep or off".to_owned() } else { format!("{e:#}") };
                if self.problem.as_ref() != Some(&problem) {
                    eprintln!("{problem}. Trying again every {} seconds", RETRY.as_secs());
                    self.problem = Some(problem);
                }
                RETRY
            }
        };
        self.due = Some(Instant::now() + wait);
    }

    /// Returns whether there was a reason to send anything.
    fn send(&mut self, shared: &Shared) -> Result<bool> {
        let Some(keyboard) = reach(shared)? else { return Ok(false) };
        shared.learn_battery(&keyboard);
        let now = Instant::now();
        let due = |due: Option<Instant>| due.is_none_or(|due| now >= due);
        // The screen starts anew when the keyboard wakes up.
        let new = shared.screen_new.swap(false, Ordering::Relaxed);
        if new || self.paused || self.silent || self.sent.is_none() {
            self.fresh_until = Some(now + FRESH);
        }
        let nudge = if self.fresh_until.is_some_and(|until| now < until) || due(self.nudge_all_due) {
            Nudge::All
        } else if due(self.nudge_due) {
            Nudge::Numbers
        } else {
            Nudge::Nothing
        };
        for (index, stats) in self.measure(shared, nudge).into_iter().enumerate() {
            if index > 0 {
                sleep(NUDGE_GAP);
            }
            keyboard.apply(&Change::Clock(edit::clock_now()?, Some(stats)))?;
        }
        if nudge != Nudge::Nothing {
            self.nudge_due = Some(now + NUDGE);
        }
        if nudge == Nudge::All {
            self.nudge_all_due = Some(now + NUDGE_ALL);
        }
        self.sent = Some(Instant::now());
        Ok(true)
    }

    /// The figures to send now, one after the other.
    fn measure(&mut self, shared: &Shared, nudge: Nudge) -> Vec<Stats> {
        let weather = *lock(&shared.weather);
        let stats = Stats {
            cpu: self.cpu.load(),
            gpu: self.gpu.load(),
            temperature: weather.temperature,
            humidity: weather.humidity,
            condition: weather.condition,
        };
        // The screen starts with placeholders, and the keyboard passes on only what
        // changed since the last update. What stays the same would never replace its
        // placeholder, so change it briefly now and then.
        let known = weather != weather::Now::default();
        if nudge == Nudge::Nothing { vec![stats] } else { vec![nudged(stats, known, nudge), stats] }
    }
}

/// Which figures to change for a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nudge {
    Nothing,
    Numbers,
    /// The weather's icon too.
    All,
}

/// Slightly different figures. The weather stays as it is if it is not known.
fn nudged(stats: Stats, weather: bool, nudge: Nudge) -> Stats {
    let near = |value: u8| value.checked_sub(1).unwrap_or(1);
    let stats = Stats { cpu: near(stats.cpu), gpu: near(stats.gpu), ..stats };
    if !weather {
        return stats;
    }
    let condition = if nudge == Nudge::All { near(stats.condition) } else { stats.condition };
    Stats { temperature: near(stats.temperature), humidity: near(stats.humidity), condition, ..stats }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn some_buttons_need_two_taps() {
        let (start, mut second) = (Instant::now(), Second::default());
        let mut tap =
            |index, ms, twice| second.is_enough(Tap::Page(index), twice, start + Duration::from_millis(ms));
        assert!(tap(1, 0, false) && tap(1, 10, false));
        // The second one counts, unless it bounces, comes too late or is on another button.
        assert_eq!([tap(3, 100, true), tap(3, 200, true), tap(3, 900, true)], [false, false, true]);
        assert_eq!([tap(3, 1_200, true), tap(3, 5_300, true), tap(3, 6_000, true)], [false, false, true]);
        assert_eq!([tap(3, 7_000, true), tap(4, 8_000, true), tap(3, 9_000, true)], [false; 3]);
        assert!(tap(1, 9_500, false) && !tap(3, 10_000, true), "another one in between");
        assert_eq!([tap(3, 20_000, true), tap(3, 20_249, true)], [false, false], "a finger that bounces");
    }

    #[test]
    fn nudged_figures_always_differ_and_stay_in_range() {
        for (load, temperature, humidity, condition) in [(0, 0, 0, 0), (7, 62, 18, 3), (100, 99, 100, 5)] {
            let stats = Stats { cpu: load, gpu: load, temperature, humidity, condition };
            let all = nudged(stats, true, Nudge::All);
            for (near, value, most) in [
                (all.cpu, load, 100),
                (all.gpu, load, 100),
                (all.temperature, temperature, 99),
                (all.humidity, humidity, 100),
                (all.condition, condition, 5),
            ] {
                assert!(near != value && near <= most);
            }
            // The icon changes only when it has to, and unknown weather not at all.
            assert_eq!(nudged(stats, true, Nudge::Numbers), Stats { condition, ..all });
            let unknown = nudged(stats, false, Nudge::All);
            assert_eq!(unknown, Stats { cpu: all.cpu, gpu: all.gpu, ..stats });
        }
    }

    /// Plays a tone to an output that nobody can hear, and shows it on the keys.
    /// Create the output first:
    /// `pactl load-module module-null-sink sink_name=aulal99-test`
    #[test]
    #[ignore = "needs PipeWire, the output described above, and the keyboard"]
    fn the_keys_follow_the_sound_and_stop_soon_after_it() {
        let music = Music { enabled: true, ..Music::default() };
        let shared = Shared::default();
        lock(&shared.config).music = Some(music);
        let sound = Sound::listen(Some("aulal99-test")).unwrap();
        let mut player = std::process::Command::new("pw-play")
            .args(["--raw", "--format", "f32", "--channels", "1", "--target", "aulal99-test", "-"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = player.stdin.take().unwrap();
        let tone = thread::spawn(move || {
            // A square wave of 1000 Hz for 3 seconds.
            let wave: Vec<u8> =
                (0..48).flat_map(|i| if i < 24 { 0.2_f32 } else { -0.2 }.to_ne_bytes()).collect();
            for _ in 0..3000 {
                std::io::Write::write_all(&mut input, &wave).unwrap();
            }
            drop(input);
            player.wait().unwrap();
            Instant::now()
        });
        while !sound.playing() {
            sleep(TICK);
        }
        let start = Instant::now();
        show_music(&shared, &sound, &mut Bars::new(), music.lights(), Keyboard::open().unwrap()).unwrap();
        let (shown, ended) = (start.elapsed(), Instant::now());
        let extra = ended.saturating_duration_since(tone.join().unwrap());
        println!("shown for {shown:?}, stopped {extra:?} after the player");
        assert!(shown > Duration::from_secs(2) && extra < Duration::from_millis(1200));

        // While nobody is there, nothing more goes out over the dongle.
        shared.away.store(true, Ordering::Relaxed);
        assert!(in_music(&shared));
        assert!(!matches!(reach(&shared), Ok(Some(Keyboard::Dongle(_)))));
    }
}
