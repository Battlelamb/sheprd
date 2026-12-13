//! Drawing the Library section: its tabs, search, and filters over the
//! items by day, beside the selected one.
use super::{Choosing, Page, model::Row, service::Service};
use crate::{
    SheprdWindow,
    config::corners,
    dropdown::{self, Choice, Dropdown},
    fonts::StyledFont,
    i18n::fl,
    icons::AgentIcon,
    orchestrator::Look,
};
use chrono::{Datelike as _, Days, Local, NaiveDate};
use gpui::{prelude::*, *};
use sheprd_library::{Author, Filter, Item, Kind};

/// The least body width with the selected item beside the list.
const WIDE: f32 = 860.;
pub(super) const INSPECTOR: f32 = 320.;
const PADDING: f32 = 20.;
const CARD_HEIGHT: f32 = 128.;
const GAP: f32 = 10.;

pub(crate) fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Media => "icons/library.svg",
        Kind::Mockup => "icons/code.svg",
        Kind::File => "icons/file.svg",
        Kind::Link => "icons/link.svg",
    }
}

fn kind_label(kind: Kind) -> String {
    match kind {
        Kind::Media => fl!("library-media"),
        Kind::Mockup => fl!("library-mockups"),
        Kind::File => fl!("library-files"),
        Kind::Link => fl!("library-links"),
    }
}

/// What to call `item`, on one line.
pub(crate) fn label(item: &Item) -> String {
    let text = match (&item.title, item.kind) {
        (Some(title), _) => title.clone(),
        (None, Kind::Media) if item.name.is_none() => fl!("library-untitled-picture"),
        (None, Kind::Mockup) if item.name.is_none() => fl!("library-untitled-page"),
        _ => item.label().to_owned(),
    };
    crate::notifications::safe_text(&text, 300)
}

/// The line under its name: its address, or its detail and size.
pub(super) fn about(item: &Item) -> String {
    if let Some(url) = &item.url {
        let plain = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
        return crate::notifications::safe_text(plain.trim_end_matches('/'), 300);
    }
    let name = item.name.as_ref().filter(|_| item.title.is_some());
    let size = item.size.filter(|_| item.kind == Kind::File);
    let parts: Vec<String> = [
        item.detail.clone(),
        name.cloned(),
        size.map(crate::automations::bytes),
    ]
    .into_iter()
    .flatten()
    .collect();
    crate::notifications::safe_text(&parts.join(" · "), 300)
}

pub(super) fn time(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at)
        .unwrap_or_default()
        .with_timezone(&Local)
        .format("%H:%M")
        .to_string()
}

pub(super) fn day(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        fl!("library-today")
    } else if day.checked_add_days(Days::new(1)) == Some(today) {
        fl!("library-yesterday")
    } else if day.year() == today.year() {
        day.format("%a, %b %-d").to_string()
    } else {
        day.format("%b %-d, %Y").to_string()
    }
}

/// The agent, the chat, and the computer something was sent on.
pub(super) fn source(look: &Look, item: &Item) -> Div {
    let theme = &look.theme;
    let icon = AgentIcon::from_identity(Some(&item.source.agent));
    let chat = crate::notifications::safe_text(&item.source.chat, 120);
    let host = crate::notifications::safe_text(&item.host.label, 60);
    let parts: Vec<String> = [chat, host]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect();
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(look.small())
        .text_color(rgb(theme.muted))
        .child(match item.author {
            Author::Agent => icon.element(12., theme.subtext()),
            Author::User => look.icon("icons/arrow-up.svg", 12., theme.subtext()),
        })
        .child(div().min_w_0().truncate().child(parts.join(" · ")))
}

impl SheprdWindow {
    pub(crate) fn library_look(&self) -> Look {
        Look {
            theme: self.theme.clone(),
            ui: self.config.ui.clone(),
            mono: self.config.terminal.clone(),
        }
    }

    pub(crate) fn render_library_section(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = self.library_look();
        let theme = &look.theme;
        let body_width = f32::from(window.viewport_size().width) - crate::sidebar::BAR_WIDTH;
        let wide = body_width >= WIDE;
        let section = div()
            .id("library-section")
            .debug_selector(|| "library-section".into())
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .text_font(&look.ui)
            .text_size(px(look.ui.size));
        let Some(page) = &self.library.page else {
            return section
                .p_5()
                .child(look.muted(fl!("library-reading")))
                .into_any_element();
        };
        let list_width = body_width - if wide { INSPECTOR } else { 0. } - PADDING * 2.;
        if super::model::columns(list_width, page.compact) != page.columns {
            let view = cx.entity().downgrade();
            // Laying out changes state, which drawing must not.
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| this.lay_out_library(list_width, cx));
            });
        }
        if let Some(viewer) = &page.viewer {
            return section
                .child(self.render_library_viewer(&look, page, viewer, body_width, cx))
                .into_any_element();
        }
        // With no room beside the list, the item picked takes its place.
        if !wide && page.inspecting && page.selected_item().is_some() {
            return section
                .child(self.render_library_inspector(&look, page, false, cx))
                .into_any_element();
        }
        section
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.library_tabs(&look, page, cx))
                    .child(self.library_filters(&look, page, window, cx))
                    .children(library_failures(&look, cx))
                    .child(self.library_list(&look, page, cx)),
            )
            .when(wide, |section| {
                section.child(self.render_library_inspector(&look, page, true, cx))
            })
            .into_any_element()
    }

    fn library_tabs(&self, look: &Look, page: &Page, cx: &mut Context<Self>) -> Div {
        let theme = &look.theme;
        let counts = page
            .loaded
            .as_ref()
            .map(|loaded| loaded.listing.counts)
            .unwrap_or_default();
        let stored = page
            .loaded
            .as_ref()
            .map_or(0, |loaded| loaded.listing.stored.bytes);
        let tab = |kind: Option<Kind>, title: String, count: u32| {
            let on = page.filter.kind == kind;
            let name = kind.map_or("all", Kind::name);
            let hover = theme.surface;
            div()
                .id(SharedString::from(format!("library-tab-{name}")))
                .debug_selector(move || format!("library-tab-{name}"))
                .role(Role::Tab)
                .aria_label(title.clone())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(corners::CONTROL))
                .cursor_pointer()
                .text_color(rgb(if on {
                    theme.foreground
                } else {
                    theme.subtext()
                }))
                .when(on, |tab| {
                    tab.bg(rgb(theme.active)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!on, |tab| tab.hover(move |tab| tab.bg(rgb(hover))))
                .child(title)
                .child(
                    div()
                        .text_size(look.small())
                        .font_weight(FontWeight::NORMAL)
                        .text_color(rgb(theme.muted))
                        .child(count.to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter_library(cx, |filter| filter.kind = kind);
                }))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .px(px(PADDING))
            .pt(px(14.))
            .pb(px(10.))
            .child(
                div()
                    .mr(px(8.))
                    .text_size(px(look.ui.size + 3.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!("library-title")),
            )
            .child(tab(None, fl!("library-all"), counts.total()))
            .children(
                Kind::ALL
                    .into_iter()
                    .map(|kind| tab(Some(kind), kind_label(kind), counts.of(kind))),
            )
            .child(div().flex_1())
            .child(
                look.compact_button(
                    "library-purge",
                    fl!(
                        "library-purge-open",
                        size = crate::automations::bytes(stored)
                    ),
                )
                .debug_selector(|| "library-purge".into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ask_to_purge_library(window, cx);
                })),
            )
    }

    fn library_filters(
        &self,
        look: &Look,
        page: &Page,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &look.theme;
        let focused = page.search.read(cx).focus.is_focused(window);
        let choices = [Choosing::Host, Choosing::Repository, Choosing::Author]
            .map(|choosing| self.library_choice(page, choosing, cx));
        let density = |id: &'static str, label: String, compact: bool| {
            let on = page.compact == compact;
            look.pill(id, on)
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_library_compact(compact, cx);
                }))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(PADDING))
            .pb(px(12.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .child(
                look.search_frame("library-search", focused)
                    .min_w(px(200.))
                    .child(div().flex_1().min_w_0().child(page.search.clone())),
            )
            .children(choices)
            .when(page.filter.session.is_some(), |row| {
                row.child(
                    look.pill("library-one-chat", true)
                        .child(fl!("library-one-chat"))
                        .child(look.icon("icons/close.svg", 11., theme.subtext()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.filter_library(cx, |filter| filter.session = None);
                        })),
                )
            })
            .child(density("library-captions", fl!("library-captions"), false))
            .child(density("library-compact", fl!("library-compact"), true))
    }

    /// One filter's button and, while open, its list.
    fn library_choice(
        &self,
        page: &Page,
        choosing: Choosing,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (id, choices, selected) = choices(page, choosing);
        let current: SharedString = choices
            .get(selected)
            .map(|choice| choice.label.clone())
            .unwrap_or_default();
        let open = page
            .choosing
            .as_ref()
            .filter(|(open, _)| *open == choosing)
            .map(|(_, dropdown)| dropdown);
        let picked = move |this: &mut Self, index: usize, cx: &mut Context<Self>| {
            let Some(page) = &this.library.page else {
                return;
            };
            let value = picked(page, choosing, index);
            this.filter_library(cx, |filter| *filter = value);
        };
        let view = cx.entity().downgrade();
        let (opener, picker, closer) = (view.clone(), view.clone(), view);
        dropdown::dropdown(
            &self.theme,
            id,
            div().truncate().child(current),
            true,
            open,
            move |window, cx| {
                let _ = opener.update(cx, |this, cx| {
                    if let Some(page) = &mut this.library.page {
                        let list = Dropdown::open(id, choices.clone(), selected, window, cx);
                        page.choosing = Some((choosing, list));
                        cx.notify();
                    }
                });
            },
            move |index, _, cx| {
                let _ = picker.update(cx, |this, cx| picked(this, index, cx));
            },
            move |_, cx| {
                let _ = closer.update(cx, |this, cx| {
                    if let Some(page) = &mut this.library.page {
                        page.choosing = None;
                        cx.notify();
                    }
                });
            },
        )
    }

    fn library_list(&self, look: &Look, page: &Page, cx: &mut Context<Self>) -> AnyElement {
        let note = |title: String, text: String| {
            div()
                .debug_selector(|| "library-empty".into())
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .p_5()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(look.muted(text).max_w(px(420.)).text_center())
                .into_any_element()
        };
        if let Some(error) = &page.failed {
            return note(fl!("library-failed"), error.clone());
        }
        if page.loaded.is_none() {
            return div()
                .p_5()
                .child(look.muted(fl!("library-reading")))
                .into_any_element();
        }
        if page.rows.is_empty() {
            return if page.filter == Filter::default() {
                note(fl!("library-empty"), fl!("library-empty-detail"))
            } else {
                note(fl!("library-no-match"), fl!("library-no-match-detail"))
            };
        }
        let look = look.clone();
        list(
            page.list.clone(),
            cx.processor(move |this, index: usize, _, cx| this.library_row(&look, index, cx)),
        )
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    fn library_row(&self, look: &Look, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some((page, row)) = self
            .library
            .page
            .as_ref()
            .and_then(|page| Some((page, page.rows.get(index)?)))
        else {
            return div().into_any_element();
        };
        let items = page.items();
        let last = index + 1 == page.rows.len();
        let body = match row {
            Row::Day { day: on, count } => div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .pt(px(16.))
                .pb(px(6.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(look.theme.subtext()))
                        .child(day(*on, Local::now().date_naive())),
                )
                .child(look.muted(count.to_string())),
            Row::Cards(cards) => {
                let empty = page.columns.saturating_sub(cards.len());
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(if page.compact { 4. } else { GAP }))
                    .pb(px(if page.compact { 4. } else { GAP }))
                    .children(
                        cards
                            .iter()
                            .filter_map(|card| items.get(*card))
                            .map(|item| self.library_card(look, page, item, cx)),
                    )
                    // The last cards keep the width of those above.
                    .children((0..empty).map(|_| {
                        // Padded as a card is, or it would leave the cards more.
                        cell(div())
                            .when(!page.compact, |cell| cell.p(px(6.)))
                            .border_1()
                            .border_color(transparent_black())
                            .into_any_element()
                    }))
            }
            Row::Line(line) => match items.get(*line) {
                Some(item) => div().child(self.library_line(look, page, item, cx)),
                None => div(),
            },
        };
        body.px(px(PADDING))
            .when(last, |row| row.pb(px(PADDING)))
            .into_any_element()
    }

    fn library_card(
        &self,
        look: &Look,
        page: &Page,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &look.theme;
        let on = page.selected == Some(item.id);
        let hover = theme.surface;
        let thumb = page
            .loaded
            .as_ref()
            .and_then(|loaded| loaded.thumbs.get(&item.id));
        let picture = div()
            .relative()
            .w_full()
            .h(px(look.row(CARD_HEIGHT)))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .child(match thumb {
                Some(image) => img(image.clone())
                    .size_full()
                    .rounded(px(corners::CONTROL))
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => look.icon(kind_icon(item.kind), 28., theme.muted),
            })
            .children(badge(look, item).map(|badge| badge.right(px(6.)).bottom(px(6.))));
        let picture = self.library_preview(picture, item, "grid", cx);
        cell(self.library_button("card", item, on, cx))
            .relative()
            .flex()
            .flex_col()
            .gap(px(3.))
            .when(!page.compact, |card| card.p(px(6.)))
            .when(!on, |card| card.hover(move |card| card.bg(rgb(hover))))
            .child(picture)
            .when(page.compact && super::drawable(item), |card| {
                let id = item.id;
                let name = format!("library-details-{id}");
                card.child(
                    look.compact_button(
                        SharedString::from(name.clone()),
                        fl!("orchestrator-tab-details"),
                    )
                    .debug_selector(move || name.clone())
                    .absolute()
                    .bottom(px(5.))
                    .right(px(5.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.select_library_item(id, cx);
                    })),
                )
            })
            .when(!page.compact, |card| {
                card.child(
                    div()
                        .mt(px(4.))
                        .min_w_0()
                        .font_weight(FontWeight::MEDIUM)
                        .line_clamp(2)
                        .child(label(item)),
                )
                .child(source(look, item))
            })
            .into_any_element()
    }

    fn library_line(
        &self,
        look: &Look,
        page: &Page,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &look.theme;
        let on = page.selected == Some(item.id);
        let hover = theme.surface;
        self.library_button("line", item, on, cx)
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(8.))
            .py(px(8.))
            .when(!on, |line| line.hover(move |line| line.bg(rgb(hover))))
            .child(tile(look, item, 36.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(label(item)),
                    )
                    .child(look.muted(about(item)).truncate()),
            )
            .child(
                div()
                    .w(relative(0.3))
                    .min_w_0()
                    .flex_none()
                    .child(source(look, item)),
            )
            .child(look.muted(time(item.at)).flex_none())
            .into_any_element()
    }

    /// The clickable frame an item sits in: a click selects it, a second
    /// opens it.
    fn library_button(
        &self,
        shape: &'static str,
        item: &Item,
        on: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let picked = item.clone();
        let index = format!("library-{shape}-{}", item.id);
        div()
            .id(SharedString::from(index.clone()))
            .debug_selector(move || index.clone())
            .role(Role::Button)
            .aria_label(label(item))
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(if on {
                rgb(theme.primary())
            } else {
                transparent_black().into()
            })
            .when(on, |frame| frame.bg(rgb(theme.primary_wash())))
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select_library_item(picked.id, cx);
                if event.click_count() == 2 {
                    this.act_on_library_item(&picked, super::Act::Open, window, cx);
                }
            }))
    }
}

/// One of the equal columns a row of cards is split into, whatever it holds.
fn cell<E: Styled>(element: E) -> E {
    element.flex_1().flex_basis(px(0.)).w(px(0.)).min_w_0()
}

/// A square standing for a file or a link, with the file's extension.
pub(crate) fn tile(look: &Look, item: &Item, side: f32) -> Div {
    let theme = &look.theme;
    let extension = item
        .name
        .as_deref()
        .and_then(sheprd_library::extension)
        .filter(|extension| extension.len() <= 4);
    div()
        .flex_none()
        .size(px(look.row(side)))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(corners::CONTROL))
        .border_1()
        .border_color(rgb(theme.active))
        .bg(rgb(theme.surface))
        .text_size(look.tiny())
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(theme.subtext()))
        .child(match extension {
            Some(extension) => extension.to_uppercase().into_any_element(),
            None => look.icon(kind_icon(item.kind), side * 0.45, theme.subtext()),
        })
}

/// What a card's picture does not say, on a corner of it the caller places:
/// that it is a video, or an HTML page.
pub(crate) fn badge(look: &Look, item: &Item) -> Option<Div> {
    let theme = &look.theme;
    let (icon, text) = if item.is_video() {
        (None, fl!("library-video"))
    } else if item.kind == Kind::Mockup {
        (Some(kind_icon(Kind::Mockup)), fl!("library-live-page"))
    } else {
        return None;
    };
    Some(
        div()
            .absolute()
            .flex()
            .items_center()
            .gap(px(3.))
            .px(px(5.))
            .rounded(px(corners::SMALL))
            .bg(rgb(theme.active))
            .text_color(rgb(theme.foreground))
            .text_size(look.tiny())
            .font_weight(FontWeight::BOLD)
            .children(icon.map(|icon| look.icon(icon, 10., theme.foreground)))
            .child(text),
    )
}

/// Says which machines' libraries could not be read.
fn library_failures(look: &Look, cx: &App) -> Vec<Div> {
    let Some(service) = cx.try_global::<Service>() else {
        return Vec::new();
    };
    service
        .failures()
        .into_iter()
        .map(|(host, error)| {
            look.muted(fl!(
                "library-host-failed",
                host = crate::notifications::safe_text(&host, 60),
                error = crate::notifications::safe_text(&error.to_string(), 300)
            ))
            .px(px(PADDING))
            .pt(px(8.))
        })
        .collect()
}

/// The dropdown of one filter: its id, what it offers, and which holds.
fn choices(page: &Page, choosing: Choosing) -> (&'static str, Vec<Choice>, usize) {
    let listing = page.loaded.as_ref().map(|loaded| &loaded.listing);
    let mut choices: Vec<Choice> = Vec::new();
    let at = |position: Option<usize>| position.map_or(0, |index| index + 1);
    match choosing {
        Choosing::Host => {
            let hosts = listing
                .map(|listing| listing.hosts.as_slice())
                .unwrap_or_default();
            choices.push(fl!("library-all-computers").into());
            choices.extend(hosts.iter().map(|host| host.label.clone().into()));
            let chosen = hosts
                .iter()
                .position(|host| page.filter.host.as_ref() == Some(&host.id));
            ("library-host", choices, at(chosen))
        }
        Choosing::Repository => {
            let names = listing
                .map(|listing| listing.repositories.as_slice())
                .unwrap_or_default();
            choices.push(fl!("library-all-repositories").into());
            choices.extend(names.iter().map(|name| name.clone().into()));
            let chosen = names
                .iter()
                .position(|name| page.filter.repository.as_ref() == Some(name));
            ("library-repository", choices, at(chosen))
        }
        Choosing::Author => {
            choices.push(fl!("library-anyone").into());
            choices.push(fl!("library-from-agents").into());
            choices.push(fl!("library-from-me").into());
            let chosen = match page.filter.author {
                None => 0,
                Some(Author::Agent) => 1,
                Some(Author::User) => 2,
            };
            ("library-author", choices, chosen)
        }
    }
}

/// The filter after choice `index` of `choosing`; the first is no limit.
fn picked(page: &Page, choosing: Choosing, index: usize) -> Filter {
    let mut filter = page.filter.clone();
    let listing = page.loaded.as_ref().map(|loaded| &loaded.listing);
    let nth = index.checked_sub(1);
    match choosing {
        Choosing::Host => {
            filter.host = nth
                .and_then(|nth| listing?.hosts.get(nth))
                .map(|host| host.id.clone());
        }
        Choosing::Repository => {
            filter.repository = nth.and_then(|nth| listing?.repositories.get(nth)).cloned();
        }
        Choosing::Author => {
            filter.author = match index {
                1 => Some(Author::Agent),
                2 => Some(Author::User),
                _ => None,
            };
        }
    }
    filter
}
