// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Commands that change the profile and the keyboard together.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use directories::ProjectDirs;
use l99_link::Keyboard;
use l99_profile::{Color, Effect, Key, Light, Macro, Part, Profile, Sleep, Store};
use l99_proto::change::{Change, Clock};

use crate::Remap;

/// Sends one part of the edited profile, and saves it only if that worked. The
/// file then always describes what the keyboard last accepted.
fn change(part: Part, edit: impl FnOnce(&mut Profile) -> Result<()>) -> Result<()> {
    let store = store()?;
    let name = store.active()?;
    let mut profile = store.load(&name)?;
    edit(&mut profile)?;
    send(&profile.changes(part)?)?;
    store.save(&name, &profile).context("the keyboard was changed, but the profile was not saved")
}

fn send(changes: &[Change]) -> Result<()> {
    let keyboard = Keyboard::open()?;
    for change in changes {
        keyboard.apply(change)?;
        say!("Sent {}", change.name());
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

fn store() -> Result<Store> {
    config_dir().map(Store::new)
}

pub fn light(args: &crate::Light) -> Result<()> {
    let effect: Effect = args.effect.parse()?;
    change(Part::Lighting, |profile| {
        // Keep the previous colour, brightness and speed unless told otherwise.
        let mut light = profile.lighting.take().unwrap_or_else(|| Light::new(effect));
        light.effect = effect;
        light.rainbow = args.rainbow || (light.rainbow && args.color.is_none());
        light.color = args.color.unwrap_or(light.color);
        light.brightness = args.brightness.unwrap_or(light.brightness);
        light.speed = args.speed.unwrap_or(light.speed);
        light.direction = args.direction.unwrap_or(light.direction);
        profile.lighting = Some(light);
        Ok(())
    })
}

pub fn colors(keys: Vec<(Key, Color)>, all: Option<Color>, clear: bool) -> Result<()> {
    change(Part::Lighting, |profile| {
        if clear {
            profile.colors.clear();
        }
        if let Some(color) = all {
            profile.colors = Key::all().map(|key| (key, color)).collect();
        }
        profile.colors.extend(keys);
        let light = profile.lighting.get_or_insert_with(|| Light::new(Effect::CUSTOM));
        light.effect = Effect::CUSTOM;
        Ok(())
    })
}

pub fn remap(keys: Vec<(Key, Remap)>, fn_layer: bool, reset: bool) -> Result<()> {
    change(Part::Keys, |profile| {
        let layer = if fn_layer { &mut profile.fn_keys } else { &mut profile.keys };
        if reset {
            layer.clear();
        }
        for (key, Remap(action)) in keys {
            match action {
                Some(action) => layer.insert(key, action),
                None => layer.remove(&key),
            };
        }
        Ok(())
    })
}

pub fn macros(command: crate::Macro) -> Result<()> {
    change(Part::Keys, |profile| {
        let (name, steps) = match command {
            crate::Macro::Set { name, steps } => (name, steps.parse()?),
            crate::Macro::Type { name, text } => (name, Macro::typing(&text)?),
            crate::Macro::Remove { name } => {
                ensure!(profile.macros.remove(&name).is_some(), "there is no macro called {name:?}");
                return Ok(());
            }
        };
        profile.macros.insert(name, steps);
        Ok(())
    })
}

pub fn settings(args: &crate::Settings) -> Result<()> {
    change(Part::Settings, |profile| {
        let config = &mut profile.settings;
        if let Some(sleep) = &args.sleep {
            config.sleep = match sleep.as_str() {
                "never" => Sleep::Never,
                "1m" => Sleep::OneMinute,
                "5m" => Sleep::FiveMinutes,
                _ => Sleep::ThirtyMinutes,
            };
        }
        config.response = args.response.unwrap_or(config.response);
        config.lock_super = args.lock_super.unwrap_or(config.lock_super);
        config.lock_alt_f4 = args.lock_alt_f4.unwrap_or(config.lock_alt_f4);
        config.lock_alt_tab = args.lock_alt_tab.unwrap_or(config.lock_alt_tab);
        config.fn_toggles = args.fn_toggles.unwrap_or(config.fn_toggles);
        Ok(())
    })
}

pub fn clock() -> Result<()> {
    send(&[Change::Clock(clock_now()?, None)])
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

pub fn apply() -> Result<()> {
    let store = store()?;
    send_all(&store.load(&store.active()?)?)
}

fn send_all(profile: &Profile) -> Result<()> {
    let parts: Result<Vec<_>, _> = Part::ALL.into_iter().map(|part| profile.changes(part)).collect();
    send(&parts?.concat())
}

pub fn profiles(command: crate::Profiles) -> Result<()> {
    let store = store()?;
    let active = store.active()?;
    match command {
        crate::Profiles::List => {
            let mut names = store.names()?;
            if !names.contains(&active) {
                names.insert(0, active.clone());
            }
            for name in names {
                say!("{} {name}", if name == active { "*" } else { " " });
            }
        }
        crate::Profiles::Show { name } => {
            let name = name.unwrap_or(active);
            say!("# {}", store.path(&name)?.display());
            say!("{}", toml::to_string(&store.load(&name)?)?.trim_end());
        }
        crate::Profiles::Use { name } => {
            send_all(&store.load(&name)?)?;
            store.set_active(&name)?;
            say!("Using {name}");
        }
        crate::Profiles::Copy { name } => {
            ensure!(!store.path(&name)?.exists(), "a profile called {name:?} already exists");
            store.save(&name, &store.load(&active)?)?;
            say!("Copied {active} to {name}");
        }
    }
    Ok(())
}
