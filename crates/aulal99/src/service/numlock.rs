// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Keeps Num Lock in step with the screen.
//!
//! It is off while one of our own pages is open. The page turns it off and on
//! again itself, but if the screen starts anew while it is open, it is back at the
//! Home page with Num Lock still off. KDE tells whether Num Lock is on, and presses
//! the key for us. No other key is read or pressed.

use std::time::Duration;

use anyhow::{Context, Result};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;
use wayland_protocols_plasma::keystate::client::org_kde_kwin_keystate::{Event, OrgKdeKwinKeystate};

/// Num Lock's number in KDE's list of states, and as a key.
const STATE: u32 = 1;
const KEY: u32 = 69;

/// Turns Num Lock on. Returns whether it was off.
pub fn turn_on() -> Result<bool> {
    press_if(Some(false))
}

/// Presses Num Lock if it is in this state.
fn press_if(wanted: Option<bool>) -> Result<bool> {
    let desktop = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Lock>(&desktop)?;
    let handle = queue.handle();
    let states: OrgKdeKwinKeystate =
        globals.bind(&handle, 1..=1, ()).context("the desktop does not tell about Num Lock")?;
    let keys: OrgKdeKwinFakeInput =
        globals.bind(&handle, 4..=4, ()).context("the desktop does not let programs press keys")?;
    let mut lock = Lock { on: None };
    states.fetchStates();
    queue.roundtrip(&mut lock)?;
    if lock.on.is_none() || lock.on != wanted {
        return Ok(false);
    }
    keys.authenticate("aulal99".into(), "Num Lock belongs on after the keyboard has started".into());
    keys.keyboard_key(KEY, 1);
    keys.keyboard_key(KEY, 0);
    queue.roundtrip(&mut lock)?;
    Ok(true)
}

struct Lock {
    on: Option<bool>,
}

impl Dispatch<OrgKdeKwinKeystate, ()> for Lock {
    fn event(
        lock: &mut Self,
        _: &OrgKdeKwinKeystate,
        event: Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Event::StateChanged { key, state } = event
            && key == STATE
        {
            lock.on = Some(state != 0);
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Lock {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Lock: ignore OrgKdeKwinFakeInput);

/// What is known about the keyboard at some moment.
#[derive(Debug, Clone, Default)]
pub struct Moment {
    /// The screen's connection over the cable, if there is one.
    pub cable: Option<String>,
    /// The keyboard does not answer on 2.4G.
    pub silent: bool,
    /// How long nobody has used the computer.
    pub unused: Duration,
    /// How long the keyboard waits before it sleeps, unless it never does.
    pub sleeps_after: Option<Duration>,
}

/// Notices when the screen turns off. When it starts again, it shows the Home page.
#[derive(Default)]
pub struct Watch {
    cable: Option<String>,
    off: bool,
}

impl Watch {
    /// Whether the screen has turned off since the last time.
    pub fn turned_off(&mut self, now: Moment) -> bool {
        if now.cable.is_some() || self.cable.is_some() {
            // The cable tells it at once and for certain.
            let changed = self.cable.is_some() && self.cable != now.cable;
            self.cable = now.cable;
            self.off = false;
            return changed;
        }
        let off = now.silent || now.sleeps_after.is_some_and(|after| now.unused >= after);
        let turned_off = off && !self.off;
        self.off = off;
        turned_off
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_new_connection_means_that_the_screen_started_again() {
        let mut watch = Watch::default();
        let mut cable = |number: Option<&str>| {
            // The radio is silent in wired mode, which means nothing here.
            watch.turned_off(Moment { cable: number.map(Into::into), silent: true, ..Moment::default() })
        };
        assert_eq!(["5", "5", "6", "6"].map(|number| cable(Some(number))), [false, false, true, false]);
        assert_eq!([None, Some("7"), Some("7")].map(cable), [true, false, false]);
    }

    #[test]
    fn without_the_cable_silence_and_long_breaks_count() {
        let mut watch = Watch::default();
        let mut after = |silent, minutes| {
            let sleeps_after = Some(Duration::from_mins(5));
            watch.turned_off(Moment {
                cable: None,
                silent,
                unused: Duration::from_mins(minutes),
                sleeps_after,
            })
        };
        assert_eq!(
            [(false, 0), (true, 0), (true, 0), (false, 0)].map(|(s, m)| after(s, m)),
            [false, true, false, false]
        );
        assert_eq!(
            [(false, 4), (false, 5), (true, 6), (false, 0)].map(|(s, m)| after(s, m)),
            [false, true, false, false]
        );
        assert!(!watch.turned_off(Moment { unused: Duration::from_hours(9), ..Moment::default() }));
    }

    #[test]
    #[ignore = "needs KDE, and turns Num Lock off for a moment"]
    fn num_lock_can_be_turned_on() {
        turn_on().unwrap();
        assert!(!turn_on().unwrap(), "it was not on");
        assert!(press_if(Some(true)).unwrap());
        assert!(turn_on().unwrap(), "it was not off");
        assert!(!turn_on().unwrap(), "it is not on again");
    }
}
