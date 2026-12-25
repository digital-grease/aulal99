// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Saving the keyboard's settings to a file.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use l99_link::Cable;
use l99_proto::cable::Area;
use serde::{Deserialize, Serialize};

/// Every settings area as raw bytes, so that unknown fields survive.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    format: u32,
    /// Area name to its bytes in hex.
    areas: BTreeMap<String, String>,
}

impl Backup {
    /// One area's bytes, if the backup holds it intact.
    pub fn area(&self, name: &str) -> Option<Vec<u8>> {
        let (pairs, []) = self.areas.get(name)?.as_bytes().as_chunks::<2>() else {
            return None;
        };
        pairs
            .iter()
            .map(|pair| u8::from_str_radix(str::from_utf8(pair).ok()?, 16).ok())
            .collect()
    }
}

#[cfg(test)]
impl Backup {
    pub fn for_test(areas: &[(&str, usize)]) -> Self {
        let areas = areas
            .iter()
            .map(|(name, len)| ((*name).to_owned(), "00".repeat(*len)))
            .collect();
        Self { format: 1, areas }
    }

    pub fn set_for_test(&mut self, name: &str, at: usize, value: u8) {
        if let Some(text) = self.areas.get_mut(name) {
            text.replace_range(at * 2..at * 2 + 2, &hex(&[value]));
        }
    }
}

/// Reads every area twice and saves it, refusing if the two reads differ.
pub fn save(file: &Path) -> Result<()> {
    // Checked before the slow part, and again by `create_new`.
    ensure!(!file.exists(), "{} already exists", file.display());
    let cable = Cable::open()?;
    let first = read(&cable)?;
    ensure!(
        first == read(&cable)?,
        "two reads of the keyboard differ; is another program changing it?"
    );
    let mut out = File::create_new(file).with_context(|| format!("creating {}", file.display()))?;
    out.write_all(serde_json::to_string_pretty(&first)?.as_bytes())?;
    out.sync_all()?;
    println!("Saved {} areas to {}", first.areas.len(), file.display());
    Ok(())
}

fn read(cable: &Cable) -> Result<Backup> {
    let mut areas = BTreeMap::new();
    for area in Area::ALL {
        areas.insert(area.name().to_owned(), hex(&cable.read(area)?));
    }
    Ok(Backup { format: 1, areas })
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            // Writing to a String cannot fail.
            let _ = write!(text, "{byte:02x}");
            text
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_survives_a_round_trip() {
        let backup = Backup {
            format: 1,
            areas: BTreeMap::from([("lighting".into(), hex(&[0x0B, 0xFF, 0x00]))]),
        };
        assert_eq!(backup.areas["lighting"], "0bff00");
        let text = serde_json::to_string(&backup).unwrap();
        assert_eq!(serde_json::from_str::<Backup>(&text).unwrap(), backup);
        assert_eq!(backup.area("lighting"), Some(vec![0x0B, 0xFF, 0x00]));
        assert_eq!(backup.area("keymap"), None);
    }

    #[test]
    fn an_existing_file_is_never_overwritten() {
        let file = std::env::temp_dir().join(format!("aulal99-backup-{}", std::process::id()));
        std::fs::write(&file, "keep").unwrap();
        let result = save(&file);
        let kept = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(result.unwrap_err().to_string().contains("already exists"));
        assert_eq!(kept, "keep");
    }
}
