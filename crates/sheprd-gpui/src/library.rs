//! Library: what people and agents sent each other in every chat on this
//! computer and the ones it is connected to (`sheprd_library`), as a section
//! of the activity bar and, for one chat, a section of its side rail.
//!
//! [`service::Service`] pulls the connected machines' libraries and
//! publishes a sequence; a window showing the section reads a page of items
//! off the UI thread when that, the filter, or the scroll position asks for
//! one. Drawing reads what was prepared. A copy is fetched from its own
//! machine only when someone opens, saves, or copies it.
// i18n: migrated

mod card;
mod error;
mod inspector;
pub(crate) mod model;
mod purge;
mod rail;
pub(crate) mod sample;
pub(crate) mod service;
mod view;
mod viewer;

#[cfg(feature = "integration-test")]
pub(crate) mod native;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub(crate) use error::Error;
pub(crate) use inspector::line;
pub(crate) use purge::Purge;
pub(crate) use rail::{split, thread};
pub(crate) use view::{badge, kind_icon, label, tile};
pub(crate) use viewer::release_picture;

use crate::{
    SheprdWindow,
    dropdown::Dropdown,
    i18n::fl,
    search_input::{self, SearchInput},
    window::{FileLink, Flash},
};
use gpui::{prelude::*, *};
use model::{Loaded, PAGE, Row};
use service::Service;
use sheprd_control_protocol::ActivityPanel;
use sheprd_library::{Filter, Item, Kind};
use std::{collections::HashSet, path::PathBuf, sync::Arc};
use uuid::Uuid;

/// Whether the viewer can draw `item`; a video or another format opens in
/// its own program.
pub(crate) fn drawable(item: &Item) -> bool {
    item.kind == Kind::Media
        && matches!(
            item.mime.as_deref(),
            Some("image/gif" | "image/jpeg" | "image/png" | "image/webp")
        )
}

/// Only a refresh reads from the beginning. Paging continues after the
/// last row, even when the viewer has to skip whole pages of non-images.
#[derive(Clone, Copy)]
enum Read {
    Refresh(usize),
    Older(i64, Uuid),
}

/// Cards kept decoded on either side of the ones in view.
const KEPT_ITEMS: usize = 80;
/// How near the end of what is loaded the list may scroll before more loads.
const AHEAD: usize = 6;

/// What a file is wanted for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Open,
    Save,
    Copy,
}

/// Which filter's list is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choosing {
    Author,
    Host,
    Repository,
}

/// The section's own state, made the first time it shows.
pub(crate) struct Page {
    pub(crate) search: Entity<SearchInput>,
    pub(crate) filter: Filter,
    /// Cards without captions, as many as fit.
    pub(crate) compact: bool,
    pub(crate) choosing: Option<(Choosing, Dropdown)>,
    pub(crate) columns: usize,
    pub(crate) list: ListState,
    /// `None` until the first page is read.
    pub(crate) loaded: Option<Loaded>,
    pub(crate) failed: Option<String>,
    pub(crate) rows: Vec<Row>,
    pub(crate) selected: Option<Uuid>,
    /// The selected item was picked, which shows it in a narrow window.
    pub(crate) inspecting: bool,
    /// Indices in listing order, excluding videos and other cards.
    pictures: Vec<usize>,
    media_loaded: usize,
    laid_out: usize,
    viewer: Option<viewer::Viewer>,
    load: Option<Task<()>>,
    /// Something asked for a read while one was running.
    stale: bool,
    /// Items in view, whose pictures stay decoded.
    visible: HashSet<Uuid>,
    _changed: Subscription,
}

impl Page {
    pub(crate) fn items(&self) -> &[Item] {
        self.loaded
            .as_ref()
            .map_or(&[], |loaded| &loaded.listing.items)
    }

    pub(crate) fn selected_item(&self) -> Option<&Item> {
        let id = self.selected?;
        self.items().iter().find(|item| item.id == id)
    }

    fn keep_thumbnails(&mut self, visible: HashSet<Uuid>, cx: &mut App) {
        let gone: Vec<Arc<Image>> = self
            .visible
            .difference(&visible)
            .filter_map(|id| self.loaded.as_ref()?.thumbs.get(id).cloned())
            .collect();
        self.visible = visible;
        for image in gone {
            image.remove_asset(cx);
        }
    }

    fn index_pictures(&mut self, start: usize) {
        if start == 0 {
            self.pictures.clear();
            self.media_loaded = 0;
        }
        if let Some(loaded) = &self.loaded {
            for (index, item) in loaded.listing.items.iter().enumerate().skip(start) {
                if item.kind == Kind::Media {
                    self.media_loaded += 1;
                    if drawable(item) {
                        self.pictures.push(index);
                    }
                }
            }
        }
    }

    fn relay(&mut self) {
        self.laid_out = self.items().len();
        self.rows = model::rows(self.items(), self.columns);
        self.list.reset(self.rows.len());
    }
}

/// The Library in a window.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) page: Option<Page>,
    pub(crate) rail: rail::Rail,
    /// The item a file is being fetched for, here or from a chat's rail.
    pub(crate) fetching: Option<(Uuid, Act)>,
    /// The picture read for the Library or a chat, one at a time.
    pub(crate) picture: Option<crate::chat::view::viewer::Reading>,
    /// The library as the page last read it.
    seen: Option<(i64, u64)>,
}

impl SheprdWindow {
    pub(crate) fn ensure_library_page(&mut self, cx: &mut Context<Self>) {
        let (font, theme) = (self.config.ui.clone(), self.theme.clone());
        if let Some(page) = &self.library.page {
            page.search
                .update(cx, |input, cx| input.set_appearance(font, theme, cx));
            return;
        }
        let search = cx.new(|cx| {
            let mut input = SearchInput::new(cx);
            input.set_placeholder_with(|| fl!("library-search"), cx);
            input.set_appearance(font, theme, cx);
            input.set_frameless(cx);
            input
        });
        let changed = cx.subscribe(&search, |this, search, _: &search_input::Changed, cx| {
            let query = search.read(cx).text().to_owned();
            this.filter_library(cx, |filter| filter.query = query);
        });
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        let view = cx.entity().downgrade();
        list.set_scroll_handler(move |event, window, cx| {
            let range = event.visible_range.clone();
            let view = view.clone();
            // The list is borrowed until its handler returns.
            window.defer(cx, move |_, cx| {
                let _ = view.update(cx, |this, cx| this.library_scrolled(range, cx));
            });
        });
        self.library.page = Some(Page {
            search,
            filter: Filter::default(),
            compact: false,
            choosing: None,
            columns: 1,
            list,
            loaded: None,
            failed: None,
            rows: Vec::new(),
            selected: None,
            inspecting: false,
            pictures: Vec::new(),
            media_loaded: 0,
            laid_out: 0,
            viewer: None,
            load: None,
            stale: false,
            visible: HashSet::new(),
            _changed: changed,
        });
        self.load_library(PAGE, cx);
        cx.notify();
    }

    /// Runs every window tick: reads again when the library changed, while
    /// the section or a chat's rail shows it.
    pub(crate) fn poll_library(&mut self, cx: &mut Context<Self>) {
        self.poll_library_rail(cx);
        if self.activity_section() != Some(ActivityPanel::Library) || self.mod_app().is_some() {
            self.close_library_viewer(cx);
            return;
        }
        self.ensure_library_page(cx);
        let Some(generation) = cx.try_global::<Service>().map(Service::generation) else {
            return;
        };
        if self.library.seen != Some(generation) {
            self.library.seen = Some(generation);
            let shown = self
                .library
                .page
                .as_ref()
                .map_or(PAGE, |page| page.items().len().max(PAGE));
            self.load_library(shown, cx);
        }
    }

    /// Changes what is listed, which starts again from the newest.
    pub(crate) fn filter_library(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Filter),
    ) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let before = page.filter.clone();
        change(&mut page.filter);
        page.choosing = None;
        page.inspecting = false;
        if page.filter != before {
            page.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
            self.close_library_viewer(cx);
            self.load_library(PAGE, cx);
        }
        cx.notify();
    }

    /// Reads `count` items. What is listed stays until they arrive, so a
    /// change never blanks the page.
    fn load_library(&mut self, count: usize, cx: &mut Context<Self>) {
        self.read_library(Read::Refresh(count), cx);
    }

    fn load_older_library_items(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.library.page else {
            return;
        };
        if page.load.is_some() || page.failed.is_some() {
            return;
        }
        if let Some(loaded) = &page.loaded
            && loaded.listing.more
            && let Some(last) = loaded.listing.items.last()
        {
            self.read_library(Read::Older(last.at, last.id), cx);
        }
    }

    fn read_library(&mut self, request: Read, cx: &mut Context<Self>) {
        let path = cx
            .try_global::<Service>()
            .map(|service| service.path().to_owned());
        let Some(page) = &mut self.library.page else {
            return;
        };
        let Some(path) = path else {
            page.loaded.get_or_insert_default();
            return;
        };
        if page.load.is_some() {
            page.stale = true;
            return;
        }
        let wanted = page.filter.clone();
        let mut filter = wanted.clone();
        let (count, known) = match request {
            Read::Refresh(count) => (
                count,
                page.loaded
                    .as_ref()
                    .map(|loaded| loaded.thumbs.clone())
                    .unwrap_or_default(),
            ),
            Read::Older(at, id) => {
                filter.before = Some((at, id));
                (PAGE, Default::default())
            }
        };
        let read = cx
            .background_executor()
            .spawn(async move { model::read(&path, &filter, count, &known) });
        page.load = Some(cx.spawn(async move |this, cx| {
            let loaded = read.await;
            let _ = this.update(cx, |this, cx| {
                let Some(page) = &mut this.library.page else {
                    return;
                };
                page.load = None;
                // A filter changed meanwhile asks again and keeps the rest.
                if page.filter == wanted {
                    match loaded {
                        Ok(loaded) => match request {
                            Read::Refresh(_) => this.show_library(loaded, cx),
                            Read::Older(at, id) => this.append_library((at, id), loaded, cx),
                        },
                        Err(error) => page.failed = Some(error.to_string()),
                    }
                }
                // The same list read again keeps its length, or a change
                // would take what was scrolled to away.
                let again = this.library.page.as_mut().and_then(|page| {
                    let stale = std::mem::take(&mut page.stale);
                    if page.filter != wanted {
                        Some(PAGE)
                    } else {
                        stale.then(|| page.items().len().max(PAGE))
                    }
                });
                if let Some(count) = again {
                    this.load_library(count, cx);
                }
                cx.notify();
            });
        }));
    }

    /// Append only if the cursor still belongs to the visible results.
    fn append_library(&mut self, cursor: (i64, Uuid), older: Loaded, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let Some(current) = &mut page.loaded else {
            return;
        };
        if current.listing.items.last().map(|item| (item.at, item.id)) != Some(cursor) {
            return;
        }
        let start = current.listing.items.len();
        current.listing.more = older.listing.more;
        current.listing.items.extend(older.listing.items);
        current.thumbs.extend(older.thumbs);
        page.index_pictures(start);
        if page.viewer.is_some() {
            self.prepare_library_strip(cx);
        } else {
            let top = page.list.logical_scroll_top();
            page.relay();
            page.list.scroll_to(top);
        }
    }

    /// Lists `loaded`, keeping the place scrolled to and the item selected.
    pub(crate) fn show_library(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let top = page.list.logical_scroll_top();
        if let Some(old) = page.loaded.replace(loaded) {
            let kept = page.loaded.as_ref().map(|loaded| &loaded.thumbs);
            for (id, image) in old.thumbs {
                if kept.is_none_or(|kept| !kept.contains_key(&id)) {
                    image.remove_asset(cx);
                }
            }
        }
        page.failed = None;
        page.index_pictures(0);
        page.relay();
        page.list.scroll_to(top);
        if page.selected_item().is_none() {
            page.selected = page.items().first().map(|item| item.id);
            self.close_library_viewer(cx);
        } else {
            self.refresh_library_viewer(cx);
        }
        cx.notify();
    }

    /// Cards fit the width: lays the rows out again when their number does.
    pub(super) fn lay_out_library(&mut self, width: f32, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let columns = model::columns(width, page.compact);
        if columns != page.columns {
            page.columns = columns;
            page.relay();
            cx.notify();
        }
    }

    pub(super) fn set_library_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.library.page {
            page.compact = compact;
            // The next layout counts the columns again.
            cx.notify();
        }
    }

    /// Loads what comes next near the end, and lets go of the decoded
    /// pictures far from what shows.
    fn library_scrolled(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let near_end = range.end + AHEAD >= page.rows.len();
        let shown = model::items_in(&page.rows, range);
        let (Some(first), Some(last)) = (shown.iter().min(), shown.iter().max()) else {
            return;
        };
        let items = page.items();
        let kept = first.saturating_sub(KEPT_ITEMS)..(last + KEPT_ITEMS).min(items.len());
        let visible: HashSet<Uuid> = items[kept].iter().map(|item| item.id).collect();
        page.keep_thumbnails(visible, cx);
        if near_end && page.viewer.is_none() {
            self.load_older_library_items(cx);
        }
    }

    pub(crate) fn select_library_item(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.library.page {
            page.selected = Some(id);
            page.inspecting = true;
            cx.notify();
        }
    }

    /// Opens, saves, or copies `item`: a link at once, anything else once
    /// its file is here.
    pub(crate) fn act_on_library_item(
        &mut self,
        item: &Item,
        act: Act,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if item.kind == Kind::Link {
            let Some(url) = item.url.as_deref() else {
                return;
            };
            if act == Act::Open {
                if let Ok(url) = crate::browser::WebUrl::try_from(url) {
                    cx.open_url(url.as_str());
                }
            } else {
                cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned()));
                self.show_flash(Flash::success(fl!("library-link-copied")), cx);
            }
            return;
        }
        let Some((path, remotes)) = cx
            .try_global::<Service>()
            .map(|service| (service.path().to_owned(), service.remotes()))
        else {
            return;
        };
        if self.library.fetching.is_some() {
            return;
        }
        self.library.fetching = Some((item.id, act));
        cx.notify();
        let wanted = item.clone();
        let found = cx
            .background_executor()
            .spawn(async move { service::file(&path, &remotes, &wanted) });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.library.fetching = None;
                match found {
                    Ok(file) => this.use_library_file(file, act, cx),
                    Err(error) => this.show_flash(Flash::warning(error.to_string()), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn use_library_file(&mut self, file: PathBuf, act: Act, cx: &mut Context<Self>) {
        if act == Act::Open {
            self.open_library_file(file, cx);
            return;
        }
        let Some(path) = file.to_str() else {
            return;
        };
        let link = FileLink {
            path: path.to_owned(),
            line: None,
            pane_id: String::new(),
            cwd: None,
            explicit: true,
        };
        match act {
            Act::Open => unreachable!(),
            Act::Save => self.download_file_link(link, cx),
            Act::Copy => self.copy_file_link(link, cx),
        }
    }

    /// The device and pane of `item`'s chat, while both are still there.
    fn library_chat(&self, item: &Item, cx: &App) -> Option<(usize, String)> {
        let pane = item.source.pane.clone()?;
        let service = cx.try_global::<Service>()?;
        let route = service.route_to(&item.host.id);
        // An item can arrive through another computer from one this has no
        // route to, whose panes may be named like those here.
        if route.is_none() && !service.is_here(&item.host.id) {
            return None;
        }
        let index = self.endpoints.iter().position(|endpoint| {
            let target = &endpoint.connection.target;
            endpoint.enabled
                && match &route {
                    Some(route) => crate::teleport::Host::new(target)
                        .is_ok_and(|host| !host.is_local() && host.machine_identity() == *route),
                    None => matches!(
                        target,
                        sheprd_client::ConnectTarget::Local
                            | sheprd_client::ConnectTarget::Session { .. }
                            | sheprd_client::ConnectTarget::Socket(_)
                    ),
                }
        })?;
        // A pane's name is used again: what runs in it now may be another
        // chat.
        let other = index == self.selected_endpoint
            && self
                .chats
                .pane(&pane)
                .and_then(thread)
                .is_some_and(|thread| thread != item.source.session);
        if other {
            return None;
        }
        if crate::chat::core_pane::terminal_of(&pane).is_some() {
            return Some((index, pane));
        }
        let live = if index == self.selected_endpoint {
            &self.live
        } else {
            &self.endpoints[index].live
        };
        live.snapshot
            .as_ref()?
            .panes
            .iter()
            .any(|known| known.pane_id == pane)
            .then_some((index, pane))
    }

    /// Shows the chat `item` was sent in; Back returns here.
    pub(crate) fn show_library_chat(
        &mut self,
        item: &Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let closed = |this: &mut Self, cx: &mut Context<Self>| {
            this.show_flash(Flash::warning(fl!("library-chat-closed")), cx);
        };
        let Some((index, pane)) = self.library_chat(item, cx) else {
            return closed(self, cx);
        };
        self.show_activity_panel(ActivityPanel::Workspaces, window, cx);
        let shown = match crate::chat::core_pane::terminal_of(&pane) {
            Some(terminal) => self.show_core_terminal_on(index, &terminal, window, cx),
            None => {
                let endpoint = self.endpoints[index].id.clone();
                let target = crate::NavigationTarget::Pane(pane.as_str());
                let moved = self.navigate_endpoint(&endpoint, target, cx);
                self.reveal_herdr_pane(&pane);
                window.focus(&self.focus, cx);
                moved
            }
        };
        if shown {
            self.activity.return_to = Some(ActivityPanel::Library);
        } else {
            self.show_activity_panel(ActivityPanel::Library, window, cx);
            closed(self, cx);
        }
        cx.notify();
    }
}
