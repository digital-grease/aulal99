// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Changes the profile and the keyboard together.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use l99_link::Keyboard;
use l99_profile::{Part, Profile, Store};
use l99_proto::change::{Change, Clock};

/// Makes the keyboard match these parts of the profile, and saves it only if that
/// worked. The file then always describes what the keyboard last accepted.
/// Calls `sent` with what has been sent.
pub fn apply(name: &str, profile: &Profile, parts: &[Part], sent: impl FnMut(&str)) -> Result<()> {
    send_parts(profile, parts, sent)?;
    store()?.save(name, profile).context("the keyboard was changed, but the profile was not saved")
}

/// Makes the keyboard match these parts of the profile.
pub fn send_parts(profile: &Profile, parts: &[Part], sent: impl FnMut(&str)) -> Result<()> {
    let changes: Result<Vec<_>, _> = parts.iter().map(|part| profile.changes(*part)).collect();
    send(&changes?.concat(), sent)
}

pub fn send(changes: &[Change], mut sent: impl FnMut(&str)) -> Result<()> {
    let keyboard = Keyboard::open()?;
    for change in changes {
        keyboard.apply(change)?;
        sent(change.name());
    }
    Ok(())
}

/// Where profiles and the service's settings live.
pub fn config_dir() -> Result<PathBuf> {
    Ok(ProjectDirs::from("", "", "aulal99").context("no home directory")?.config_dir().to_owned())
}

/// Where larger files are kept, such as AULA's pages and the last uploads.
pub fn data_dir() -> Result<PathBuf> {
    Ok(ProjectDirs::from("", "", "aulal99").context("no home directory")?.data_dir().to_owned())
}

/// When the keyboard sleeps, according to the active profile. Nothing if it never
/// does, or if that is unknown.
pub fn sleeps_after() -> Option<Duration> {
    let store = store().ok()?;
    store.load(&store.active().ok()?).ok()?.settings.sleep.after()
}

pub fn store() -> Result<Store> {
    config_dir().map(Store::new)
}

/// This computer's local time.
pub fn clock_now() -> Result<Clock> {
    let now = jiff::ZonedDateTime::now();
    let small = |value: i8| u8::try_from(value).context("the system clock is unusable");
    Ok(Clock {
        year: u8::try_from(now.year() - 2000).context("the system clock is unusable")?,
        month: small(now.month())?,
        day: small(now.day())?,
        hour: small(now.hour())?,
        minute: small(now.minute())?,
        second: small(now.second())?,
        weekday: small(now.weekday().to_sunday_zero_offset())?,
    })
}
