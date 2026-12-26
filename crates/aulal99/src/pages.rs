// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen's pages, in update mode.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use l99_link::{Identity, Progress, UpdateMode};
use l99_proto::install::{BLOCK, Comparison, Pages, Report};
use sha2::{Digest as _, Sha256};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use zbus::OwnedFd;

use crate::percent::Percent;

/// `UartTFT-II_Flash.bin` from AULA's reset package of 2026-05-25. gregbrunk,
/// softce, ElliottSancrant, jspark910402 and miniz3210 list the same hash.
const FACTORY: &str = "4cb3fa5c77eea973a2b62ca61873f071692694f4c9a1832507fe2c8c9ba582b4";

const AGAIN: &str = "The screen's pages may be incomplete, and it stays in update mode. Run the same command \
    again. If it does not answer, switch the keyboard off and on, hold Fn, press X, 0, 6, and then run it";

/// After update mode the keyboard ignores taps on its screen until then.
const SWITCH: &str = "The screen is restarting. Now switch the keyboard off and on, because until then it \
    ignores taps on the screen's Numpad.";

/// Compares the screen's pages with a file. Changes nothing.
pub fn check(file: &Path, log: Option<&Path>) -> Result<()> {
    let pages = Pages::new(read(file)?).context("the file is empty or too large")?;
    let mut screen = UpdateMode::open()?;
    let mut reports = Vec::new();
    let result = screen.identify().and_then(|identity| {
        screen.checksums(&pages, |report| reports.push(report))?;
        Ok(identity)
    });
    let restarted = screen.restart();

    if let Some(log) = log {
        std::fs::write(log, describe(result.as_ref().ok(), &reports, &[]))?;
    }
    introduce(&result?);
    say!("{}", Verdict::new(&pages, &reports));
    restarted.context("the check is done, but the screen did not restart. Switch the keyboard off and on")?;
    say!("Nothing was changed. {SWITCH}");
    Ok(())
}

/// Replaces all of the screen's pages with AULA's own.
pub fn install(file: &Path, log: Option<&Path>) -> Result<()> {
    let data = read(file)?;
    ensure!(is_factory(&data), "this is not AULA's file with the screen's pages, or it is damaged");
    let pages = Pages::new(data).context("the file is empty or too large")?;

    let mut screen = UpdateMode::open()?;
    let awake = stay_awake();
    if let Err(e) = &awake {
        say!("Could not keep this computer from going to sleep, so make sure that it does not: {e:#}");
    }

    let identity = screen.identify().context("nothing was changed")?;
    introduce(&identity);
    if identity.chip.is_none() {
        screen.restart()?;
        bail!("nobody has installed pages on this memory chip yet, so nothing was changed");
    }
    // Stopping halfway would leave the pages incomplete.
    let interrupted = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&interrupted))?;
    }
    say!("Installing. This takes about 5 minutes. Leave the cable in and the keyboard on.");
    let began = Instant::now();
    let mut watch = Watch::new(&pages, &interrupted);
    let result = screen.install(&identity, &pages, |step| watch.step(step));
    let Watch { repeated, reports, .. } = watch;
    if let Some(log) = log
        && let Err(e) = std::fs::write(log, describe(Some(&identity), &reports, &repeated))
    {
        say!("Could not save the log: {e}");
    }
    if let Err(e) = result {
        bail!("{e}. {AGAIN}");
    }
    let verdict = Verdict::new(&pages, &reports);
    ensure!(verdict == Verdict::Same, "the check afterwards failed: {verdict}. {AGAIN}");
    let took = began.elapsed().as_secs();
    say!(
        "Installed and checked in {} min {} s, with {} writes sent again.",
        took / 60,
        took % 60,
        repeated.len()
    );
    screen
        .restart()
        .context("the pages are installed, but the screen did not restart. Switch the keyboard off and on")?;
    say!("{SWITCH}");
    Ok(())
}

fn read(file: &Path) -> Result<Vec<u8>> {
    std::fs::read(file).with_context(|| format!("reading {}", file.display()))
}

fn is_factory(data: &[u8]) -> bool {
    let hash = Sha256::digest(data);
    let hex = hash.iter().fold(String::new(), |mut hex, byte| {
        // Writing to a string cannot fail.
        _ = write!(hex, "{byte:02x}");
        hex
    });
    hex == FACTORY
}

/// Keeps the computer from sleeping or shutting down until this is dropped.
fn stay_awake() -> Result<OwnedFd> {
    zbus::block_on(async {
        let bus = zbus::Connection::system().await?;
        let request =
            ("sleep:shutdown:idle", "aulal99", "Installing pages on the keyboard's screen", "block");
        let path = "/org/freedesktop/login1";
        let interface = Some("org.freedesktop.login1.Manager");
        let reply =
            bus.call_method(Some("org.freedesktop.login1"), path, interface, "Inhibit", &request).await?;
        Ok(reply.body().deserialize()?)
    })
}

/// Follows an install.
struct Watch<'a> {
    pages: &'a Pages,
    interrupted: &'a AtomicBool,
    percent: Percent,
    repeated: Vec<usize>,
    reports: Vec<Report>,
}

impl<'a> Watch<'a> {
    fn new(pages: &'a Pages, interrupted: &'a AtomicBool) -> Self {
        let percent = Percent::new("Writing");
        Self { pages, interrupted, percent, repeated: Vec::new(), reports: Vec::new() }
    }

    fn step(&mut self, step: Progress) {
        match step {
            Progress::Written(count) => self.percent.show(count, self.pages.chunks()),
            Progress::Repeated(index) => self.repeated.push(index),
            Progress::Read(report) => {
                if self.reports.is_empty() {
                    self.percent = Percent::new("Checking");
                }
                self.reports.push(report);
                self.percent.show(self.reports.len().min(self.blocks()), self.blocks());
            }
        }
        if self.interrupted.swap(false, Ordering::Relaxed) {
            say!("\nAn install cannot be stopped halfway, because the pages would be incomplete.");
        }
    }

    const fn blocks(&self) -> usize {
        self.pages.len() / BLOCK
    }
}

fn introduce(identity: &Identity) {
    let [a, b, c, d] = identity.version;
    let chip = identity.chip.map_or_else(
        || format!("unknown ({:02x?})", identity.chip_reply),
        |chip| format!("{chip:?}").to_uppercase(),
    );
    say!("Screen version {a:02x} {b:02x} {c:02x} {d:02x}, memory chip {chip}");
}

/// How the screen's pages compare with a file.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Same,
    /// These blocks are different.
    Different(Vec<usize>),
    /// The screen reported only on this many bytes, which are the same.
    Unfinished(usize),
}

impl Verdict {
    fn new(pages: &Pages, reports: &[Report]) -> Self {
        // Some screens send a checksum with every report. It covers one block
        // less than the position says. Others send only one of everything.
        let mut comparison = Comparison::new(pages);
        for report in reports {
            match *report {
                Report::Done { same: true, crc } if crc == pages.crc() => return Self::Same,
                Report::Done { .. } => {}
                Report::Progress { position, crc } => comparison.add(position.saturating_sub(BLOCK), crc),
            }
        }
        if !comparison.different().is_empty() {
            Self::Different(comparison.different().to_vec())
        } else if comparison.compared() < pages.len() || !matches!(reports.last(), Some(Report::Done { .. }))
        {
            Self::Unfinished(comparison.compared())
        } else {
            Self::Same
        }
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Same => write!(f, "All of its pages match the file"),
            Self::Different(blocks) => {
                write!(f, "{} different blocks, at", blocks.len())?;
                blocks.iter().try_for_each(|at| write!(f, " {at:#x}"))
            }
            Self::Unfinished(bytes) => write!(f, "The screen checked only the first {bytes} bytes"),
        }
    }
}

fn describe(identity: Option<&Identity>, reports: &[Report], repeated: &[usize]) -> String {
    let mut text = format!("{identity:x?}\nWrites sent again: {repeated:?}\n");
    for report in reports {
        // Writing to a string cannot fail.
        _ = writeln!(text, "{report:x?}");
    }
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_verdict_needs_every_block() {
        let data = vec![7; BLOCK * 3];
        let pages = Pages::new(data.clone()).unwrap();
        let done = |crc| Report::Done { same: true, crc };
        assert_eq!(Verdict::new(&pages, &[done(pages.crc())]), Verdict::Same);
        let part = |blocks: usize| Pages::new(data[..blocks * BLOCK].to_vec()).unwrap().crc();
        let progress = |blocks: usize, crc| Report::Progress { position: (blocks + 1) * BLOCK, crc };
        let mut reports = vec![progress(1, part(1)), progress(2, part(2)), progress(3, part(3)), done(0)];
        assert_eq!(Verdict::new(&pages, &reports), Verdict::Same);
        reports.pop();
        assert_eq!(Verdict::new(&pages, &reports), Verdict::Unfinished(BLOCK * 3));
        let short = [progress(1, part(1)), progress(2, part(2)), done(0)];
        assert_eq!(Verdict::new(&pages, &short), Verdict::Unfinished(BLOCK * 2));
        let bad = [progress(1, part(1)), progress(2, 5), done(0)];
        assert_eq!(Verdict::new(&pages, &bad), Verdict::Different(vec![BLOCK]));
        assert_eq!(Verdict::new(&pages, &bad).to_string(), "1 different blocks, at 0x20000");
        assert_eq!(Verdict::new(&pages, &[]), Verdict::Unfinished(0));
    }

    #[test]
    #[ignore = "needs a desktop session with systemd-logind"]
    fn the_computer_stays_awake_until_the_end() {
        let held = || {
            let list = std::process::Command::new("systemd-inhibit").args(["--list", "--no-pager"]).output();
            String::from_utf8(list.unwrap().stdout).unwrap().contains("Installing pages")
        };
        let awake = stay_awake().unwrap();
        assert!(held());
        drop(awake);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!held());
    }

    #[test]
    fn only_aulas_own_file_is_accepted() {
        assert!(!is_factory(b"something else"));
        let file = std::env::temp_dir().join(format!("aulal99-not-factory-{}", std::process::id()));
        std::fs::write(&file, [0; 100]).unwrap();
        let problem = install(&file, None).unwrap_err().to_string();
        std::fs::remove_file(&file).unwrap();
        assert!(problem.starts_with("this is not AULA's file"), "{problem}");
    }
}
