// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Taps on the screen's numpad, by way of KDE's global shortcuts.
//!
//! `packaging/70-aulal99.hwdb` turns the taps into launch keys. KDE tells us
//! when one is pressed, so this never reads the keyboard itself.

use std::process::{Command, Stdio};

use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream};

use super::config::{Button, Task};

const KDE: &str = "org.kde.kglobalaccel";
const KDE_PATH: &str = "/kglobalaccel";
const KDE_INTERFACE: &str = "org.kde.KGlobalAccel";
const COMPONENT_INTERFACE: &str = "org.kde.kglobalaccel.Component";
const COMPONENT: &str = "aulal99";
/// Set the shortcut now, and ignore any older one KDE remembers.
const SET_PRESENT: u32 = 2;
const NO_AUTOLOADING: u32 = 4;

/// Qt's codes for the keys in the hwdb file, in the order of the buttons.
const QT_KEYS: [i32; 16] = [
    0x0100_00C3, // 0, finance
    0x0100_00A3, // 1, prog1
    0x0100_00A4, // 2, prog2
    0x0100_00A5, // 3, prog3
    0x0100_00A6, // 4, prog4
    0x0100_00A7, // 5, f14
    0x0100_00A8, // 6, f15
    0x0100_00A9, // 7, f16
    0x0100_00AA, // 8, f17
    0x0100_00AB, // 9, f18
    0x0100_00D6, // period, sport
    0x0100_00BE, // slash, shop
    0x0100_00BC, // asterisk, memo
    0x0100_00DF, // minus, news
    0x0100_00F5, // plus, xfer
    0x0100_00F4, // enter, wordprocessor
];

fn action_id(button: Button) -> [String; 4] {
    let name = format!("button-{button}");
    [COMPONENT.into(), name, "AULA L99 screen".into(), format!("Screen button {button}")]
}

/// Asks KDE for the buttons' keys, and calls `pressed` for every tap. Returns
/// only when the connection to the desktop ends.
pub async fn listen(pressed: impl Fn(Button)) -> Result<()> {
    let bus = Connection::session().await.context("connecting to the desktop")?;
    // Only KDE's own signal counts, so other programs cannot fake a tap.
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(KDE)
        .interface(COMPONENT_INTERFACE)
        .member("globalShortcutPressed")
        .build()?;
    // Listen before registering, so that no tap is missed.
    let mut taps = MessageStream::for_match_rule(rule, &bus, None).await?;
    for button in Button::all() {
        let id = action_id(button).to_vec();
        bus.call_method(Some(KDE), KDE_PATH, Some(KDE_INTERFACE), "doRegister", &(&id,))
            .await
            .context("registering with KDE's global shortcuts")?;
        let keys = vec![(vec![QT_KEYS[button.index()], 0, 0, 0],)];
        let flags = SET_PRESENT | NO_AUTOLOADING;
        bus.call_method(Some(KDE), KDE_PATH, Some(KDE_INTERFACE), "setShortcutKeys", &(&id, keys, flags))
            .await?;
    }
    while let Some(message) = taps.next().await {
        let message = message?;
        let Ok((component, name, _time)) = message.body().deserialize::<(String, String, i64)>() else {
            continue;
        };
        if component == COMPONENT
            && let Some(button) = name.strip_prefix("button-").and_then(|name| name.parse().ok())
        {
            pressed(button);
        }
    }
    Ok(())
}

/// Gives the keys back to KDE.
pub async fn release() -> Result<()> {
    let bus = Connection::session().await?;
    for button in Button::all() {
        let [component, name, ..] = action_id(button);
        bus.call_method(Some(KDE), KDE_PATH, Some(KDE_INTERFACE), "unregister", &(component, name)).await?;
    }
    Ok(())
}

/// Runs a button's action.
pub fn perform(task: &Task) -> Result<()> {
    match task {
        Task::Run(command) => launch(&["sh", "-c", command]),
        Task::Open(target) => launch(&["xdg-open", target]),
        Task::Kde { component, action } => zbus::block_on(trigger(component, action)),
    }
}

/// Starts a program that outlives this service.
fn launch(command: &[&str]) -> Result<()> {
    let status = Command::new("systemd-run")
        .args(["--user", "--collect", "--quiet", "--"])
        .args(command)
        .stdin(Stdio::null())
        .status()
        .context("starting systemd-run")?;
    ensure!(status.success(), "systemd-run failed: {status}");
    Ok(())
}

async fn trigger(component: &str, action: &str) -> Result<()> {
    let bus = Connection::session().await?;
    let path = component_path(component);
    bus.call_method(Some(KDE), path, Some(COMPONENT_INTERFACE), "invokeShortcut", &(action,))
        .await
        .with_context(|| format!("triggering {component}/{action}"))?;
    Ok(())
}

/// KDE replaces everything but letters and digits in a component's path.
fn component_path(component: &str) -> String {
    let safe = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    format!("/component/{}", component.chars().map(safe).collect::<String>())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    #[test]
    fn every_button_has_its_own_key_in_both_lists() {
        assert_eq!(QT_KEYS.iter().collect::<BTreeSet<_>>().len(), Button::all().count());
        let hwdb = include_str!("../../../../packaging/70-aulal99.hwdb");
        let keys: BTreeMap<_, _> =
            hwdb.lines().filter_map(|l| l.strip_prefix(" KEYBOARD_KEY_")?.split_once('=')).collect();
        assert_eq!(keys.len(), 16);
        // The comments beside QT_KEYS name the key for each button.
        let source = include_str!("buttons.rs");
        let usages =
            ["62", "59", "5a", "5b", "5c", "5d", "5e", "5f", "60", "61", "63", "54", "55", "56", "57", "58"];
        for (button, usage) in Button::all().zip(usages) {
            let comment = format!("// {button}, {}\n", keys[format!("700{usage}").as_str()]);
            assert!(source.contains(&comment), "{comment}");
        }
    }

    #[test]
    fn component_paths_are_escaped_like_kde_does() {
        assert_eq!(component_path("org.kde.konsole.desktop"), "/component/org_kde_konsole_desktop");
        assert_eq!(component_path("kwin"), "/component/kwin");
    }
}
