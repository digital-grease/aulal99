// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Listens to what the computer plays, and turns it into music bars.
//!
//! Only the last few hundredths of a second are kept, in memory.

use std::f32::consts::TAU;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use l99_proto::music::BANDS;
use realfft::{RealFftPlanner, RealToComplex};

use super::lock;

const RATE: u16 = 48_000;
/// Samples per measurement, about 43 ms.
const WINDOW: usize = 2048;
/// Samples per read, 10 ms.
const CHUNK: usize = 480;
/// Quieter than this is silence. Full scale is 1.
const SILENCE: f32 = 0.0002;
/// Pauses between songs shorter than this do not count as silence.
const PAUSE: Duration = Duration::from_millis(1500);

/// A paused player sends nothing at all. After this long without samples, the
/// last ones no longer count. The largest usual gap between them is 170 ms.
const STALE: Duration = Duration::from_millis(250);

/// The centre of the lowest and the upper edge of the highest bar, in hertz.
const LOWEST: f32 = 40.0;
const HIGHEST: f32 = 16_000.0;
/// Range between an empty and a full bar.
const RANGE_DB: f32 = 36.0;
/// How much music typically weakens per octave.
const TILT_DB: f32 = 3.0;
/// Sound quieter than this no longer fills the bars.
const FLOOR_DB: f32 = -55.0;
/// How fast the bars adapt to quieter music, per second.
const ADAPT_DB: f32 = 4.0;
/// How fast a bar falls, per second. It rises at once.
const FALL: f32 = 260.0;

/// A running capture of the default sound output.
pub struct Sound {
    recorder: Child,
    recent: Arc<Mutex<Recent>>,
}

struct Recent {
    samples: Vec<f32>,
    arrived: Instant,
    /// When there was last something to hear.
    heard: Option<Instant>,
    ended: bool,
}

impl Sound {
    /// Starts listening, to the default output unless `output` names another.
    pub fn listen(output: Option<&str>) -> Result<Self> {
        let mut command = Command::new("pw-record");
        // Passive, so that listening does not keep the sound card powered.
        command.args(["-P", "{ stream.capture.sink = true, node.passive = true, node.name = aulal99 }"]);
        command.args(["--raw", "--format", "f32", "--channels", "1", "--latency", "10ms"]);
        command.args(["--rate", &RATE.to_string()]);
        if let Some(output) = output {
            command.args(["--target", output]);
        }
        command.arg("-").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut recorder = command.spawn().context("starting pw-record, which is part of PipeWire")?;
        let stream = recorder.stdout.take().context("pw-record has no output")?;
        let recent =
            Recent { samples: vec![0.0; WINDOW], arrived: Instant::now(), heard: None, ended: false };
        let recent = Arc::new(Mutex::new(recent));
        let shared = Arc::clone(&recent);
        thread::spawn(move || {
            keep_recent(stream, &shared);
            lock(&shared).ended = true;
        });
        Ok(Self { recorder, recent })
    }

    /// Whether listening stopped by itself.
    pub fn ended(&self) -> bool {
        lock(&self.recent).ended
    }

    /// Whether something is playing, or was a moment ago.
    pub fn playing(&self) -> bool {
        lock(&self.recent).heard.is_some_and(|heard| heard.elapsed() < PAUSE)
    }

    /// Whether something is playing right now, so [`Self::playing`] stays true
    /// for at least another second.
    pub fn audible(&self) -> bool {
        lock(&self.recent).heard.is_some_and(|heard| heard.elapsed() < STALE)
    }

    /// The latest samples, or silence if there are none.
    pub fn samples(&self) -> Vec<f32> {
        let recent = lock(&self.recent);
        if recent.arrived.elapsed() < STALE { recent.samples.clone() } else { vec![0.0; WINDOW] }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // Failing means that it has already ended.
        _ = self.recorder.kill();
        _ = self.recorder.wait();
    }
}

fn keep_recent(mut stream: impl Read, recent: &Mutex<Recent>) {
    let mut bytes = [0; CHUNK * 4];
    while stream.read_exact(&mut bytes).is_ok() {
        let (samples, _) = bytes.as_chunks::<4>();
        let mut recent = lock(recent);
        recent.arrived = Instant::now();
        recent.samples.copy_within(CHUNK.., 0);
        for (slot, sample) in recent.samples[WINDOW - CHUNK..].iter_mut().zip(samples) {
            *slot = f32::from_ne_bytes(*sample);
        }
        if recent.samples[WINDOW - CHUNK..].iter().any(|sample| sample.abs() > SILENCE) {
            recent.heard = Some(Instant::now());
        }
    }
}

/// Turns samples into bar heights.
pub struct Bars {
    fft: Arc<dyn RealToComplex<f32>>,
    /// Fades the ends of each measurement, which keeps notes in their own bar.
    fade: Vec<f32>,
    /// First and last frequency step of each bar, and its boost in decibels.
    bands: [(usize, usize, f32); BANDS],
    loudest: f32,
    heights: [f32; BANDS],
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "every number here is small and positive"
)]
impl Bars {
    pub fn new() -> Self {
        let step = f32::from(RATE) / WINDOW as f32;
        let edge = |band: usize| LOWEST * (HIGHEST / LOWEST).powf(band as f32 / BANDS as f32);
        let mut next = 1;
        let bands = std::array::from_fn(|band| {
            // Low bars are narrower than one step, so give each its own.
            let first = ((edge(band) / step).round() as usize).max(next);
            let last = ((edge(band + 1) / step).round() as usize - 1).max(first);
            next = last + 1;
            let centre = (first + last) as f32 / 2.0 * step;
            (first, last, TILT_DB * (centre / 1000.0).log2())
        });
        let fade = (0..WINDOW).map(|i| 0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos()).collect();
        let fft = RealFftPlanner::new().plan_fft_forward(WINDOW);
        Self { fft, fade, bands, loudest: FLOOR_DB, heights: [0.0; BANDS] }
    }

    /// Bar heights from 0 to 100 for the latest samples, `elapsed` after the
    /// previous ones.
    pub fn update(&mut self, samples: &[f32], elapsed: Duration) -> [u8; BANDS] {
        let mut faded: Vec<f32> = samples.iter().zip(&self.fade).map(|(s, f)| s * f).collect();
        let mut spectrum = self.fft.make_output_vec();
        // It fails only when the lengths are wrong.
        if self.fft.process(&mut faded, &mut spectrum).is_err() {
            return [0; BANDS];
        }
        let loudness = self.bands.map(|(first, last, boost)| {
            let peak = spectrum[first..=last].iter().map(|c| c.norm()).fold(0.0, f32::max);
            20.0 * (peak * 4.0 / WINDOW as f32).max(1e-9).log10() + boost
        });
        let seconds = elapsed.as_secs_f32();
        self.loudest =
            loudness.iter().copied().fold(self.loudest - ADAPT_DB * seconds, f32::max).max(FLOOR_DB);
        let empty = self.loudest - RANGE_DB;
        for (height, loudness) in self.heights.iter_mut().zip(loudness) {
            let target = ((loudness - empty) / RANGE_DB * 100.0).clamp(0.0, 100.0);
            *height = target.max(*height - FALL * seconds);
        }
        self.heights.map(|height| height.round() as u8)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::cast_precision_loss)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(25);

    fn tone(hertz: f32, volume: f32) -> Vec<f32> {
        (0..WINDOW).map(|i| volume * (TAU * hertz * i as f32 / f32::from(RATE)).sin()).collect()
    }

    fn tallest(levels: [u8; BANDS]) -> usize {
        (0..BANDS).max_by_key(|band| levels[*band]).unwrap()
    }

    #[test]
    fn every_bar_has_its_own_notes_from_low_to_high() {
        let bars = Bars::new();
        assert!(bars.bands.iter().all(|(first, last, _)| first <= last));
        assert!(bars.bands.is_sorted_by(|a, b| a.1 < b.0), "{:?}", bars.bands);
        assert!(bars.bands[BANDS - 1].1 <= WINDOW / 2);
    }

    #[test]
    fn a_note_fills_its_bar_and_leaves_distant_ones_empty() {
        let mut found = Vec::new();
        for hertz in [60.0, 250.0, 1000.0, 4000.0, 12_000.0] {
            let levels = Bars::new().update(&tone(hertz, 0.3), FRAME);
            let bar = tallest(levels);
            assert_eq!(levels[bar], 100, "{hertz} Hz: {levels:?}");
            assert!(levels.iter().enumerate().all(|(i, l)| i.abs_diff(bar) < 4 || *l == 0), "{levels:?}");
            found.push(bar);
        }
        assert!(found.is_sorted_by(|a, b| a < b), "{found:?}");
    }

    #[test]
    fn bars_adapt_to_quiet_music_and_fall_when_it_ends() {
        let mut bars = Bars::new();
        bars.update(&tone(1000.0, 0.5), FRAME);
        let bar = tallest(bars.update(&tone(1000.0, 0.5), FRAME));
        // 20 dB quieter: lower at first, full again some seconds later.
        let quiet = tone(1000.0, 0.05);
        let soon = (0..20).map(|_| bars.update(&quiet, FRAME)[bar]).last().unwrap();
        assert!((30..70).contains(&soon), "{soon}");
        let later = (0..240).map(|_| bars.update(&quiet, FRAME)[bar]).last().unwrap();
        assert!(later > 95, "{later}");
        let ended = (0..20).map(|_| bars.update(&[0.0; WINDOW], FRAME)).last().unwrap();
        assert_eq!(ended, [0; BANDS]);
    }

    /// Plays a tone to an output that nobody can hear. Create it first:
    /// `pactl load-module module-null-sink sink_name=aulal99-test`
    #[test]
    #[ignore = "needs PipeWire and the output described above"]
    fn hears_what_the_computer_plays() {
        let sound = Sound::listen(Some("aulal99-test")).unwrap();
        thread::sleep(Duration::from_secs(1));
        assert!(!sound.ended() && !sound.playing());
        let mut player = Command::new("pw-play")
            .args(["--raw", "--format", "f32", "--channels", "1", "--target", "aulal99-test", "-"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = player.stdin.take().unwrap();
        for _ in 0..70 {
            let bytes: Vec<u8> = tone(1500.0, 0.3).iter().flat_map(|s| s.to_ne_bytes()).collect();
            std::io::Write::write_all(&mut input, &bytes).unwrap();
        }
        // The last part of the tone is still waiting in the pipe.
        assert!(sound.playing());
        let levels = Bars::new().update(&sound.samples(), FRAME);
        let bar = tallest(levels);
        assert_eq!(levels[bar], 100, "{levels:?}");
        let (first, last, _) = Bars::new().bands[bar];
        assert!((first..=last).contains(&64), "1500 Hz is step 64, but bar {bar} is {first} to {last}");
        drop(input);
        player.wait().unwrap();
        // A paused player sends nothing at all, not silence.
        thread::sleep(Duration::from_secs(1));
        let mut bars = Bars::new();
        let after = (0..40).map(|_| bars.update(&sound.samples(), FRAME)).last().unwrap();
        assert_eq!(after, [0; BANDS], "the last sound must not linger");
        thread::sleep(PAUSE + Duration::from_millis(500));
        assert!(!sound.playing());
    }
}
