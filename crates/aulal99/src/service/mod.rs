// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The background service: live data for the screen, and its buttons.

mod buttons;
pub mod config;
mod live;
mod presence;
pub mod weather;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, ensure};
use l99_link::{Cable, Keyboard, LinkError};
use l99_proto::change::{Change, Stats};

use crate::edit;
use config::{Button, Config};

const TICK: Duration = Duration::from_millis(250);
/// How long to leave a keyboard alone that did not answer.
const RETRY: Duration = Duration::from_secs(15);
/// How often the weather is sent again as if it had changed.
const NUDGE: Duration = Duration::from_secs(20);
/// Long enough for the keyboard to pass one update on before the next.
const NUDGE_GAP: Duration = Duration::from_millis(300);
/// How long the computer goes unused before wireless updates pause.
const AWAY: Duration = Duration::from_mins(1);
const WEATHER_AGE: Duration = Duration::from_mins(15);
const WEATHER_RETRY: Duration = Duration::from_mins(1);

/// Settings and results that the threads share.
#[derive(Default)]
struct Shared {
    config: Mutex<Config>,
    weather: Mutex<weather::Now>,
    /// Nobody is using the computer.
    away: Arc<AtomicBool>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // The data is replaced as a whole, so it is usable even after a panic.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs until it is told to stop.
pub fn run() -> Result<()> {
    let path = Config::path()?;
    let shared = Arc::new(Shared::default());
    *lock(&shared.config) = Config::load(&path)?;
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }

    // Actions run on their own thread, so that a slow one cannot delay the next
    // tap, and because they use the desktop connection's runtime themselves.
    let (send, taps) = mpsc::channel();
    let (for_actions, for_weather, for_presence) =
        (Arc::clone(&shared), Arc::clone(&shared), Arc::clone(&shared));
    let helpers = [
        thread::spawn(move || listen_for_taps(&send)),
        thread::spawn(move || perform_taps(&for_actions, &taps)),
        thread::spawn(move || watch_weather(&for_weather)),
        thread::spawn(move || watch_presence(&for_presence.away)),
    ];
    say!("Running. Settings: {}", path.display());

    let mut live = LiveFeed::default();
    let modified = || path.metadata().and_then(|m| m.modified()).ok();
    let mut seen: Option<SystemTime> = modified();
    while !stop.load(Ordering::Relaxed) {
        if modified() != seen {
            seen = modified();
            match Config::load(&path) {
                Ok(config) => *lock(&shared.config) = config,
                Err(e) => eprintln!("Keeping the old settings: {e:#}"),
            }
        }
        // None of them ends by itself. Failing makes systemd start us again.
        ensure!(!helpers.iter().any(thread::JoinHandle::is_finished), "part of the service stopped");
        live.update(&shared);
        sleep(TICK);
    }
    zbus::block_on(buttons::release())
}

fn listen_for_taps(taps: &mpsc::Sender<Button>) {
    loop {
        // Sending fails only while the whole service is stopping.
        let result = zbus::block_on(buttons::listen(|button| _ = taps.send(button)));
        if let Err(e) = result {
            eprintln!("Screen buttons are not available: {e:#}");
        }
        sleep(RETRY);
    }
}

fn perform_taps(shared: &Shared, taps: &mpsc::Receiver<Button>) {
    for button in taps {
        let task = lock(&shared.config).buttons.get(&button).cloned();
        let Some(task) = task else {
            say!("Button {button} has no action");
            continue;
        };
        say!("Button {button}: {task}");
        if let Err(e) = buttons::perform(&task) {
            eprintln!("Button {button}: {e:#}");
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
        let result = presence::watch(AWAY, Arc::clone(away));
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

/// Sends the clock and load to the screen at intervals.
#[derive(Default)]
struct LiveFeed {
    cpu: live::Cpu,
    gpu: live::Gpu,
    due: Option<Instant>,
    nudge_due: Option<Instant>,
    /// The last problem, so that it is reported once and not every time.
    problem: Option<String>,
    paused: bool,
}

impl LiveFeed {
    fn update(&mut self, shared: &Shared) {
        let settings = lock(&shared.config).live.clone();
        if !settings.enabled || self.due.is_some_and(|due| Instant::now() < due) {
            return;
        }
        let wait = match self.send(shared) {
            Ok(sent) => {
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
        // Every packet over the dongle keeps the keyboard awake, so stay silent
        // while nobody is there and let its sleep timer run out.
        let keyboard = if shared.away.load(Ordering::Relaxed) {
            match Cable::open() {
                Err(LinkError::NotFound(_)) => return Ok(false),
                cable => Keyboard::Cable(cable?),
            }
        } else {
            Keyboard::open()?
        };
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
        if weather != weather::Now::default() && self.nudge_due.is_none_or(|due| Instant::now() >= due) {
            keyboard.apply(&Change::Clock(edit::clock_now()?, Some(nudged(stats))))?;
            self.nudge_due = Some(Instant::now() + NUDGE);
            sleep(NUDGE_GAP);
        }
        keyboard.apply(&Change::Clock(edit::clock_now()?, Some(stats)))?;
        Ok(true)
    }
}

/// The same figures with slightly different weather.
fn nudged(stats: Stats) -> Stats {
    let near = |value: u8| value.checked_sub(1).unwrap_or(1);
    Stats { temperature: near(stats.temperature), humidity: near(stats.humidity), ..stats }
}

#[cfg(test)]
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
}
