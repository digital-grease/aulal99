// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! An icon in the system tray that tells the battery level and opens the app. Also
//! warns before the battery is empty.

use std::collections::HashMap;
use std::env;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ksni::menu::{MenuItem, StandardItem};
use ksni::{Category, Handle, Status, ToolTip, Tray, TrayMethods};
use l99_link::{Keyboard, LinkError, is_wired, screen_connection};

use super::{RETRY, Shared, buttons, in_music, lock};

const NAME: &str = "AULA L99";
const LOOK: Duration = Duration::from_secs(1);
/// The live data reads the battery level every few seconds. Without it, ask this often.
const OLD: Duration = Duration::from_mins(2);
/// Warn at these levels, once each.
const LOW: [u8; 2] = [20, 10];

/// What is known about the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Unknown,
    Wired,
    Wireless(u8),
    Silent,
}

impl State {
    fn text(self) -> String {
        match self {
            Self::Unknown => "Looking for the keyboard".into(),
            Self::Wired => "Wired mode".into(),
            Self::Wireless(battery) => format!("2.4G, battery {battery}%"),
            Self::Silent => "Asleep, off or not on 2.4G".into(),
        }
    }

    const fn is_low(self) -> bool {
        matches!(self, Self::Wireless(battery) if battery <= LOW[0])
    }
}

struct Icon(State);

impl Tray for Icon {
    fn id(&self) -> String {
        "aulal99".into()
    }

    fn category(&self) -> Category {
        Category::Hardware
    }

    fn title(&self) -> String {
        format!("{NAME}: {}", self.0.text())
    }

    fn icon_name(&self) -> String {
        "input-keyboard-symbolic".into()
    }

    fn attention_icon_name(&self) -> String {
        "battery-low-symbolic".into()
    }

    fn status(&self) -> Status {
        if self.0.is_low() { Status::NeedsAttention } else { Status::Active }
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: NAME.into(), description: self.0.text(), ..ToolTip::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        open_app();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let state = StandardItem { label: self.0.text(), enabled: false, ..StandardItem::default() };
        let open = StandardItem {
            label: format!("Open {NAME}"),
            icon_name: "aulal99".into(),
            activate: Box::new(|_: &mut Self, _| open_app()),
            ..StandardItem::default()
        };
        vec![state.into(), MenuItem::Separator, open.into()]
    }
}

/// Starts the app that is installed next to this program.
fn open_app() {
    let beside = env::current_exe().ok().map(|program| program.with_file_name("aulal99-app"));
    let program = beside.filter(|path| path.exists());
    let program = program.as_deref().and_then(Path::to_str).unwrap_or("aulal99-app");
    if let Err(e) = buttons::launch(&[program]) {
        eprintln!("Cannot open the app: {e:#}");
    }
}

/// Decides when to warn about the battery.
#[derive(Default)]
struct Warning {
    /// The lowest level that was warned about.
    told: Option<u8>,
}

impl Warning {
    /// Whether to warn now. `charging` means that the cable is in.
    fn is_due(&mut self, battery: u8, charging: bool) -> bool {
        // A little above the level, because it can go up and down by itself.
        if charging || battery > LOW[0] + 5 {
            self.told = None;
            return false;
        }
        let level = LOW.into_iter().rev().find(|level| battery <= *level);
        let due = level.is_some_and(|level| self.told.is_none_or(|told| level < told));
        if due {
            self.told = level;
        }
        due
    }
}

/// Shows the icon for as long as the settings say so.
pub fn show(shared: &Shared) {
    let mut icon: Option<(Handle<Icon>, State)> = None;
    let mut warning = Warning::default();
    let mut asked: Option<Instant> = None;
    let mut reported = false;
    loop {
        let state = look(shared, &mut asked);
        if let State::Wireless(battery) = state
            && warning.is_due(battery, screen_connection().is_some())
            && let Err(e) = zbus::block_on(warn(battery))
        {
            eprintln!("Cannot warn about the battery: {e:#}");
        }
        let wanted = lock(&shared.config).tray;
        match &mut icon {
            Some((handle, _)) if !wanted || handle.is_stopped() => {
                _ = handle.shutdown();
                icon = None;
            }
            Some((handle, shown)) if *shown != state => {
                _ = zbus::block_on(handle.update(|icon| icon.0 = state));
                *shown = state;
            }
            None if wanted => {
                // The panel may start later than this service.
                match zbus::block_on(Icon(state).assume_sni_available(true).spawn()) {
                    Ok(handle) => icon = Some((handle, state)),
                    Err(e) => {
                        if !reported {
                            eprintln!("Cannot show an icon in the system tray: {e}");
                            reported = true;
                        }
                        sleep(RETRY);
                    }
                }
            }
            _ => {}
        }
        sleep(LOOK);
    }
}

/// What is known about the keyboard now. Asks it only if nothing else does, and never
/// while nobody is there, because that would keep it awake.
fn look(shared: &Shared, asked: &mut Option<Instant>) -> State {
    if is_wired() {
        return State::Wired;
    }
    let battery = *lock(&shared.battery);
    let old = battery.is_none_or(|(_, time)| time.elapsed() > OLD);
    let live = lock(&shared.config).live.enabled;
    let away = shared.away.load(Ordering::Relaxed);
    if old && !live && !away && !in_music(shared) && asked.is_none_or(|asked| asked.elapsed() > OLD) {
        *asked = Some(Instant::now());
        let result = Keyboard::open();
        shared.silent.store(matches!(result, Err(LinkError::Asleep)), Ordering::Relaxed);
        if let Ok(keyboard) = result {
            shared.learn_battery(&keyboard);
        }
    }
    if shared.silent.load(Ordering::Relaxed) {
        return State::Silent;
    }
    lock(&shared.battery).map_or(State::Unknown, |(percent, _)| State::Wireless(percent))
}

async fn warn(battery: u8) -> Result<()> {
    let text = format!("The keyboard's battery is at {battery}%. Plug the cable in to charge it.");
    notify("battery-low", &text, -1).await
}

/// Shows a notification, for so many milliseconds or as long as the desktop likes.
pub async fn notify(icon: &str, text: &str, time: i32) -> Result<()> {
    let bus = zbus::Connection::session().await?;
    let (actions, hints) = (Vec::<&str>::new(), HashMap::<&str, zbus::Variant<'_>>::new());
    let message = (NAME, 0_u32, icon, NAME, text, actions, hints, time);
    let service = "org.freedesktop.Notifications";
    bus.call_method(Some(service), "/org/freedesktop/Notifications", Some(service), "Notify", &message)
        .await
        .context("showing a notification")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_battery_warning_comes_once_for_each_level() {
        let mut warning = Warning::default();
        let levels = [100, 30, 21, 20, 19, 20, 11, 10, 9, 1];
        let due: Vec<u8> = levels.into_iter().filter(|battery| warning.is_due(*battery, false)).collect();
        assert_eq!(due, [20, 10]);
        assert!(!warning.is_due(9, true), "it is charging");
        assert!(warning.is_due(9, false), "the cable was pulled out too early");
        assert!(!warning.is_due(15, false), "10 was already told");
        assert!(!warning.is_due(26, false));
        assert!(warning.is_due(18, false));
    }

    #[test]
    fn the_icon_tells_the_state() {
        let texts = [State::Unknown, State::Wired, State::Wireless(80), State::Wireless(20), State::Silent]
            .map(|state| (Icon(state).title(), state.is_low()));
        let expected = [
            ("AULA L99: Looking for the keyboard", false),
            ("AULA L99: Wired mode", false),
            ("AULA L99: 2.4G, battery 80%", false),
            ("AULA L99: 2.4G, battery 20%", true),
            ("AULA L99: Asleep, off or not on 2.4G", false),
        ];
        assert_eq!(texts, expected.map(|(text, low)| (text.to_owned(), low)));
        assert_eq!(Icon(State::Wired).menu().len(), 3);
    }

    #[test]
    #[ignore = "shows a notification on the desktop"]
    #[allow(clippy::unwrap_used)]
    fn a_warning_can_be_shown() {
        zbus::block_on(warn(20)).unwrap();
    }
}
