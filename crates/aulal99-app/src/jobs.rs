// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Work that takes a while, on a thread of its own.

use std::thread;

use anyhow::Result;
use aulal99::Event;
use iced::Task;

use crate::draw::async_channel;

/// News from a job.
#[derive(Debug, Clone)]
pub enum News {
    Event(Event),
    /// It has ended, with something to tell in both cases.
    Done(Result<String, String>),
}

/// Runs `work` and passes on what it reports.
pub fn run(work: impl FnOnce(&mut dyn FnMut(Event)) -> Result<String> + Send + 'static) -> Task<News> {
    let (tell, told) = async_channel();
    thread::spawn(move || {
        let mut shown = None;
        let result = work(&mut |event| {
            // There are thousands of steps, but only 100 are worth showing.
            if let Event::Progress { what, done, total } = event {
                let percent = done * 100 / total.max(1);
                if shown == Some((what, percent)) {
                    return;
                }
                shown = Some((what, percent));
            }
            tell(News::Event(event));
        });
        tell(News::Done(result.map_err(|e| format!("{e:#}"))));
    });
    Task::stream(told)
}

/// Runs something short that gives a single result.
pub fn once<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    let (tell, told) = async_channel();
    thread::spawn(move || tell(work()));
    Task::stream(told)
}
