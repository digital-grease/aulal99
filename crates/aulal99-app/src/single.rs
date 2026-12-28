// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sees to it that there is only one window, because two would overwrite each other's
//! changes. A new one asks the old one to close, which it does unless there is something
//! to lose.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread::sleep;
use std::time::Duration;

use futures_util::Stream;
use iced::futures::channel::oneshot;
use zbus::{Connection, connection};

use crate::draw::async_channel;

const NAME: &str = "org.aulal99.App";
const PATH: &str = "/org/aulal99/App";
/// How long an old window may take to close.
const TRIES: usize = 30;
const PAUSE: Duration = Duration::from_millis(100);

/// Another window asks whether this one can close. It waits for the answer.
#[derive(Debug, Clone)]
pub struct Question(Arc<Mutex<Option<oneshot::Sender<bool>>>>);

impl Question {
    pub fn answer(&self, yes: bool) {
        if let Some(asker) = self.0.lock().unwrap_or_else(PoisonError::into_inner).take() {
            // It may have given up.
            _ = asker.send(yes);
        }
    }

    #[cfg(test)]
    pub fn new() -> (Self, oneshot::Receiver<bool>) {
        let (send, receive) = oneshot::channel();
        (Self(Arc::new(Mutex::new(Some(send)))), receive)
    }
}

struct Door<F>(F);

#[zbus::interface(name = "org.aulal99.App")]
impl<F: Fn(Question) + Send + Sync + 'static> Door<F> {
    /// Asks this window to close. Returns whether it does.
    async fn make_way(&self) -> bool {
        let (send, answer) = oneshot::channel();
        (self.0)(Question(Arc::new(Mutex::new(Some(send)))));
        answer.await.unwrap_or(false)
    }
}

/// How this window got its place.
pub enum Entry<S> {
    /// It is the only one. Keep the connection for as long as it is open.
    Alone(Connection, S),
    /// Another one has unsaved changes, so it stays.
    Occupied,
    /// There is no desktop connection, so nobody can tell.
    Unknown,
}

/// Takes the place of the only window.
pub fn enter() -> Entry<impl Stream<Item = Question> + Send + 'static> {
    let mut asked = false;
    for _ in 0..TRIES {
        let (ask, questions) = async_channel();
        let door = Door(Mutex::new(ask));
        let door = Door(move |question| door.0.lock().unwrap_or_else(PoisonError::into_inner)(question));
        // Without these two, a new window would just take the name without asking.
        let connection = connection::Builder::session()
            .allow_name_replacements(false)
            .replace_existing_names(false)
            .serve_at(PATH, door)
            .name(NAME)
            .build();
        match zbus::block_on(connection) {
            Ok(connection) => return Entry::Alone(connection, questions),
            Err(zbus::Error::NameTaken) if !asked => {
                asked = true;
                // An error means that it has just closed, or does not answer.
                if zbus::block_on(ask_to_leave()).is_ok_and(|leaves| !leaves) {
                    return Entry::Occupied;
                }
            }
            Err(zbus::Error::NameTaken) => sleep(PAUSE),
            Err(e) => {
                eprintln!("Cannot tell whether the app is open already: {e}");
                return Entry::Unknown;
            }
        }
    }
    Entry::Unknown
}

async fn ask_to_leave() -> zbus::Result<bool> {
    let bus = Connection::session().await?;
    bus.call_method(Some(NAME), PATH, Some(NAME), "MakeWay", &()).await?.body().deserialize()
}
