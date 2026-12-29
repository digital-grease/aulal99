// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen's pages, in update mode.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use l99_link::{Identity, Progress, UpdateMode};
use l99_proto::install::{BLOCK, CHUNK, Comparison, Pages, Report};
use l99_proto::resource::{Art, FREE_PAGES, HOME, REAL_TIME, Resource, View};
use sha2::{Digest as _, Sha256};
use zbus::OwnedFd;

use crate::layout::{Layout, Scenes};
use crate::service::config::Config;
use crate::{Event, design, picture};

/// `UartTFT-II_Flash.bin` from AULA's reset package of 2026-05-25. gregbrunk,
/// softce, ElliottSancrant, jspark910402 and miniz3210 list the same hash.
const FACTORY: &str = "4cb3fa5c77eea973a2b62ca61873f071692694f4c9a1832507fe2c8c9ba582b4";

const AGAIN: &str = "The screen's pages may be incomplete, and it stays in update mode. Run the same command \
    again. If it does not answer, switch the keyboard off and on, hold Fn, press X, 0, 6, and then run it";

/// How to leave update mode. The same keys end it, for the screen and the keyboard. If
/// only the screen restarted, the keyboard would go on ignoring it.
pub const LEAVE: &str = "Now hold Fn and press X, 0, 6 once more, and then wait. The screen needs about 10 \
    seconds to restart, and the same keys would send it back into update mode. Switching the keyboard off and on \
    works too.";

/// Which pages to work with.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct Source {
    /// AULA's own pages, without yours. Its photo and animation come back too.
    #[arg(long)]
    pub original: bool,
    /// Where to get AULA's pages: the screen reset program from the reset package
    /// of 2026-05-25. It is only read. Needed the first time.
    #[arg(long, value_name = "FILE")]
    pub factory: Option<PathBuf>,
}

impl Source {
    /// The whole file for the screen.
    pub fn build(&self) -> Result<Vec<u8>> {
        let factory = factory(self.factory.as_deref())?;
        if self.original {
            return Ok(factory);
        }
        let path = Layout::path()?;
        let layout = Layout::load(&path)?;
        let layout = layout.context("there is no page yet. Start with: aulal99 pages new")?;
        if let Some(Scenes { file, .. }) = &layout.scenes {
            let made = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
            let mut made = Resource::adopt(&factory, made)?;
            picture::kept()?.iter().try_for_each(|upload| made.keep(upload))?;
            return Ok(made.finish()?);
        }
        let weather = Config::load(&Config::path()?)?.weather;
        let fahrenheit = weather.is_some_and(|weather| weather.fahrenheit);
        design::build(&factory, &layout, fahrenheit, &picture::kept()?)
    }
}

/// Writes an example layout to start from.
pub fn create() -> Result<()> {
    let path = Layout::path()?;
    Layout::create(&path)?;
    say!(
        "Created {}. Edit it, then look at the result with: aulal99 pages preview pages.png",
        path.display()
    );
    Ok(())
}

/// Saves a picture of the pages that are ours or have changes. It is drawn from
/// the finished file, as the screen would. Sends nothing.
pub fn preview(source: &Source, picture: &Path) -> Result<()> {
    let data = source.build()?;
    let view = View::new(&data).context("the finished file is damaged")?;
    let shown = [REAL_TIME, HOME].into_iter().chain(FREE_PAGES).filter(|page| view.has_content(*page));
    let pages: Option<Vec<Art>> = shown.map(|page| view.draw(page)).collect();
    let pages = pages.context("the finished file is damaged")?;
    let width: usize = pages.iter().map(|page| page.width + GAP).sum();
    let mut sheet = Art::new(width - GAP, pages[0].height);
    for (index, page) in pages.iter().enumerate() {
        sheet.draw(page, (i32::try_from(index * (page.width + GAP))?, 0));
    }
    let (width, height) = (u32::try_from(sheet.width)?, u32::try_from(sheet.height)?);
    let image =
        image::RgbaImage::from_raw(width, height, sheet.pixels.concat()).context("nothing to show")?;
    image.save(picture).with_context(|| format!("writing {}", picture.display()))?;
    say!("Nothing was sent. This is how it will look: {}", picture.display());
    Ok(())
}

/// Space between two pages of the preview.
const GAP: usize = 16;

/// AULA's reset program, and where it holds the pages. ElliottSancrant found out.
const PROGRAM_LEN: usize = 194_946_048;
const PROGRAM_PAGES: std::ops::Range<usize> = 0x3FD_D1B4..0x3FD_D1B4 + 127_599_044;

fn factory_path() -> Result<PathBuf> {
    Ok(crate::edit::data_dir()?.join("factory-pages.bin"))
}

/// Whether AULA's file is on this computer already.
pub fn has_factory() -> bool {
    factory_path().is_ok_and(|path| path.exists())
}

/// AULA's file, which is kept after the first time.
pub fn factory(file: Option<&Path>) -> Result<Vec<u8>> {
    let kept = factory_path()?;
    let Some(file) = file else {
        let data = std::fs::read(&kept).with_context(|| {
            format!("reading {}. Name AULA's file once with --factory FILE", kept.display())
        })?;
        ensure!(is_factory(&data), "{} is damaged. Name AULA's file with --factory FILE", kept.display());
        return Ok(data);
    };
    let mut data = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    if data.len() == PROGRAM_LEN {
        data = data[PROGRAM_PAGES].to_vec();
    }
    ensure!(is_factory(&data), "this is not AULA's screen reset program of 2026-05-25, or it is damaged");
    std::fs::create_dir_all(kept.parent().context("no data folder")?)?;
    std::fs::write(&kept, &data).with_context(|| format!("writing {}", kept.display()))?;
    Ok(data)
}

/// Compares the screen's pages with what would be installed. Changes nothing.
pub fn check(source: &Source, log: Option<&Path>) -> Result<()> {
    let pages = Pages::new(source.build()?).context("the file is empty or too large")?;
    let mut screen = UpdateMode::open()?;
    let mut reports = Vec::new();
    let result = screen.identify().and_then(|identity| {
        screen.checksums(&pages, |report| reports.push(report))?;
        Ok(identity)
    });

    if let Some(log) = log {
        std::fs::write(log, format!("{:x?}\n{}", result.as_ref().ok(), describe(&reports, &[])))?;
    }
    say!("{}", introduce(&result?));
    say!("{}", Verdict::new(&pages, &reports));
    say!("Nothing was changed. {LEAVE}");
    Ok(())
}

/// Installs the pages. Writes only what is different, unless `everything` is set or
/// that does not work. Must not be interrupted.
pub fn install(
    source: &Source,
    everything: bool,
    log: Option<&Path>,
    report: &mut dyn FnMut(Event),
) -> Result<()> {
    let pages = Pages::new(source.build()?).context("the file is empty or too large")?;

    let mut screen = UpdateMode::open()?;
    let awake = stay_awake();
    if let Err(e) = &awake {
        report(Event::note(format!(
            "Could not keep this computer from going to sleep, so make sure that it does not: {e:#}"
        )));
    }
    let identity = screen.identify().context("nothing was changed")?;
    report(Event::Note(introduce(&identity)));
    if identity.chip.is_none() {
        bail!("nobody has installed pages on this memory chip yet, so nothing was changed. {LEAVE}");
    }
    let mut job = Job { screen, identity, pages, text: format!("{identity:x?}\n"), report };
    let result = job.run(everything);
    if let Some(log) = log
        && let Err(e) = std::fs::write(log, &job.text)
    {
        (job.report)(Event::note(format!("Could not save the log: {e}")));
    }
    result?;
    (job.report)(Event::note(LEAVE));
    Ok(())
}

/// An install under way.
struct Job<'a> {
    screen: UpdateMode,
    identity: Identity,
    pages: Pages,
    /// What the screen answered.
    text: String,
    report: &'a mut dyn FnMut(Event),
}

impl Job<'_> {
    fn note(&mut self, text: impl Into<String>) {
        (self.report)(Event::note(text));
    }

    fn run(&mut self, everything: bool) -> Result<()> {
        let all: Vec<usize> = (0..self.pages.len() / BLOCK).collect();
        if !everything {
            self.note("Comparing the screen's pages with the new ones.");
            let mut reports = Vec::new();
            self.screen
                .checksums(&self.pages, |report| {
                    reports.push(report);
                    let done = reports.len().min(all.len());
                    (self.report)(Event::Progress { what: "Comparing", done, total: all.len() });
                })
                .context("nothing was changed")?;
            self.text += &describe(&reports, &[]);
            match Verdict::new(&self.pages, &reports) {
                Verdict::Same => {
                    self.note("The screen has these pages already.");
                    return Ok(());
                }
                Verdict::Different(places) if places.len() <= all.len() / 2 => {
                    let blocks: Vec<usize> = places.iter().map(|place| place / BLOCK).collect();
                    self.note(format!(
                        "Writing {} of {} blocks. Leave the cable in.",
                        blocks.len(),
                        all.len()
                    ));
                    let verdict = self.write(&blocks)?;
                    if verdict == Verdict::Same {
                        return Ok(());
                    }
                    self.note(format!("That was not enough: {verdict}"));
                }
                _ => {}
            }
        }
        self.note(
            "Installing everything. This takes about 5 minutes. Leave the cable in and the keyboard on.",
        );
        let verdict = self.write(&all)?;
        ensure!(verdict == Verdict::Same, "the check afterwards failed: {verdict}. {AGAIN}");
        Ok(())
    }

    /// Writes these blocks and compares all of them.
    fn write(&mut self, blocks: &[usize]) -> Result<Verdict> {
        let began = Instant::now();
        let mut watch = Watch::new(self.pages.len() / BLOCK, blocks.len() * BLOCK / CHUNK, self.report);
        let result = self.screen.install(&self.identity, &self.pages, blocks, |step| watch.step(step));
        let Watch { repeated, reports, .. } = watch;
        self.text += &describe(&reports, &repeated);
        if let Err(e) = result {
            bail!("{e}. {AGAIN}");
        }
        let verdict = Verdict::new(&self.pages, &reports);
        if verdict == Verdict::Same {
            let took = began.elapsed().as_secs();
            let (minutes, seconds, again) = (took / 60, took % 60, repeated.len());
            self.note(format!(
                "Installed and checked in {minutes} min {seconds} s, with {again} writes sent again."
            ));
        }
        Ok(verdict)
    }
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
    blocks: usize,
    writes: usize,
    report: &'a mut dyn FnMut(Event),
    repeated: Vec<usize>,
    reports: Vec<Report>,
}

impl<'a> Watch<'a> {
    fn new(blocks: usize, writes: usize, report: &'a mut dyn FnMut(Event)) -> Self {
        Self { blocks, writes, report, repeated: Vec::new(), reports: Vec::new() }
    }

    fn step(&mut self, step: Progress) {
        match step {
            Progress::Written(done) => {
                (self.report)(Event::Progress { what: "Writing", done, total: self.writes });
            }
            Progress::Repeated(index) => self.repeated.push(index),
            Progress::Read(report) => {
                if self.reports.is_empty() {
                    let blocks = self.blocks;
                    (self.report)(Event::note(format!("Checking all {blocks} blocks. Leave the cable in.")));
                }
                self.reports.push(report);
                let done = self.reports.len().min(self.blocks);
                (self.report)(Event::Progress { what: "Checking", done, total: self.blocks });
            }
        }
    }
}

fn introduce(identity: &Identity) -> String {
    let [a, b, c, d] = identity.version;
    let chip = identity.chip.map_or_else(
        || format!("unknown ({:02x?})", identity.chip_reply),
        |chip| format!("{chip:?}").to_uppercase(),
    );
    format!("Screen version {a:02x} {b:02x} {c:02x} {d:02x}, memory chip {chip}")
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

fn describe(reports: &[Report], repeated: &[usize]) -> String {
    let mut text = format!("Writes sent again: {repeated:?}\n");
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
    fn an_install_says_when_it_starts_to_check() {
        let mut events = Vec::new();
        let mut report = |event| events.push(event);
        let mut watch = Watch::new(974, 128, &mut report);
        let read = Report::Progress { position: BLOCK, crc: 1 };
        for step in [Progress::Written(128), Progress::Read(read), Progress::Read(read)] {
            watch.step(step);
        }
        let progress = |what, done, total| Event::Progress { what, done, total };
        let expected = [
            progress("Writing", 128, 128),
            Event::note("Checking all 974 blocks. Leave the cable in."),
            progress("Checking", 1, 974),
            progress("Checking", 2, 974),
        ];
        assert_eq!(events, expected);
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
        let problem = factory(Some(&file)).unwrap_err().to_string();
        std::fs::remove_file(&file).unwrap();
        assert!(problem.starts_with("this is not AULA's screen reset program"), "{problem}");
    }
}
