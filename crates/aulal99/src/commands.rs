// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Commands that change the profile and the keyboard together.

use anyhow::{Result, ensure};
use aulal99::edit::{apply, clock_now, send, send_parts, store};
use aulal99::say;
use l99_profile::{Color, Effect, Key, Light, Macro, Part, Profile, Sleep};
use l99_proto::change::Change;

use crate::Remap;

fn change(part: Part, edit: impl FnOnce(&mut Profile) -> Result<()>) -> Result<()> {
    let store = store()?;
    let name = store.active()?;
    let mut profile = store.load(&name)?;
    edit(&mut profile)?;
    apply(&name, &profile, &[part], sent)
}

fn sent(what: &str) {
    say!("Sent {what}");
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
    send(&[Change::Clock(clock_now()?, None)], sent)
}

pub fn apply_all() -> Result<()> {
    let store = store()?;
    send_parts(&store.load(&store.active()?)?, &Part::ALL, sent)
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
            send_parts(&store.load(&name)?, &Part::ALL, sent)?;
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
