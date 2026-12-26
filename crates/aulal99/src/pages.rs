// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen's pages, in update mode.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use l99_link::{Identity, UpdateMode};
use l99_proto::install::{BLOCK, Comparison, Pages, Report};

/// Compares the screen's pages with a file. Changes nothing.
pub fn check(file: &Path, log: Option<&Path>) -> Result<()> {
    let data = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let pages = Pages::new(&data).context("the file is empty or too large")?;
    let mut screen = UpdateMode::open()?;
    let mut reports = Vec::new();
    let result = read(&mut screen, &pages, &mut reports);
    let restarted = screen.restart();

    if let Some(log) = log {
        std::fs::write(log, describe(result.as_ref().ok(), &reports))?;
    }
    let identity = result?;
    let [a, b, c, d] = identity.version;
    say!("Screen version {a:02x} {b:02x} {c:02x} {d:02x}, memory chip {}", chip(&identity));
    say!("{}", verdict(&pages, &reports));
    restarted.context("the check is done, but the screen did not restart. Switch the keyboard off and on")?;
    say!("Nothing was changed. The screen is restarting.");
    Ok(())
}

fn read(screen: &mut UpdateMode, pages: &Pages, reports: &mut Vec<Report>) -> Result<Identity> {
    let identity = screen.identify()?;
    screen.checksums(pages, |report| reports.push(report))?;
    Ok(identity)
}

fn chip(identity: &Identity) -> String {
    let known = identity.chip.map(|chip| format!("{chip:?}").to_uppercase());
    known.unwrap_or_else(|| format!("unknown ({:02x?})", identity.chip_reply))
}

fn verdict(pages: &Pages, reports: &[Report]) -> String {
    if let Some(Report::Done { same: true, crc }) = reports.last()
        && *crc == pages.crc()
    {
        return "Its pages are identical to the file".into();
    }
    // Some screens send a checksum with every report. It covers less than the
    // position says.
    let mut comparison = Comparison::new(pages);
    for report in reports {
        if let Report::Progress { position, crc } = report {
            comparison.add(position.saturating_sub(BLOCK), *crc);
        }
    }
    let different = comparison.different();
    let compared = comparison.compared().div_ceil(BLOCK);
    if different.is_empty() {
        return format!("All {compared} blocks of its pages match the file");
    }
    let list: Vec<_> = different.iter().map(|at| format!("{at:#x}")).collect();
    format!("{} of {compared} blocks are different: {}", different.len(), list.join(" "))
}

fn describe(identity: Option<&Identity>, reports: &[Report]) -> String {
    let mut text = format!("{identity:x?}\n");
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
    fn the_verdict_names_the_different_blocks() {
        let data = vec![7; BLOCK * 3];
        let pages = Pages::new(&data).unwrap();
        let done = |crc| Report::Done { same: true, crc };
        assert_eq!(verdict(&pages, &[done(pages.crc())]), "Its pages are identical to the file");
        let part = |blocks: usize| Pages::new(&data[..blocks * BLOCK]).unwrap().crc();
        let progress = |blocks: usize, crc| Report::Progress { position: (blocks + 1) * BLOCK, crc };
        let good = [progress(1, part(1)), progress(2, part(2)), progress(3, part(3)), done(0)];
        assert_eq!(verdict(&pages, &good), "All 3 blocks of its pages match the file");
        let bad = [progress(1, part(1)), progress(2, 5), done(0)];
        assert_eq!(verdict(&pages, &bad), "1 of 2 blocks are different: 0x20000");
    }
}
