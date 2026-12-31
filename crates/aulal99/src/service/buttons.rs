// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What a button does on this computer.

use std::process::{Command, Stdio};

use anyhow::{Context, Result, ensure};
use zbus::Connection;

use super::config::Task;
use super::home::{Home, Orders};

const KDE: &str = "org.kde.kglobalaccel";
const COMPONENT_INTERFACE: &str = "org.kde.kglobalaccel.Component";

/// Runs a button's action.
pub fn perform(task: &Task, home: Option<&Home>, orders: &Orders) -> Result<()> {
    match task {
        Task::Run(command) => launch(&["sh", "-c", command]),
        Task::Open(target) => launch(&["xdg-open", target]),
        Task::Kde { component, action } => zbus::block_on(trigger(component, action)),
        Task::Home(deed) => {
            home.context("there is no [home-assistant] in service.toml")?.perform(deed, orders)
        }
    }
}

/// Starts a program that outlives this service.
pub fn launch(command: &[&str]) -> Result<()> {
    let status = Command::new("systemd-run")
        // The command may only start another program and end, such as xdg-open.
        .args(["--user", "--collect", "--quiet", "--property=ExitType=cgroup", "--"])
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
mod tests {
    use super::*;

    #[test]
    fn component_paths_are_escaped_like_kde_does() {
        assert_eq!(component_path("org.kde.konsole.desktop"), "/component/org_kde_konsole_desktop");
        assert_eq!(component_path("kwin"), "/component/kwin");
    }
}
