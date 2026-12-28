// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The background service: live data for the screen, and its buttons.

mod buttons;
pub mod config;
mod live;
mod presence;
mod sound;
mod start;
mod taps;
mod tray;
pub mod weather;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail, ensure};
use l99_link::{Cable, Keyboard, LinkError, Screen, screen_connection};
use l99_proto::change::{Change, Stats};
use l99_proto::music::{BANDS, Frame, Lights};
use l99_proto::resource::FREE_PAGES;

use crate::edit;
use crate::layout::Layout;
use config::{Config, Music};
use sound::{Bars, Sound};
pub use taps::is_installed as helper_is_installed;
use taps::{Tap, Taps};

const TICK: Duration = Duration::from_millis(250);
/// How often to look whether the screen is still there.
const SCREEN_CHECK: Duration = Duration::from_secs(1);
/// How long to leave a keyboard alone that did not answer.
const RETRY: Duration = Duration::from_secs(15);
/// How often the weather is sent again as if it had changed.
const NUDGE: Duration = Duration::from_secs(20);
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
    /// Nobody is using the computer.
    away: Arc<AtomicBool>,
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
        let signals = lock(&self.layout).as_ref().map(|layout| layout.signals);
        let (times, numpad) = {
            let config = lock(&self.config);
            (config.taps.clone(), config.buttons.keys().copied().collect())
        };
        self.taps.update(times, signals, numpad);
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
    let mut screen = ScreenWatch::default();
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
    Ok(())
}

/// Helps a screen that stays dark after sleep. Also notices when the screen leaves our
/// own pages because it turned off.
#[derive(Default)]
struct ScreenWatch {
    starts: start::Starts,
    watch: start::Watch,
    due: Option<Instant>,
    /// Since when nobody uses the computer, and when the keyboard sleeps.
    unused: Option<(Instant, Option<Duration>)>,
}

impl ScreenWatch {
    fn update(&mut self, shared: &Shared, silent: bool) {
        if self.due.is_some_and(|due| Instant::now() < due) {
            return;
        }
        self.due = Some(Instant::now() + SCREEN_CHECK);
        let cable = screen_connection();
        let opened_home = self.starts.look_now(cable.as_deref(), Instant::now()) && open_home_if_dark();
        if lock(&shared.layout).is_none() {
            return;
        }
        self.unused = if shared.away.load(Ordering::Relaxed) {
            self.unused.or_else(|| Some((Instant::now(), edit::sleeps_after())))
        } else {
            None
        };
        let now = start::Moment {
            cable,
            silent,
            unused: self.unused.map_or(Duration::ZERO, |(since, _)| since.elapsed() + AWAY),
            sleeps_after: self.unused.and_then(|(_, after)| after),
        };
        if (self.watch.turned_off(now) || opened_home) && shared.taps.at_home() {
            say!("The keyboard's screen started anew, so its Numpad types digits again");
        }
        if let Some(asked) = shared.taps.is_unsure(Instant::now()) {
            ask_for_page(shared, asked);
        }
    }
}

/// Finds out whether one of our pages is open. Only possible over the cable.
fn ask_for_page(shared: &Shared, asked: usize) {
    match Screen::open().and_then(|mut screen| screen.page()) {
        Ok(Some(page)) => {
            let ours = FREE_PAGES.contains(&page.into());
            if shared.taps.learn(asked, ours) {
                say!("The screen shows {}", if ours { "one of our pages" } else { "one of AULA's pages" });
            }
        }
        Ok(None) | Err(LinkError::NotFound(_)) => {}
        Err(e) => eprintln!("Cannot tell which page the screen shows: {e}"),
    }
}

/// Returns whether the screen was dark and shows its Home page now.
fn open_home_if_dark() -> bool {
    match Screen::open().and_then(|mut screen| screen.open_home_if_dark()) {
        Ok(true) => {
            say!("The keyboard's screen had stayed dark after its start. Opened its Home page");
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
    for tap in taps {
        let task = match tap {
            Tap::Numpad(button) => lock(&shared.config).buttons.get(&button).cloned(),
            Tap::Page(index) => lock(&shared.layout)
                .as_ref()
                .and_then(|layout| layout.buttons().nth(index))
                .and_then(|button| button.action.clone()),
        };
        let Some(task) = task else {
            say!("{tap} has no action");
            continue;
        };
        say!("{tap}: {task}");
        if let Err(e) = buttons::perform(&task) {
            eprintln!("{tap}: {e:#}");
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
        let music = lock(&shared.config).music;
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
    while lock(&shared.config).music == Some(music) {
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
        let changed = lock(&shared.config).music.map(Music::lights) != Some(lights);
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
                *lock(&shared.queued) = self.measure(shared, true).into();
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
        let nudge = self.nudge_due.is_none_or(|due| Instant::now() >= due);
        for (index, stats) in self.measure(shared, nudge).into_iter().enumerate() {
            if index > 0 {
                sleep(NUDGE_GAP);
            }
            keyboard.apply(&Change::Clock(edit::clock_now()?, Some(stats)))?;
        }
        if nudge {
            self.nudge_due = Some(Instant::now() + NUDGE);
        }
        self.sent = Some(Instant::now());
        Ok(true)
    }

    /// The figures to send now, one after the other.
    fn measure(&mut self, shared: &Shared, nudge: bool) -> Vec<Stats> {
        let weather = *lock(&shared.weather);
        let stats = Stats {
            cpu: self.cpu.load(),
            gpu: self.gpu.load(),
            temperature: weather.temperature,
            humidity: weather.humidity,
            condition: weather.condition,
        };
        // Opening the Real-time page fills it with placeholders, and the keyboard
        // seems to pass on only what changed since the last update. Weather that
        // stays the same would never replace the placeholder, so change it
        // briefly now and then.
        if nudge && weather != weather::Now::default() { vec![nudged(stats), stats] } else { vec![stats] }
    }
}

/// The same figures with slightly different weather.
fn nudged(stats: Stats) -> Stats {
    let near = |value: u8| value.checked_sub(1).unwrap_or(1);
    Stats { temperature: near(stats.temperature), humidity: near(stats.humidity), ..stats }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn nudged_weather_always_differs_and_stays_in_range() {
        for (temperature, humidity) in [(0, 0), (62, 18), (99, 100)] {
            let stats = Stats { cpu: 5, gpu: 6, temperature, humidity, condition: 2 };
            let near = nudged(stats);
            assert!(near.temperature != temperature && near.temperature <= 99);
            assert!(near.humidity != humidity && near.humidity <= 100);
            assert_eq!((near.cpu, near.gpu, near.condition), (5, 6, 2));
        }
    }

    /// Plays a tone to an output that nobody can hear, and shows it on the keys.
    /// Create the output first:
    /// `pactl load-module module-null-sink sink_name=aulal99-test`
    #[test]
    #[ignore = "needs PipeWire, the output described above, and the keyboard"]
    fn the_keys_follow_the_sound_and_stop_soon_after_it() {
        let music = Music { lights: config::Lights::Up, colors: config::ColorSet::default() };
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
