// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Notices when nobody is using the computer.
//!
//! The desktop reports only that there was no input for a while, never which
//! keys were pressed. There is a common way on Wayland, but GNOME and X11 have
//! their own.

use std::env;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    Event, ExtIdleNotificationV1,
};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;
use x11rb::connection::Connection as _;
use x11rb::protocol::screensaver::ConnectionExt as _;

/// How often to ask desktops that do not tell by themselves.
const ASK: Duration = Duration::from_secs(5);

/// Keeps `away` up to date until the connection to the desktop fails.
pub fn watch(after: Duration, away: &Arc<AtomicBool>) -> Result<()> {
    // Returns at once if the desktop does not know this way.
    let result = watch_wayland(after, Arc::clone(away));
    if let Ok(idle) = gnome() {
        return ask(idle, after, away);
    }
    // Programs for X11 also run on Wayland, but only notice input to each other there.
    if env::var_os("WAYLAND_DISPLAY").is_none()
        && let Ok(idle) = x11()
    {
        return ask(idle, after, away);
    }
    result
}

/// Asks for the time since the last input again and again.
fn ask(idle: impl Fn() -> Result<Duration>, after: Duration, away: &AtomicBool) -> Result<()> {
    loop {
        away.store(idle()? >= after, Ordering::Relaxed);
        sleep(ASK);
    }
}

fn gnome() -> Result<impl Fn() -> Result<Duration>> {
    let bus = zbus::block_on(zbus::Connection::session())?;
    let idle = move || {
        let name = "org.gnome.Mutter.IdleMonitor";
        let path = "/org/gnome/Mutter/IdleMonitor/Core";
        let reply = zbus::block_on(bus.call_method(Some(name), path, Some(name), "GetIdletime", &()))?;
        Ok(Duration::from_millis(reply.body().deserialize()?))
    };
    idle()?;
    Ok(idle)
}

fn x11() -> Result<impl Fn() -> Result<Duration>> {
    let (server, screen) = x11rb::connect(None)?;
    let root = server.setup().roots.get(screen).context("no screen")?.root;
    let idle = move || {
        let info = server.screensaver_query_info(root)?.reply()?;
        Ok(Duration::from_millis(info.ms_since_user_input.into()))
    };
    idle()?;
    Ok(idle)
}

struct Watcher {
    away: Arc<AtomicBool>,
}

fn watch_wayland(after: Duration, away: Arc<AtomicBool>) -> Result<()> {
    let desktop = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Watcher>(&desktop)?;
    let handle = queue.handle();
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).context("no seat")?;
    let notifier: ExtIdleNotifierV1 =
        globals.bind(&handle, 1..=2, ()).context("the desktop does not report idle time")?;
    let after = u32::try_from(after.as_millis())?;
    // Version 2 can ignore programs that keep the screen on, such as video players.
    let _notification = if notifier.version() >= 2 {
        notifier.get_input_idle_notification(after, &seat, &handle, ())
    } else {
        notifier.get_idle_notification(after, &seat, &handle, ())
    };
    let mut watcher = Watcher { away };
    loop {
        queue.blocking_dispatch(&mut watcher)?;
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for Watcher {
    fn event(
        watcher: &mut Self,
        _: &ExtIdleNotificationV1,
        event: Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            Event::Idled => watcher.away.store(true, Ordering::Relaxed),
            Event::Resumed => watcher.away.store(false, Ordering::Relaxed),
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Watcher {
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

delegate_noop!(Watcher: ignore WlSeat);
delegate_noop!(Watcher: ExtIdleNotifierV1);

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::thread::spawn;

    use super::*;

    /// The kinds of desktop differ in how they tell.
    #[test]
    #[ignore = "needs a desktop that nobody touches for some seconds"]
    fn the_desktop_reports_when_it_is_unused() {
        let away = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&away);
        let watcher = spawn(move || watch(Duration::from_secs(1), &shared).unwrap_err().to_string());
        let mut tries = 0;
        while !away.load(Ordering::Relaxed) {
            assert!(!watcher.is_finished(), "{}", watcher.join().unwrap());
            assert!(tries < 200, "never reported as unused");
            tries += 1;
            sleep(Duration::from_millis(100));
        }
    }
}
