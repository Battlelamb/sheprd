//! Composer `+` menu with cascading submenus and inline `/` completion.

mod inline;

use crate::chat::{
    chats::{ChatPane, Menu},
    shortcuts::{Category, Completion, Pick, RootItem},
};
use crate::i18n::fl;
use crate::{
    SheprdWindow,
    config::{Theme, corners, mix},
    notifications::safe_text,
    text_shortcuts::Store,
};
use gpui::{prelude::*, *};
use sheprd_remote_control::control::shortcuts::TextShortcut;

pub(super) const TEXT_SHORTCUT_ICON: &str = "icons/note.svg";

/// How far the popover rises into place as it opens.
const RISE: f32 = 6.;
/// Preferred width of the root `+` menu.
const ROOT_WIDTH: f32 = 220.;
/// Preferred width of a cascading submenu panel.
const SUBMENU_WIDTH: f32 = 340.;
/// Padding (4 px) plus border (1 px) around the root menu panel.
const PANEL_INSET: f32 = 5.;
/// A shortcut's mark, a little smaller than its label.
const MARK: f32 = 12.;

/// A shortcut's text on one line, for a row too short to wrap it.
pub(in crate::chat) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The mark before a shortcut's label, the same as in the phones' menus: a
/// pin for a pinned one, a speech bubble for the rest. Screen readers hear
/// the pin as "Pinned"; the bubble says nothing the list does not.
pub(in crate::chat) fn shortcut_mark(
    row: &'static str,
    index: usize,
    pinned: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (icon, kind) = if pinned {
        ("icons/pin.svg", "pin")
    } else {
        ("icons/chat.svg", "bubble")
    };
    div()
        .id("shortcut-mark")
        .debug_selector(move || format!("{row}-{kind}-{index}"))
        .when(pinned, |mark| {
            mark.role(Role::Image)
                .aria_label(fl!("chat-shortcuts-pinned"))
        })
        .flex_none()
        .flex()
        .items_center()
        .child(
            svg()
                .path(icon)
                .size(px(MARK))
                .text_color(rgb(theme.subtext())),
        )
}

/// How the popover says several shortcuts can be added to the draft before sending.
fn stage_hint() -> String {
    if cfg!(target_os = "macos") {
        fl!("chat-shortcuts-stage-macos")
    } else {
        fl!("chat-shortcuts-stage")
    }
}

fn title(category: Category) -> String {
    match category {
        Category::Commands => fl!("chat-shortcuts-commands-heading"),
        Category::Shortcuts => fl!("chat-shortcuts-button"),
        Category::Skills => fl!("chat-shortcuts-palette-skills"),
    }
}

#[derive(Clone, Copy)]
struct PaletteRow {
    quick: bool,
    index: usize,
    number: usize,
    selected: bool,
    sends_shortcut: bool,
}

#[derive(Clone, Copy)]
struct PopoverLayout {
    below: bool,
    shown: f32,
    height: Pixels,
}

impl SheprdWindow {
    fn palette_row(
        &self,
        chat: &ChatPane,
        row: Completion<'_>,
        meta: PaletteRow,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let PaletteRow {
            quick,
            index,
            number,
            selected,
            sends_shortcut,
        } = meta;
        let theme = &self.theme;
        let browser = chat.menu == Some(Menu::Shortcuts);
        let pane = chat.target.pane_id.clone();
        let hover_pane = pane.clone();
        let choice = row.choice();
        let mut staged = 0;
        let (selector, label, detail) = match row {
            Completion::Shortcut(s) => {
                staged = chat
                    .pending_shortcut_uses
                    .iter()
                    .filter(|id| **id == s.id)
                    .count();
                let name = if browser {
                    "chat-shortcut"
                } else {
                    "chat-shortcut-completion"
                };
                (
                    format!("{name}-{number}"),
                    s.label().to_string(),
                    if s.title.is_empty() {
                        String::new()
                    } else {
                        one_line(&s.text)
                    },
                )
            }
            Completion::Command(c) => {
                let (selector, label) = match c.name.strip_prefix("skill:") {
                    Some(skill) => (format!("chat-skill-{number}"), skill.to_owned()),
                    None => (format!("chat-completion-{number}"), format!("/{}", c.name)),
                };
                let detail = c
                    .hint
                    .iter()
                    .chain([&c.description])
                    .filter(|s| !s.is_empty())
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(" · ");
                (selector, label, detail)
            }
            Completion::Resume => (
                "chat-resume-completion".into(),
                "/resume".into(),
                fl!("chat-resume-command"),
            ),
            Completion::Suggestions => (
                "chat-suggestions-completion".into(),
                "/suggestions".into(),
                fl!("chat-suggestions-command"),
            ),
            Completion::Model(_) => (
                "chat-model-completion".into(),
                "/model".into(),
                fl!("chat-shortcuts-palette-model"),
            ),
        };
        let reason = row.unavailable(chat, cx);
        let disabled = reason.is_some();
        let detail = reason.unwrap_or(detail);
        let mark_color = if !browser && selected && !disabled {
            theme.primary()
        } else {
            theme.subtext()
        };
        let mark = match row {
            Completion::Shortcut(s) => shortcut_mark(
                if browser {
                    "chat-shortcut"
                } else {
                    "chat-shortcut-completion"
                },
                number,
                s.pinned,
                theme,
            )
            .into_any_element(),
            _ => svg()
                .path(if row.category() == Category::Skills {
                    "icons/sparkles.svg"
                } else {
                    "icons/code.svg"
                })
                .flex_none()
                .size(px(MARK))
                .text_color(rgb(mark_color))
                .into_any_element(),
        };
        let inline_action = if browser || disabled || !selected {
            None
        } else {
            Some(match row {
                Completion::Shortcut(_) if sends_shortcut => {
                    if chat.long_form.open {
                        (
                            "chat-completion-action-tab",
                            fl!("chat-shortcuts-palette-action-tab-send"),
                        )
                    } else {
                        (
                            "chat-completion-action-enter",
                            fl!("chat-shortcuts-palette-action-send"),
                        )
                    }
                }
                Completion::Shortcut(_) | Completion::Command(_) => {
                    if chat.long_form.open {
                        (
                            "chat-completion-action-tab",
                            fl!("chat-shortcuts-palette-action-tab-insert"),
                        )
                    } else {
                        (
                            "chat-completion-action-enter",
                            fl!("chat-shortcuts-palette-action-insert"),
                        )
                    }
                }
                Completion::Resume | Completion::Suggestions | Completion::Model(_) => (
                    "chat-completion-action-open",
                    fl!("chat-shortcuts-palette-action-open"),
                ),
            })
        };
        let trailing = if disabled || inline_action.is_some() {
            ""
        } else if !browser {
            match row {
                Completion::Resume | Completion::Suggestions | Completion::Model(_) => "›",
                _ => "",
            }
        } else if matches!(row, Completion::Command(_)) {
            "↖"
        } else if matches!(row, Completion::Shortcut(_)) {
            if sends_shortcut { "" } else { "↖" }
        } else {
            "›"
        };
        let selected_bg = if browser {
            theme.active
        } else {
            mix(theme.surface, theme.primary(), 12)
        };
        let pill_border = mix(theme.surface, theme.primary(), 28);
        let pill_size = (self.chat_small_text() - px(1.)).max(px(10.));
        let hint = SharedString::from(safe_text(&format!("{label}  {detail}"), 400));
        let detail = if quick { String::new() } else { detail };
        let (foreground, surface) = (theme.foreground, theme.surface);
        div()
            .id((
                if quick {
                    "chat-root-shortcut"
                } else {
                    "chat-shortcuts-palette-row"
                },
                index,
            ))
            .debug_selector(move || selector.clone())
            .role(Role::MenuItem)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(7.))
            .min_w_0()
            .h(self.chat_small_text() + px(15.))
            .px(px(8.))
            .rounded(px(corners::SMALL))
            .when(disabled, |row| row.opacity(0.65))
            .when(!disabled, |row| {
                row.cursor_pointer().hover(|row| row.bg(rgb(theme.active)))
            })
            .when(selected, |row| row.bg(rgb(selected_bg)))
            .tooltip(move |_, cx| {
                cx.new(|_| crate::menu::SettingsHint {
                    text: hint.clone(),
                    foreground,
                    surface,
                })
                .into()
            })
            .child(mark)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .when(!quick && row.category() == Category::Commands, |name| {
                        name.min_w(self.chat_small_text() * 6.)
                    })
                    .when(!detail.is_empty(), |name| {
                        name.max_w(relative(0.48)).flex_none()
                    })
                    .child(safe_text(&label, 100)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(self.chat_small_text())
                    .text_color(rgb(theme.subtext()))
                    .child(safe_text(&detail, 200)),
            )
            .when(staged > 0, |row| {
                row.child(
                    div()
                        .debug_selector(move || format!("chat-shortcut-staged-{number}"))
                        .child(if staged > 1 {
                            format!("✓ ×{staged}")
                        } else {
                            "✓".into()
                        }),
                )
            })
            .when_some(inline_action, |row, (action_selector, action)| {
                row.child(
                    div()
                        .debug_selector(move || action_selector.into())
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(corners::SMALL))
                        .bg(rgb(theme.surface))
                        .border_1()
                        .border_color(rgb(pill_border))
                        .text_size(pill_size)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(theme.primary()))
                        .child(action),
                )
            })
            .when(!trailing.is_empty(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(rgb(theme.subtext()))
                        .child(trailing),
                )
            })
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    if quick {
                        if !window.last_input_was_keyboard() {
                            this.hover_chat_palette_root(
                                &hover_pane,
                                RootItem::Shortcut(index),
                                event.position,
                                window,
                                cx,
                            );
                        }
                        return;
                    }
                    if browser {
                        this.cancel_chat_palette_pending(&hover_pane);
                    }
                    if !window.last_input_was_keyboard()
                        && let Some(pane) = this.chats.pane_mut(&hover_pane)
                        && (!browser || pane.palette.submenu_active)
                        && pane.completion != index
                    {
                        pane.completion = index;
                        cx.notify();
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.pick_palette_choice(
                    &pane,
                    if quick {
                        Pick::Root(index)
                    } else {
                        Pick::Row(&choice)
                    },
                    crate::keymap::secondary(&event.modifiers()),
                    window,
                    cx,
                );
            }))
    }

    fn render_chat_submenu(
        &self,
        chat: &ChatPane,
        category: Category,
        found: &[Completion<'_>],
        shortcuts: &[TextShortcut],
        max: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let pane_move = chat.target.pane_id.clone();
        let search = chat.menu_search.as_ref().map(|(search, _)| search.clone());
        let selected = chat.completion.min(found.len().saturating_sub(1));
        let sends_shortcut = chat.shortcut_sends_immediately(cx);
        let mut rows: Vec<AnyElement> = found
            .iter()
            .copied()
            .enumerate()
            .map(|(index, row)| {
                self.palette_row(
                    chat,
                    row,
                    PaletteRow {
                        quick: false,
                        index,
                        number: index,
                        selected: chat.palette.submenu_active && index == selected,
                        sends_shortcut,
                    },
                    cx,
                )
                .into_any_element()
            })
            .collect();
        let empty = !shortcuts.iter().any(|s| !s.is_reserved());
        if rows.is_empty() {
            let note = if category == Category::Shortcuts && empty {
                fl!("chat-shortcuts-empty")
            } else {
                fl!("chat-settings-no-match")
            };
            rows.push(
                div()
                    .debug_selector(|| "chat-shortcuts-none".into())
                    .px(px(8.))
                    .py(px(6.))
                    .text_color(rgb(theme.muted))
                    .child(note)
                    .into_any_element(),
            );
        }
        let show_stage_hint = category == Category::Shortcuts && !found.is_empty();
        let bounds = chat.palette.submenu_bounds.clone();
        div()
            .id("chat-shortcuts-submenu")
            .debug_selector(|| "chat-shortcuts-submenu".into())
            .role(Role::Menu)
            .aria_label(title(category))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(move |this, _, _, _| {
                this.cancel_chat_palette_pending(&pane_move);
            }))
            .relative()
            .w(px(SUBMENU_WIDTH))
            .max_h(max)
            .flex()
            .flex_col()
            .p(px(4.))
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .shadow_md()
            .child(
                div()
                    .debug_selector(|| "chat-shortcuts-search".into())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .mx(px(4.))
                    .mb(px(4.))
                    .px(px(6.))
                    .h(px(30.))
                    .rounded(px(corners::SMALL))
                    .border_1()
                    .border_color(rgb(theme.active))
                    .bg(rgb(theme.background))
                    .child(div().flex_1().min_w_0().children(search)),
            )
            .child(
                div()
                    .id("chat-shortcuts-rows")
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&chat.palette.scroll)
                    .children(rows),
            )
            .when(show_stage_hint, |card| {
                card.child(
                    div()
                        .debug_selector(|| "chat-shortcuts-stage-hint".into())
                        .flex_none()
                        .mt(px(4.))
                        .pt(px(4.))
                        .px(px(8.))
                        .border_t_1()
                        .border_color(rgb(theme.active))
                        .text_size(small)
                        .text_color(rgb(theme.muted))
                        .truncate()
                        .child(stage_hint()),
                )
            })
            .child(
                canvas(move |rect, _, _| bounds.set(rect), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
    }

    fn render_chat_plus_menu(
        &self,
        chat: &ChatPane,
        found: &[Completion<'_>],
        shortcuts: &[TextShortcut],
        layout: PopoverLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let PopoverLayout {
            below,
            shown,
            height,
        } = layout;
        let theme = &self.theme;
        let browser = chat.menu == Some(Menu::Shortcuts);
        let now = crate::motion::now();
        let moving = !cfg!(test) && chat.shortcuts.moving(now);
        let shift = if below { -RISE } else { RISE };
        let max = super::composer::popover_max_height(chat, below, height, px(420.), cx);
        let submenu_max = super::composer::submenu_max_height(chat, below, height, px(420.), cx);
        let row_height = self.chat_small_text() + px(15.);
        let measured = chat.palette.root_bounds.get().size.width;
        // `canvas().absolute().inset_0()` measures inside the panel's 1 px borders.
        let root_width = if measured > px(0.) {
            measured + px(2.)
        } else {
            px(ROOT_WIDTH)
        };
        let inset = px(PANEL_INSET);
        let menu = self.chat_palette_root(chat, shortcuts, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut previous = None;
        for item in menu.items {
            let is_category = matches!(item, RootItem::Category(_));
            let starts_shortcuts = item.starts_shortcuts(previous);
            if item.has_separator_before(previous) {
                rows.push(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .my(px(4.))
                        .mx(px(8.))
                        .bg(rgb(theme.active))
                        .into_any_element(),
                );
            }
            if starts_shortcuts {
                rows.push(
                    div()
                        .id("chat-shortcuts-heading")
                        .debug_selector(|| "chat-shortcuts-heading".into())
                        .role(Role::Heading)
                        .flex_none()
                        .px(px(8.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .text_size(self.chat_small_text() - px(1.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme.subtext()))
                        .child(title(Category::Shortcuts))
                        .into_any_element(),
                );
            }
            previous = Some(item);
            let (id, icon, label) = match item {
                RootItem::Shortcut(index) => {
                    if let Some(row) = menu.quick[index] {
                        rows.push(
                            self.palette_row(
                                chat,
                                row,
                                PaletteRow {
                                    quick: true,
                                    index,
                                    number: index,
                                    selected: chat.palette.root_selected == Some(item),
                                    sends_shortcut: chat.shortcut_sends_immediately(cx),
                                },
                                cx,
                            )
                            .into_any_element(),
                        );
                    }
                    continue;
                }
                RootItem::AttachFiles => (
                    "chat-attach-files",
                    "icons/file.svg",
                    fl!("chat-shortcuts-palette-files"),
                ),
                RootItem::Automations => (
                    "chat-automations",
                    "icons/automations.svg",
                    fl!("chat-automations-button"),
                ),
                RootItem::Category(Category::Commands) => (
                    "chat-all-commands",
                    "icons/code.svg",
                    title(Category::Commands),
                ),
                RootItem::Category(Category::Shortcuts) => (
                    "chat-all-shortcuts",
                    TEXT_SHORTCUT_ICON,
                    title(Category::Shortcuts),
                ),
                RootItem::Category(Category::Skills) => (
                    "chat-all-skills",
                    "icons/sparkles.svg",
                    title(Category::Skills),
                ),
                RootItem::EditShortcuts => (
                    "chat-shortcuts-edit",
                    "icons/pencil.svg",
                    fl!("chat-shortcuts-edit"),
                ),
            };
            let pane_hover = chat.target.pane_id.clone();
            let pane_click = chat.target.pane_id.clone();
            let open_category = match item {
                RootItem::Category(cat) if browser && chat.palette.category == Some(cat) => {
                    Some(cat)
                }
                _ => None,
            };
            let selected = chat.palette.root_selected == Some(item) || open_category.is_some();
            let row = div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::MenuItem)
                .when(is_category, |row| {
                    row.aria_expanded(open_category.is_some())
                })
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .h(row_height)
                .px(px(8.))
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .when(selected, |row| row.bg(rgb(theme.active)))
                .hover(|row| row.bg(rgb(theme.active)))
                .child(
                    svg()
                        .path(icon)
                        .size(px(13.))
                        .flex_none()
                        .text_color(rgb(theme.subtext())),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(is_category, |row| {
                    row.child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(px(10.))
                            .flex_none()
                            .text_color(rgb(theme.subtext())),
                    )
                })
                .on_mouse_move(
                    cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                        if !window.last_input_was_keyboard() {
                            this.hover_chat_palette_root(
                                &pane_hover,
                                item,
                                event.position,
                                window,
                                cx,
                            );
                        }
                    }),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.activate_chat_palette_root(&pane_click, item, window, cx);
                }))
                .when_some(open_category, |row, cat| {
                    let target = Bounds::new(point(-inset, px(0.)), size(root_width, row_height));
                    let (anchor, attach_corner, offset_y) = if below {
                        (Anchor::TopLeft, Anchor::TopRight, -inset)
                    } else {
                        (Anchor::BottomLeft, Anchor::BottomRight, inset)
                    };
                    row.child(
                        deferred(
                            div().absolute().top_0().left_0().child(
                                anchored()
                                    .position_mode(AnchoredPositionMode::Local)
                                    .anchor(anchor)
                                    .attach(target, attach_corner)
                                    .offset(point(-px(1.), offset_y))
                                    .snap_to_window_with_margin(px(8.))
                                    .child(self.render_chat_submenu(
                                        chat,
                                        cat,
                                        found,
                                        shortcuts,
                                        submenu_max,
                                        cx,
                                    )),
                            ),
                        )
                        .with_priority(2),
                    )
                });
            rows.push(row.into_any_element());
        }
        let key_pane = chat.target.pane_id.clone();
        let root_bounds = chat.palette.root_bounds.clone();
        div()
            .absolute()
            .when(below, |frame| frame.top_0().max_h_full().flex().flex_col())
            .when(!below && chat.long_form.open, |frame| frame.bottom(px(66.)))
            .when(!below && !chat.long_form.open, |frame| {
                frame.bottom(relative(1.))
            })
            .left(px(12.))
            .right(px(12.))
            .child(
                div()
                    .id("chat-shortcuts-popover")
                    .debug_selector(|| "chat-shortcuts-popover".into())
                    .role(Role::Menu)
                    .aria_label(fl!("chat-shortcuts-palette-tools"))
                    .when_some(chat.palette.focus.clone(), |panel, focus| {
                        panel.track_focus(&focus).on_key_down(cx.listener(
                            move |this, event, window, cx| {
                                this.chat_palette_root_key(&key_pane, event, window, cx);
                            },
                        ))
                    })
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .relative()
                    .top(px((1. - shown) * shift))
                    .opacity(shown)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .w(px(ROOT_WIDTH))
                    .max_w_full()
                    .p(px(4.))
                    .max_h(max)
                    .overflow_hidden()
                    .rounded(px(corners::CONTROL))
                    .border_1()
                    .border_color(rgb(theme.active))
                    .bg(rgb(theme.surface))
                    .shadow_md()
                    .child(
                        div()
                            .id("chat-shortcuts-root-rows")
                            .debug_selector(|| "chat-shortcuts-root-rows".into())
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .track_scroll(&chat.palette.root_scroll)
                            .children(rows),
                    )
                    .child(
                        canvas(move |rect, _, _| root_bounds.set(rect), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    ),
            )
            .when(moving, |frame| {
                frame.child(
                    canvas(
                        |_, window, _| window.request_animation_frame(),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_chat_palette(
        &self,
        chat: &ChatPane,
        below: bool,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = crate::motion::now();
        let browser = chat.menu == Some(Menu::Shortcuts);
        let list = Store::current(cx);
        let resume = self.can_resume_chat();
        let found = chat.palette_rows(&list.shortcuts, resume, cx);
        if !browser {
            let all_found = chat.inline_palette_all(&list.shortcuts, resume, cx);
            if !all_found.is_empty() {
                return Some(
                    self.render_chat_inline_completions(
                        chat, &all_found, &found, below, height, cx,
                    ),
                );
            }
        }
        let shown = if cfg!(test) {
            f32::from(u8::from(browser))
        } else {
            chat.shortcuts.shown(now)
        };
        if shown <= 0. || (!browser && chat.menu.is_some()) {
            return None;
        }
        Some(self.render_chat_plus_menu(
            chat,
            &found,
            &list.shortcuts,
            PopoverLayout {
                below,
                shown,
                height,
            },
            cx,
        ))
    }
}
