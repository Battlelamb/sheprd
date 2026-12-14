//! What one chat sent, for its side rail: the latest pictures, files, and
//! links, with a way to the Library narrowed to that chat.
use super::{
    Error, model,
    model::Loaded,
    service::{self, Service},
};
use crate::{
    SheprdWindow,
    chat::{chats::ChatPane, visual::Drawn},
};
use gpui::*;
use sheprd_control_protocol::ActivityPanel;
use sheprd_library::{Filter, Item, Kind, MAX_LIMIT};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicBool},
};
use uuid::Uuid;

/// Items read for a chat: enough for the rail's rows of each shape.
const READ: usize = 24;
/// Pictures and lines shown.
pub(crate) const PICTURES: usize = 6;
pub(crate) const LINES: usize = 4;

/// What the open chats sent, by thread.
#[derive(Default)]
pub(crate) struct Rail {
    by_thread: HashMap<String, Loaded>,
    load: Option<Task<()>>,
    seen: Option<(Vec<String>, i64)>,
    /// Links whose social card was asked for, so each site is asked once.
    asked: HashSet<String>,
    /// The cards being fetched, one link after another.
    cards: Option<Task<()>>,
}

impl Rail {
    /// Whether a chat's rail draws the thumbnail of `id`.
    pub(crate) fn draws(&self, id: Uuid) -> bool {
        self.by_thread.values().any(|loaded| {
            split(&loaded.listing.items)
                .0
                .iter()
                .any(|item| item.id == id)
        })
    }
}

/// The chat's thread, which its items name.
pub(crate) fn thread(chat: &ChatPane) -> Option<String> {
    let thread = chat.session.transcript().thread.as_ref()?;
    Some(thread.id.to_string())
}

impl SheprdWindow {
    /// What `chat` sent, once read; `None` when nothing.
    pub(crate) fn chat_library(&self, chat: &ChatPane) -> Option<&Loaded> {
        self.library
            .rail
            .by_thread
            .get(&thread(chat)?)
            .filter(|loaded| !loaded.listing.items.is_empty())
    }

    /// Reads what the open chats sent again when the library or the chats
    /// changed.
    pub(super) fn poll_library_rail(&mut self, cx: &mut Context<Self>) {
        if self.library.rail.load.is_some() {
            return;
        }
        let Some((path, sequence)) = cx
            .try_global::<Service>()
            .map(|service| (service.path().to_owned(), service.generation().0))
        else {
            return;
        };
        let mut threads: Vec<String> = self.chats.panes().filter_map(thread).collect();
        threads.sort();
        threads.dedup();
        let wanted = (threads, sequence);
        if self.library.rail.seen.as_ref() == Some(&wanted) {
            return;
        }
        let threads = wanted.0.clone();
        self.library.rail.seen = Some(wanted);
        let known: HashMap<_, _> = self
            .library
            .rail
            .by_thread
            .values()
            .flat_map(|loaded| loaded.thumbs.clone())
            .collect();
        let read = cx.background_executor().spawn(async move {
            threads
                .into_iter()
                .map(|thread| {
                    let filter = Filter {
                        session: Some(thread.clone()),
                        ..Filter::default()
                    };
                    Ok((thread, model::read(&path, &filter, READ, &known)?))
                })
                .collect::<Result<HashMap<_, _>, Error>>()
        });
        self.library.rail.load = Some(cx.spawn(async move |this, cx| {
            let loaded = read.await;
            let _ = this.update(cx, |this, cx| {
                this.library.rail.load = None;
                match loaded {
                    Ok(loaded) => {
                        this.library.rail.by_thread = loaded;
                        this.fetch_link_cards(cx);
                    }
                    // Tried again when the library changes.
                    Err(error) => tracing::debug!(%error, "a chat's library was not read"),
                }
                cx.notify();
            });
        }));
    }

    /// Fetches the social cards of the links the rails show without one,
    /// when `[chat] link_previews` allows; the library's change then
    /// redraws them.
    fn fetch_link_cards(&mut self, cx: &mut Context<Self>) {
        if !self.config.chat.link_previews || self.library.rail.cards.is_some() {
            return;
        }
        let Some(path) = cx
            .try_global::<Service>()
            .map(|service| service.path().to_owned())
        else {
            return;
        };
        let rail = &mut self.library.rail;
        let mut urls: Vec<String> = rail
            .by_thread
            .values()
            .flat_map(|loaded| split(&loaded.listing.items).1)
            .filter(|item| item.kind == Kind::Link && !item.has_thumb)
            .filter_map(|item| item.url.clone())
            .filter(|url| !rail.asked.contains(url))
            .collect();
        urls.sort();
        urls.dedup();
        if urls.is_empty() {
            return;
        }
        rail.asked.extend(urls.iter().cloned());
        let fetch = cx.background_executor().spawn(async move {
            for url in urls {
                let kept = super::card::fetch(&url)
                    .map_err(Error::from)
                    .and_then(|picture| {
                        sheprd_library::Library::open(&path)?
                            .show_link(&url, &picture)
                            .map_err(Error::from)
                    });
                if let Err(error) = kept {
                    tracing::debug!(%error, "a link's social card was not kept");
                }
            }
        });
        rail.cards = Some(cx.spawn(async move |this, cx| {
            fetch.await;
            let _ = this.update(cx, |this, cx| {
                this.library.rail.cards = None;
                // Links the rails gained meanwhile.
                this.fetch_link_cards(cx);
            });
        }));
    }

    /// Reads the latest pictures `thread` sent, more than the rail holds.
    pub(crate) fn read_chat_pictures(
        &self,
        thread: String,
        cx: &App,
    ) -> Option<Task<Result<Loaded, Error>>> {
        let path = cx.try_global::<Service>()?.path().to_owned();
        let known = self
            .library
            .rail
            .by_thread
            .get(&thread)
            .map(|loaded| loaded.thumbs.clone())
            .unwrap_or_default();
        let filter = Filter {
            kind: Some(Kind::Media),
            session: Some(thread),
            ..Filter::default()
        };
        Some(
            cx.background_executor()
                .spawn(async move { model::read(&path, &filter, MAX_LIMIT, &known) }),
        )
    }

    /// Reads the picture `item` at its full size, from its own machine when
    /// it is not here.
    pub(crate) fn read_library_picture(
        &self,
        item: &Item,
        cancelled: Arc<AtomicBool>,
        cx: &App,
    ) -> Option<Task<Result<Drawn, Error>>> {
        let service = cx.try_global::<Service>()?;
        let (path, remotes) = (service.path().to_owned(), service.remotes());
        let item = item.clone();
        Some(
            cx.background_executor()
                .spawn(async move { service::picture(&path, &remotes, &item, &cancelled) }),
        )
    }

    /// The Library, showing only what `thread` sent.
    pub(crate) fn open_chat_library(
        &mut self,
        thread: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_activity_panel(ActivityPanel::Library, window, cx);
        self.ensure_library_page(cx);
        self.filter_library(cx, |filter| {
            *filter = Filter {
                session: Some(thread),
                ..Filter::default()
            };
        });
    }
}

/// The items drawn as cards, pictures and pages, and those drawn as lines.
pub(crate) fn split(items: &[Item]) -> (Vec<&Item>, Vec<&Item>) {
    let (pictures, lines): (Vec<&Item>, Vec<&Item>) = items
        .iter()
        .partition(|item| matches!(item.kind, Kind::Media | Kind::Mockup));
    (
        pictures.into_iter().take(PICTURES).collect(),
        lines.into_iter().take(LINES).collect(),
    )
}
