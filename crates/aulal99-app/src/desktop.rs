// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Finds what a button can start or show: programs, icons and the desktop's own actions.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, ensure};
use aulal99::design::icon_folders;
use aulal99::service::config::Task;
use zbus::OwnedObjectPath;

/// Everything there is to choose from.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub programs: Vec<Program>,
    pub icons: Vec<String>,
    /// The name of the desktop, if it is one whose actions are known.
    pub desktop: Option<&'static str>,
    pub shortcuts: Vec<Shortcut>,
}

/// An installed program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    /// The name of its desktop file.
    pub id: String,
    pub icon: Option<String>,
}

/// Something that the desktop itself does. It works without a key of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// What the desktop calls it.
    pub name: String,
    pub action: Task,
}

impl Catalog {
    /// Takes a moment, because there are thousands of icons.
    pub fn load() -> Self {
        let mut icons = BTreeSet::new();
        for folder in icon_folders() {
            icon_names(&folder, 5, &mut icons);
        }
        let programs = programs(&program_folders(), &icons);
        let kde = zbus::block_on(kde_shortcuts()).map(|shortcuts| ("KDE", shortcuts));
        let desktop = kde.or_else(|_| niri_actions().map(|actions| ("niri", actions)));
        let (desktop, shortcuts) =
            desktop.map_or_else(|_| (None, Vec::new()), |(name, all)| (Some(name), all));
        // White ones first, because they suit the buttons best.
        let mut icons: Vec<_> = icons.into_iter().collect();
        icons.sort_by_key(|name| !name.ends_with("-symbolic"));
        Self { programs, icons, desktop, shortcuts }
    }

    pub fn program(&self, id: &str) -> Option<&Program> {
        self.programs.iter().find(|program| program.id == id)
    }
}

/// Whether every word of `query` is somewhere in the text.
pub fn matches(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(&word.to_lowercase()))
}

fn icon_names(folder: &Path, depth: usize, names: &mut BTreeSet<String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "svg" || extension == "png") {
            names.extend(path.file_stem().and_then(|name| name.to_str()).map(str::to_owned));
        } else if depth > 0 && path.is_dir() {
            icon_names(&path, depth - 1, names);
        }
    }
}

fn program_folders() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let own = env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    let shared = env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    std::iter::once(own).chain(env::split_paths(&shared)).map(|base| base.join("applications")).collect()
}

fn programs(folders: &[PathBuf], icons: &BTreeSet<String>) -> Vec<Program> {
    let mut found: Vec<Program> = Vec::new();
    // A file hides one with the same name in a later folder, even if it says that
    // the program should not be shown.
    let mut seen = BTreeSet::new();
    for folder in folders {
        let mut entries: Vec<_> = fs::read_dir(folder).into_iter().flatten().flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let Some(id) = path.file_name().and_then(|name| name.to_str()?.strip_suffix(".desktop")) else {
                continue;
            };
            if seen.insert(id.to_owned())
                && let Ok(text) = fs::read_to_string(&path)
                && let Some((name, icon)) = program(&text)
            {
                let icon = icon.and_then(|icon| known_icon(icon, icons));
                found.push(Program { name, id: id.into(), icon });
            }
        }
    }
    found.sort_by_key(|program| program.name.to_lowercase());
    found
}

/// The icon if it can be drawn: from a theme, or from the old folder for single ones.
fn known_icon(icon: String, icons: &BTreeSet<String>) -> Option<String> {
    if icons.contains(&icon) || Path::new(&icon).is_absolute() {
        return Some(icon);
    }
    let files = ["svg", "png"].map(|kind| format!("/usr/share/pixmaps/{icon}.{kind}"));
    files.into_iter().find(|file| Path::new(file).exists())
}

/// The name and icon in a desktop file, unless it should not be shown.
fn program(text: &str) -> Option<(String, Option<String>)> {
    let lines = text.lines().skip_while(|line| line.trim() != "[Desktop Entry]").skip(1);
    let entry: Vec<_> = lines.take_while(|line| !line.starts_with('[')).collect();
    let value = |key: &str| {
        entry
            .iter()
            .find_map(|line| line.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()))
    };
    let hidden = ["NoDisplay", "Hidden"].into_iter().any(|key| value(key) == Some("true"));
    (value("Type") == Some("Application") && !hidden)
        .then(|| Some((value("Name")?.to_owned(), value("Icon").map(str::to_owned))))?
}

/// KDE's global shortcuts.
async fn kde_shortcuts() -> Result<Vec<Shortcut>> {
    const KDE: &str = "org.kde.kglobalaccel";
    type Info = (String, String, String, String, String, String, Vec<i32>, Vec<i32>);
    let bus = zbus::Connection::session().await?;
    let reply = bus
        .call_method(Some(KDE), "/kglobalaccel", Some("org.kde.KGlobalAccel"), "allComponents", &())
        .await?;
    let mut found = Vec::new();
    for path in reply.body().deserialize::<Vec<OwnedObjectPath>>()? {
        let interface = Some("org.kde.kglobalaccel.Component");
        let reply = bus.call_method(Some(KDE), &path, interface, "allShortcutInfos", &()).await?;
        for (action, name, component, group, ..) in reply.body().deserialize::<Vec<Info>>()? {
            // Our own ones are the buttons themselves.
            if component != "aulal99" {
                found.push(Shortcut {
                    name: format!("{group}: {name}"),
                    action: Task::Kde { component, action },
                });
            }
        }
    }
    found.sort_by_key(|shortcut| shortcut.name.to_lowercase());
    Ok(found)
}

/// What starts the command for one of niri's actions.
pub const NIRI: &str = "niri msg action ";

/// niri's actions, as far as they need nothing more than their name.
fn niri_actions() -> Result<Vec<Shortcut>> {
    ensure!(env::var_os("NIRI_SOCKET").is_some(), "this is not niri");
    let help = |action: Option<&str>| -> Result<String> {
        let output = Command::new("niri").args(["msg", "action"]).args(action).arg("--help").output()?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let actions = niri_list(&help(None)?);
    let simple = |action: &str| help(Some(action)).is_ok_and(|help| !needs_more(&help));
    Ok(actions
        .into_iter()
        .filter(|(action, _)| simple(action))
        .map(|(action, name)| Shortcut { name, action: Task::Run(format!("{NIRI}{action}")) })
        .collect())
}

/// The names of the actions in niri's help, each with the line that explains it.
fn niri_list(help: &str) -> Vec<(String, String)> {
    let lines: Vec<_> = help.lines().skip_while(|line| *line != "Actions:").collect();
    let name =
        |line: &str| line.strip_prefix("  ").filter(|name| !name.starts_with([' ', '-'])).map(str::to_owned);
    let pairs = lines.windows(2).filter_map(|pair| Some((name(pair[0])?, pair[1].trim().to_owned())));
    pairs.filter(|(name, text)| name != "help" && !text.is_empty()).collect()
}

/// Whether this help says that something has to follow the name of the action.
fn needs_more(help: &str) -> bool {
    help.lines().find(|line| line.starts_with("Usage: ")).is_none_or(|usage| usage.contains('<'))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn programs_come_from_desktop_files() {
        let root = env::temp_dir().join(format!("aulal99-programs-{}", std::process::id()));
        let entry = |more: &str| {
            format!(
                "# x\n[Desktop Entry]\nType=Application\nName=Zed\n{more}\n[Desktop Action new]\nName=No\n"
            )
        };
        for (file, text) in [
            ("a/zed.desktop", entry("Icon=zed")),
            ("a/hidden.desktop", entry("NoDisplay=true")),
            ("a/other.txt", entry("")),
            ("b/zed.desktop", entry("Name=Older")),
            ("b/hidden.desktop", entry("Icon=/x.png")),
            ("b/app.desktop", entry("Icon=missing").replace("Zed", "app")),
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let found =
            programs(&[root.join("a"), root.join("b"), root.join("c")], &BTreeSet::from(["zed".into()]));
        fs::remove_dir_all(&root).unwrap();
        let names: Vec<_> =
            found.iter().map(|p| (p.name.as_str(), p.id.as_str(), p.icon.as_deref())).collect();
        assert_eq!(names, [("app", "app", None), ("Zed", "zed", Some("zed"))]);
    }

    #[test]
    fn a_search_needs_every_word() {
        assert!(matches("KWin: Show Desktop", "desk kwin"));
        assert!(matches("anything", ""));
        assert!(!matches("KWin: Show Desktop", "kwin firefox"));
    }

    #[test]
    fn niris_help_is_understood() {
        let help = "Perform an action\n\nUsage: niri msg action <ACTION>\n\nActions:\n  \
                    toggle-overview\n          Toggle (open/close) the Overview\n  \
                    focus-workspace\n          Focus a workspace\n  help\n          Print this\n\n\
                    Options:\n  -h, --help\n          Print help\n";
        let list = niri_list(help);
        let expected = [
            ("toggle-overview", "Toggle (open/close) the Overview"),
            ("focus-workspace", "Focus a workspace"),
        ];
        assert_eq!(list, expected.map(|(name, text)| (name.to_owned(), text.to_owned())));
        let usage = |rest: &str| needs_more(&format!("Text\n\nUsage: niri msg action x{rest}\n"));
        assert_eq!(["", " [OPTIONS]", " [OUTPUT]"].map(usage), [false; 3]);
        assert_eq!([" <INDEX>", " [OPTIONS] <NAME>", " --id <ID>"].map(usage), [true; 3]);
        assert!(needs_more("error"));
    }
}
