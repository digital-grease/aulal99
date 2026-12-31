// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Home Assistant: buttons that do something there.
//!
//! The address is in `service.toml`. The access token has a file of its own that only its
//! owner may read, so that the settings can be shown to others.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

/// Long enough for a slow house, short enough for a finger.
const PATIENCE: Duration = Duration::from_secs(8);

/// Where Home Assistant is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Home {
    /// Such as `https://homeassistant.local:8123`.
    pub url: String,
    /// The file with the token, unless it is `home-assistant.token` beside the settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<PathBuf>,
}

/// What a button does there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deed {
    /// Turns everything off if anything is on, and otherwise everything on.
    Switch(Vec<String>),
    /// Any action, such as `automation.trigger`, for these entities.
    Call { action: String, entities: Vec<String> },
}

fn is_name(text: &str) -> bool {
    text.split_once('.').is_some_and(|(domain, name)| {
        let plain = |text: &str| {
            !text.is_empty()
                && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        plain(domain) && plain(name)
    })
}

fn entities(text: &str) -> Result<Vec<String>, String> {
    let all: Vec<_> = text.split(',').map(|name| name.trim().to_owned()).collect();
    match all.iter().find(|name| !is_name(name)) {
        None => Ok(all),
        Some(name) => Err(format!("{name:?} is no entity of Home Assistant, such as light.kitchen")),
    }
}

impl FromStr for Deed {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (action, names) = text.trim().split_once(' ').ok_or(
            "write what to do in Home Assistant as ha:ACTION ENTITY, such as ha:automation.trigger automation.night",
        )?;
        let entities = entities(names)?;
        match action {
            "switch" => Ok(Self::Switch(entities)),
            action if is_name(action) => Ok(Self::Call { action: action.into(), entities }),
            _ => Err(format!("{action:?} is no action of Home Assistant, such as light.toggle")),
        }
    }
}

impl fmt::Display for Deed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Switch(entities) => write!(f, "switch {}", entities.join(",")),
            Self::Call { action, entities } => write!(f, "{action} {}", entities.join(",")),
        }
    }
}

#[derive(Deserialize)]
struct State {
    state: String,
    #[serde(default)]
    last_changed: String,
}

impl Home {
    /// Whether the settings make sense.
    pub fn check(&self) -> Result<()> {
        let known = self.url.starts_with("https://") || self.url.starts_with("http://");
        ensure!(known, "the address of Home Assistant has to start with https:// or http://");
        Ok(())
    }

    fn token(&self) -> Result<String> {
        let path = match &self.token {
            Some(path) => path.clone(),
            None => crate::edit::config_dir()?.join("home-assistant.token"),
        };
        read_token(&path)
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder().timeout_global(Some(PATIENCE)).build().new_agent()
    }

    fn address(&self, path: &str) -> String {
        format!("{}/api/{path}", self.url.trim_end_matches('/'))
    }

    fn state(&self, entity: &str, header: &str) -> Result<State> {
        Self::agent()
            .get(self.address(&format!("states/{entity}")))
            .header("Authorization", header)
            .call()
            .with_context(|| format!("asking Home Assistant for {entity}"))?
            .body_mut()
            .read_json()
            .context("reading Home Assistant's answer")
    }

    pub fn perform(&self, deed: &Deed, orders: &Orders) -> Result<()> {
        let (action, entities) = match deed {
            Deed::Call { action, entities } => (action.as_str(), entities),
            Deed::Switch(entities) => {
                let header = format!("Bearer {}", self.token()?);
                let states: Vec<_> =
                    entities.iter().map(|entity| self.state(entity, &header)).collect::<Result<_>>()?;
                let mut all = entities.iter().zip(&states);
                let on = all.any(|(entity, state)| state.state == "on" && !orders.ignored_by(entity, state));
                for (entity, state) in entities.iter().zip(states) {
                    orders.give(entity, !on, state.last_changed);
                }
                (if on { "homeassistant.turn_off" } else { "homeassistant.turn_on" }, entities)
            }
        };
        let (domain, service) = action.split_once('.').context("no such action")?;
        Self::agent()
            .post(self.address(&format!("services/{domain}/{service}")))
            .header("Authorization", &format!("Bearer {}", self.token()?))
            .send_json(BTreeMap::from([("entity_id", entities)]))
            .with_context(|| format!("telling Home Assistant to do {action}"))?;
        Ok(())
    }
}

/// What the buttons have switched last. A light without power can keep its last state in Home
/// Assistant. It would then count as on for good, and its button could only ever switch off.
#[derive(Debug, Default)]
pub struct Orders(Mutex<BTreeMap<String, Order>>);

#[derive(Debug)]
struct Order {
    on: bool,
    /// When the entity had changed last before the order, in Home Assistant's own words.
    changed: String,
}

impl Orders {
    fn give(&self, entity: &str, on: bool, changed: String) {
        let mut orders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        orders.insert(entity.to_owned(), Order { on, changed });
    }

    /// Whether it has not moved since it was told to. Any change since then counts again.
    fn ignored_by(&self, entity: &str, state: &State) -> bool {
        let orders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        orders
            .get(entity)
            .is_some_and(|order| order.on != (state.state == "on") && order.changed == state.last_changed)
    }
}

/// Reads the access token, and refuses a file that others can read, too.
fn read_token(path: &Path) -> Result<String> {
    let hint = || format!("reading the token for Home Assistant from {}", path.display());
    let mode = fs::metadata(path).with_context(hint)?.permissions().mode();
    let others = mode & 0o077;
    ensure!(others == 0, "others can read {0}. Change that with: chmod 600 {0}", path.display());
    let token = fs::read_to_string(path).with_context(hint)?.trim().to_owned();
    ensure!(!token.is_empty() && !token.contains(char::is_whitespace), "{} has no token", path.display());
    Ok(token)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    #[test]
    fn deeds_are_read_and_written() {
        for text in ["switch light.a,light.b_2", "automation.trigger automation.night"] {
            assert_eq!(text.parse::<Deed>().unwrap().to_string(), text);
        }
        for text in [
            "",
            "switch",
            "toggle light.a",
            "light.toggle kitchen",
            "light.toggle light.A",
            "light.toggle light.a, ",
            "light.toggle ../x.y",
        ] {
            assert!(text.parse::<Deed>().is_err(), "{text:?}");
        }
    }

    /// A house that answers each request in turn, and notes what it was asked.
    fn house(answers: &'static [&'static str]) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let asked = thread::spawn(move || {
            answers
                .iter()
                .map(|answer| {
                    let mut stream = listener.accept().unwrap().0;
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let (mut head, mut length) = (String::new(), 0);
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if let Some(size) = line.to_lowercase().strip_prefix("content-length:") {
                            length = size.trim().parse().unwrap();
                        }
                        if line.trim().is_empty() {
                            break;
                        }
                        if head.is_empty() || line.to_lowercase().starts_with("authorization") {
                            head += &line;
                        }
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    let size = answer.len();
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {size}\r\n\r\n{answer}"
                    )
                    .unwrap();
                    format!(
                        "{head}{}",
                        String::from_utf8(body).unwrap().split_whitespace().collect::<String>()
                    )
                })
                .collect()
        });
        (url, asked)
    }

    fn token(name: &str, mode: u32) -> PathBuf {
        let path = std::env::temp_dir().join(format!("aulal99-{name}-{}", std::process::id()));
        fs::write(&path, "secret\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn the_house_does_what_the_button_says() {
        let (url, asked) =
            house(&[r#"{"state":"off"}"#, r#"{"state":"on"}"#, "[]", r#"{"state":"off"}"#, "[]", "[]"]);
        let file = token("deeds", 0o600);
        let (home, orders) = (Home { url, token: Some(file.clone()) }, Orders::default());
        home.perform(&"switch light.a,light.b".parse().unwrap(), &orders).unwrap();
        home.perform(&"switch light.a".parse().unwrap(), &orders).unwrap();
        home.perform(&"automation.trigger automation.night".parse().unwrap(), &orders).unwrap();
        fs::remove_file(file).unwrap();
        let asked = asked.join().unwrap();
        assert!(asked.iter().all(|request| request.contains("Bearer secret")));
        for (request, (start, end)) in asked.iter().zip([
            ("GET /api/states/light.a ", ""),
            ("GET /api/states/light.b ", ""),
            ("POST /api/services/homeassistant/turn_off ", r#"{"entity_id":["light.a","light.b"]}"#),
            ("GET /api/states/light.a ", ""),
            ("POST /api/services/homeassistant/turn_on ", r#"{"entity_id":["light.a"]}"#),
            ("POST /api/services/automation/trigger ", r#"{"entity_id":["automation.night"]}"#),
        ]) {
            assert!(request.starts_with(start) && request.ends_with(end), "{request}");
        }
    }

    #[test]
    fn a_light_without_power_does_not_block_its_button() {
        const DEAD: &str = r#"{"state":"on","last_changed":"00:52"}"#;
        let (url, asked) = house(&[
            // The first tap switches both off, and only one of them follows.
            r#"{"state":"on","last_changed":"01:00"}"#,
            DEAD,
            "[]",
            // The second one switches on again, and the third one off.
            r#"{"state":"off","last_changed":"01:35"}"#,
            DEAD,
            "[]",
            r#"{"state":"on","last_changed":"01:36"}"#,
            DEAD,
            "[]",
            // Then it has power again, and somebody switches it on by hand, so it counts.
            r#"{"state":"off","last_changed":"01:37"}"#,
            r#"{"state":"on","last_changed":"01:40"}"#,
            "[]",
        ]);
        let file = token("dead", 0o600);
        let (home, orders) = (Home { url, token: Some(file.clone()) }, Orders::default());
        for _ in 0..4 {
            home.perform(&"switch light.a,light.b".parse().unwrap(), &orders).unwrap();
        }
        fs::remove_file(file).unwrap();
        let posts: Vec<_> = asked.join().unwrap().into_iter().filter(|a| a.starts_with("POST")).collect();
        let actions: Vec<_> = posts.iter().map(|post| post.contains("turn_on")).collect();
        assert_eq!(actions, [false, true, false, false]);
    }

    #[test]
    fn a_token_that_others_can_read_is_refused() {
        let file = token("open", 0o644);
        let home = Home { url: "http://127.0.0.1:9".into(), token: Some(file.clone()) };
        let deed = "switch light.a".parse().unwrap();
        let refusal = || format!("{:#}", home.perform(&deed, &Orders::default()).unwrap_err());
        let error = refusal();
        fs::remove_file(&file).unwrap();
        assert!(error.contains("chmod 600") && !error.contains("secret"), "{error}");
        let error = refusal();
        assert!(error.contains("reading the token for Home Assistant"), "{error}");
        assert!(Home { url: "homeassistant:8123".into(), token: None }.check().is_err());
    }
}
