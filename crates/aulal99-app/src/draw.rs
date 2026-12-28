// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Draws pages and icons on a thread of its own, so that the window stays quick.

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::thread;

use aulal99::design::Painter;
use aulal99::layout::Layout;
use futures_util::Stream;
use futures_util::stream;
use iced::widget::image::Handle;
use l99_proto::resource::Art;

const ICON: usize = 40;

/// What to draw.
#[derive(Debug)]
pub enum Request {
    /// One page. Only the newest request for a page counts.
    Page(usize, Box<Layout>),
    /// An icon or picture for the list and the button's settings.
    Icon(String),
}

/// What was drawn.
#[derive(Debug, Clone)]
pub enum Reply {
    Page(usize, Result<Handle, String>),
    Icon(String, Option<Handle>),
}

pub fn picture(art: &Art) -> Handle {
    let size = |value| u32::try_from(value).unwrap_or(0);
    Handle::from_rgba(size(art.width), size(art.height), art.pixels.concat())
}

/// Starts the thread. It ends when the sender is dropped.
pub fn start() -> (mpsc::Sender<Request>, impl Stream<Item = Reply> + Send + 'static) {
    let (ask, asked) = mpsc::channel();
    let (tell, told) = async_channel();
    thread::spawn(move || {
        let painter = Painter::new();
        while let Ok(first) = asked.recv() {
            let mut pages = BTreeMap::new();
            let mut icons = Vec::new();
            for request in std::iter::once(first).chain(asked.try_iter()) {
                match request {
                    Request::Page(index, layout) => _ = pages.insert(index, layout),
                    Request::Icon(name) => icons.push(name),
                }
            }
            let pages = pages.into_iter().filter(|(index, layout)| *index < layout.pages.len()).map(
                |(index, layout)| {
                    Reply::Page(
                        index,
                        painter
                            .preview(&layout, index)
                            .map(|art| picture(&art))
                            .map_err(|e| format!("{e:#}")),
                    )
                },
            );
            for reply in pages {
                tell(reply);
            }
            for name in icons {
                let icon = painter.icon(&name, ICON).ok().map(|art| picture(&art));
                tell(Reply::Icon(name, icon));
            }
        }
    });
    (ask, told)
}

/// Passes values from a thread to the window.
pub fn async_channel<T: Send + 'static>()
-> (impl Fn(T) + Send + 'static, impl Stream<Item = T> + Send + 'static) {
    let (sender, receiver) = iced::futures::channel::mpsc::unbounded();
    // Sending fails only after the window is gone.
    let send = move |value| _ = sender.unbounded_send(value);
    (
        send,
        stream::unfold(receiver, async |mut receiver| {
            use futures_util::StreamExt as _;
            receiver.next().await.map(|value| (value, receiver))
        }),
    )
}
