// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Work that takes a while, on a thread of its own.

use std::thread;

use anyhow::Result;
use aulal99::Event;
use futures_util::StreamExt as _;
use futures_util::stream;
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
    on_a_thread(move |tell| {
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
    })
}

/// Runs something short that gives a single result.
pub fn once<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    on_a_thread(move |tell| tell(work()))
}

/// Starts only when the running app gets to it. Tests just drop the task, so they never
/// reach the keyboard.
fn on_a_thread<T: Send + 'static>(work: impl FnOnce(&dyn Fn(T)) + Send + 'static) -> Task<T> {
    Task::stream(
        stream::once(async move {
            let (tell, told) = async_channel();
            thread::spawn(move || work(&tell));
            told
        })
        .flatten(),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use iced_test::runtime::Action;

    use super::*;

    static STARTED: AtomicBool = AtomicBool::new(false);

    #[test]
    fn a_job_that_nobody_runs_never_starts() {
        drop(once(|| STARTED.store(true, Ordering::Relaxed)));
        thread::sleep(std::time::Duration::from_millis(50));
        assert!(!STARTED.load(Ordering::Relaxed));
    }

    #[test]
    fn progress_is_passed_on_in_steps_of_one_percent() {
        let job = run(|report| {
            for done in 1..=1000 {
                report(Event::Progress { what: "Writing", done, total: 1000 });
            }
            report(Event::Note("almost".into()));
            anyhow::bail!("no")
        });
        let stream = iced_test::runtime::task::into_stream(job).unwrap();
        let news: Vec<_> = iced::futures::executor::block_on(stream.collect());
        // From 0 to 100 percent, the note, and the end.
        assert_eq!(news.len(), 101 + 2);
        let last = news.into_iter().last();
        assert!(matches!(last, Some(Action::Output(News::Done(Err(problem)))) if problem == "no"));
    }
}
