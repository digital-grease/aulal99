// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Profile files on disk.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use crate::Profile;

const DEFAULT: &str = "default";

/// A folder of profiles, one of which is active.
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// Uses `dir`, which does not have to exist yet.
    #[must_use]
    pub const fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The active profile's name.
    ///
    /// # Errors
    ///
    /// Fails when the folder cannot be read.
    pub fn active(&self) -> io::Result<String> {
        match fs::read_to_string(self.dir.join("active")) {
            Ok(name) => Ok(name.trim().to_owned()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(DEFAULT.into()),
            Err(e) => Err(e),
        }
    }

    /// Makes `name` the active profile.
    ///
    /// # Errors
    ///
    /// Fails when the name is not allowed or the folder cannot be written.
    pub fn set_active(&self, name: &str) -> io::Result<()> {
        self.path(name)?;
        self.replace(&self.dir.join("active"), name)
    }

    /// Every saved profile's name.
    ///
    /// # Errors
    ///
    /// Fails when the folder cannot be read.
    pub fn names(&self) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(self.dir.join("profiles")) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            other => other?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "toml") {
                names.extend(path.file_stem().and_then(|n| n.to_str()).map(str::to_owned));
            }
        }
        names.sort();
        Ok(names)
    }

    /// Loads a profile. The default one starts at factory settings.
    ///
    /// # Errors
    ///
    /// Fails when it does not exist or has a mistake in it.
    pub fn load(&self, name: &str) -> io::Result<Profile> {
        match fs::read_to_string(self.path(name)?) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| io::Error::new(ErrorKind::InvalidData, format!("profile {name}: {e}"))),
            Err(e) if e.kind() == ErrorKind::NotFound && name == DEFAULT => Ok(Profile::default()),
            Err(e) if e.kind() == ErrorKind::NotFound => Err(io::Error::new(
                e.kind(),
                format!("there is no profile called {name:?}"),
            )),
            Err(e) => Err(e),
        }
    }

    /// Saves a profile.
    ///
    /// # Errors
    ///
    /// Fails when the name is not allowed or the folder cannot be written.
    pub fn save(&self, name: &str, profile: &Profile) -> io::Result<()> {
        let text = toml::to_string(profile).map_err(io::Error::other)?;
        self.replace(&self.path(name)?, &text)
    }

    /// The file that holds a profile.
    ///
    /// # Errors
    ///
    /// Fails when the name could lead outside the folder.
    pub fn path(&self, name: &str) -> io::Result<PathBuf> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if name.is_empty() || name.len() > 64 || !name.chars().all(allowed) {
            let message = format!("{name:?} is not a usable profile name: use letters, digits, - and _");
            return Err(io::Error::new(ErrorKind::InvalidInput, message));
        }
        Ok(self.dir.join("profiles").join(format!("{name}.toml")))
    }

    /// Writes a file so that a crash leaves either the old or the new one.
    fn replace(&self, path: &Path, text: &str) -> io::Result<()> {
        fs::create_dir_all(self.dir.join("profiles"))?;
        let new = path.with_extension("new");
        let mut file = fs::File::create(&new)?;
        io::Write::write_all(&mut file, text.as_bytes())?;
        file.sync_all()?;
        fs::rename(new, path)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_saved_listed_and_switched() {
        let dir = std::env::temp_dir().join(format!("aulal99-store-{}", std::process::id()));
        let store = Store::new(dir.clone());
        assert_eq!(store.active().unwrap(), "default");
        assert_eq!(store.load("default").unwrap(), Profile::default());
        assert!(store.names().unwrap().is_empty());

        let mut profile = Profile::default();
        profile.settings.response = 4;
        store.save("work", &profile).unwrap();
        store.set_active("work").unwrap();
        assert_eq!(store.active().unwrap(), "work");
        assert_eq!(store.load("work").unwrap(), profile);
        assert_eq!(store.names().unwrap(), ["work"]);

        assert_eq!(store.load("game").unwrap_err().kind(), ErrorKind::NotFound);
        for name in ["", "../active", "a/b", ".hidden"] {
            assert!(store.save(name, &profile).is_err(), "{name:?}");
        }
        fs::write(store.path("work").unwrap(), "[keys]\nhyper = \"x\"").unwrap();
        assert!(
            store
                .load("work")
                .unwrap_err()
                .to_string()
                .contains("no key called \"hyper\"")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
