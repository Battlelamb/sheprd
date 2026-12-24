//! Menu bar and bounded, scrollable dropdown presentation.
// i18n: migrated

use super::*;
use crate::{fonts::StyledFont, i18n::fl};
use gpui::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarLayer {
    Base,
    /// The in-flow bar while hidden: it takes no room and draws nothing.
    Collapsed,
    Overlay,
}

impl SheprdWindow {
    // Measure the localized labels in the configured face. Give up padding
    // before collapsing the headings, keeping a draggable strip beside them.
    fn heading_padding(
        &self,
        headings: &super::super::Headings,
        window: &Window,
    ) -> Option<Pixels> {
        let font = &self.config.ui;
        let labels = headings
            .0
            .iter()
            .map(|(name, _)| {
                let run = TextRun {
                    len: name.len(),
                    font: font.font(),
                    color: black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window
                    .text_system()
                    .shape_line(name.clone(), px(font.size), &[run], None)
                    .width
                    .ceil()
            })
            .sum::<Pixels>();
        let controls = crate::titlebar::controls_width(self.config.show_window_controls, window);
        let measured = self.menu.application_bar.bar.get().size.width;
        let width = if measured > px(0.) {
            measured.min(window.viewport_size().width)
        } else {
            window.viewport_size().width
        };
        let spare = width - controls - px(12. + 24.) - labels;
        let padding = (spare / (headings.0.len().max(1) * 2) as f32).floor();
        (padding >= px(5.)).then_some(padding.min(px(10.)))
    }

    /// Tall enough for the window controls where the bar carries them.
    pub(crate) fn application_bar_height(&self, window: &Window) -> f32 {
        let font = &self.config.ui;
        if crate::titlebar::show_controls(self.config.show_window_controls, window) {
            (font.line_height() + 8.).max(crate::titlebar::HEIGHT)
        } else {
            font.line_height() + 8.
        }
    }

    /// A hidden bar stays in the tree at no height, so its headings keep
    /// measuring where the overlay's copy will put them when F10 opens a menu.
    pub(crate) fn render_application_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let layer = if self.menu_bar_visible {
            BarLayer::Base
        } else {
            BarLayer::Collapsed
        };
        self.application_bar(layer, window, cx)
    }

    fn application_bar(
        &self,
        layer: BarLayer,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if cx.try_global::<super::super::Headings>().is_none() {
            super::super::install(cx);
        }
        let headings = cx.global::<super::super::Headings>();
        let padding = self.heading_padding(headings, window);
        let compact = padding.is_none();
        let headings = &headings.0;
        let entries: Vec<_> = if compact {
            vec![(None, SharedString::from(fl!("menus-menu")), false)]
        } else {
            headings
                .iter()
                .enumerate()
                .map(|(i, (name, disabled))| (Some(i), name.clone(), *disabled))
                .collect()
        };
        let geometry = self.menu.application_bar.bar.clone();
        let buttons = &self.menu.application_bar.buttons;
        // Only the in-flow bar owns anchor measurements. Its overlay copy
        // must never replace those with geometry from a different frame.
        let measure = layer != BarLayer::Overlay;
        let collapsed = layer == BarLayer::Collapsed;
        if measure {
            buttons
                .borrow_mut()
                .resize(entries.len(), Bounds::default());
        }
        let font = &self.config.ui;
        let theme = &self.theme;
        let height = if collapsed {
            0.
        } else {
            self.application_bar_height(window)
        };
        let bar = div()
            .id("application-menu-bar")
            .debug_selector(|| "application-menu-bar".into())
            // The overlay's copy repeats this bar for the pointer only.
            .when(measure, |bar| {
                bar.role(Role::MenuBar).aria_label(fl!("menus-menu-bar"))
            })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(height))
            .px(px(6.))
            // The overlay copy lies on the one in the window, so only that
            // one takes the window's translucency.
            .bg(match layer {
                BarLayer::Base | BarLayer::Collapsed => self.fill().panel(theme.surface),
                BarLayer::Overlay => rgb(theme.surface).into(),
            })
            // A border would keep a pixel of the hidden bar on screen.
            .when(!collapsed, |bar| {
                bar.border_b_1().border_color(rgb(theme.active))
            })
            .when(collapsed, |bar| bar.overflow_hidden())
            .text_font(font)
            .text_size(px(font.size))
            .text_color(rgb(theme.foreground))
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .when(measure, |bar| {
                bar.child(
                    canvas(move |bounds, _, _| geometry.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
            })
            .children(
                entries
                    .into_iter()
                    .enumerate()
                    .map(|(slot, (index, name, disabled))| {
                        let buttons = buttons.clone();
                        let selector = format!("application-menu-{name}");
                        let view = cx.entity().downgrade();
                        let active = self
                            .menu
                            .application
                            .as_ref()
                            .is_some_and(|menu| compact || menu.heading == index);
                        div()
                            .id(SharedString::from(selector.clone()))
                            .map(crate::titlebar::in_bar)
                            .debug_selector(move || selector.clone())
                            .when(measure, |button| {
                                let heading = button.role(Role::MenuItem).aria_label(name.clone());
                                let heading = crate::accessibility::disabled(heading, disabled);
                                if disabled {
                                    return heading;
                                }
                                heading
                                    .aria_expanded(active)
                                    .on_a11y_action(
                                        AccessibleAction::Expand,
                                        crate::accessibility::update(
                                            view.clone(),
                                            move |this, window, cx| {
                                                this.open_application_menu(index, window, cx)
                                            },
                                        ),
                                    )
                                    .on_a11y_action(
                                        AccessibleAction::Collapse,
                                        crate::accessibility::update(view, |this, window, cx| {
                                            this.dismiss_menu(window, cx)
                                        }),
                                    )
                            })
                            .relative()
                            .flex_none()
                            .h_full()
                            .px(padding.unwrap_or(px(10.)))
                            // Menu presses must never start a window move or
                            // open the compositor's title-bar context menu.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .flex()
                            .items_center()
                            .rounded(px(crate::config::corners::CONTROL))
                            .when(active, |button| button.bg(rgb(theme.active)))
                            .when(disabled, |button| button.text_color(rgb(theme.muted)))
                            .when(!disabled, |button| {
                                button.cursor_pointer().hover(|s| s.bg(rgb(theme.active)))
                            })
                            .child(name)
                            .when(measure, |button| {
                                button.child(
                                    canvas(
                                        move |bounds, _, _| {
                                            if let Some(button) = buttons.borrow_mut().get_mut(slot)
                                            {
                                                *button = bounds;
                                            }
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if disabled {
                                    return;
                                }
                                if this
                                    .menu
                                    .application
                                    .as_ref()
                                    .is_some_and(|menu| compact || menu.heading == index)
                                {
                                    this.dismiss_menu(window, cx);
                                } else {
                                    this.open_application_menu(index, window, cx);
                                }
                            }))
                            .on_hover(cx.listener(move |this, hovered, window, cx| {
                                if *hovered
                                    && !window.last_input_was_keyboard()
                                    && !disabled
                                    && !compact
                                    && this
                                        .menu
                                        .application
                                        .as_ref()
                                        .is_some_and(|menu| menu.heading != index)
                                {
                                    this.open_application_menu(index, window, cx);
                                }
                            }))
                    }),
            )
            .child(div().flex_1().h_full().min_w(px(24.)))
            .children(
                crate::titlebar::controls(
                    self.config.show_window_controls,
                    window,
                    theme,
                    |window, _| {
                        window.remove_window();
                    },
                )
                .filter(|_| !collapsed),
            );
        // Pass controls_enabled so users who hide the WM's title bar can still
        // drag the window from the menu bar.
        crate::titlebar::movable_with_controls(bar, window, self.config.show_window_controls)
    }

    /// A menu item's shortcut in keymap spelling, the way the palette and the
    /// Keyboard Shortcuts page show it. A `cmd-` the user configured is
    /// named for this desktop's platform key, as GPUI's `unparse` names it.
    pub(super) fn application_shortcut(&self, action: &dyn Action, cx: &App) -> String {
        if let Some(command) = action.as_any().downcast_ref::<crate::RunCommand>() {
            let platform = if cfg!(windows) { "win-" } else { "super-" };
            return self
                .keymap()
                .shortcuts(command.command)
                .next()
                .unwrap_or_default()
                .replace("cmd-", platform);
        }
        cx.key_bindings()
            .borrow()
            .bindings_for_action(action)
            .last()
            .map(|binding| {
                binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| keystroke.unparse(crate::keymap::HOST_OS))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    }

    pub(crate) fn render_application_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let overlay = div()
            .id("application-menu-overlay")
            .debug_selector(|| "application-menu-overlay".into())
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_menu(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_menu(window, cx);
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation());
        let Some(menu) = &self.menu.application else {
            return overlay;
        };
        let bar = self.menu.application_bar.bar.get();
        let content = self.menu.application_bar.content.get();
        let compact = self.menu.application_bar.compact();
        let button = self
            .menu
            .application_bar
            .buttons
            .borrow()
            .get(if compact {
                0
            } else {
                menu.heading.unwrap_or(0)
            })
            .copied()
            .unwrap_or(bar);
        let top = bar.top() + px(self.application_bar_height(window));
        let available = (content.size.width - px(16.)).max(px(0.));
        let height = (content.bottom() - top - px(8.)).max(px(0.));
        let Some(root) = menu.at(0) else {
            return overlay;
        };
        let width = self.panel_width(root, available, menu.heading.is_none());
        let min_left = content.left() + px(8.);
        let max_left = (min_left + available - width).max(min_left);
        let left = button.left().clamp(min_left, max_left);
        // A heading near the middle can leave less space on either side
        // than the child's preferred width. Never cover the parent row.
        let side = (left - min_left).max(max_left - left);
        let panel = self.application_panel(menu, 0, root, size(width, height), side, cx);
        // Repeat the bar above the occluding layer, so switching headings never
        // clicks through the dismissal layer into unrelated window controls.
        // The overlay fills the same content root as the underlying bar. Lay out
        // this copy there too: using cached bounds would feed its stale geometry
        // back into the next frame after a resize or decoration inset change.
        let overlay = overlay.child(self.application_bar(BarLayer::Overlay, window, cx));
        overlay.child(
            anchored()
                .position(point(left, top))
                .snap_to_window_with_margin(Edges::all(px(8.)))
                // Moving to another heading keeps the menu still: only one
                // opened from the closed bar drops in.
                .child(crate::motion::pop_in(panel, "application-menu")),
        )
    }

    fn panel_width(&self, menu: &OwnedMenu, available: Pixels, headings: bool) -> Pixels {
        let scale = self.config.ui.size / 12.;
        if headings {
            return px(136. * scale).min((available * 0.32).round());
        }
        if menu
            .items
            .iter()
            .any(|item| matches!(item, OwnedMenuItem::Submenu(_)))
        {
            // Leave a lane for children even in a three-level compact menu.
            return px(340. * scale).min((available * 0.56).round());
        }
        px(360. * scale).min(available)
    }

    fn application_panel(
        &self,
        menu: &OpenMenu,
        depth: usize,
        current: &OwnedMenu,
        dimensions: Size<Pixels>,
        remaining: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let panel = &menu.panels[depth];
        let font = &self.config.ui;
        let theme = &self.theme;
        let width = dimensions.width;
        let row_height = px(font.line_height() + 10.);
        let inset = px(6.); // padding and border
        let mut rows = div()
            .id("application-menu-rows")
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .on_scroll(cx.listener(move |this, _, _, cx| {
                // A deferred child escapes clipping. Close it when its parent
                // scrolls so it cannot follow an offscreen row over the bar.
                if let Some(menu) = &mut this.menu.application
                    && let Some(panel) = menu.panels.get(depth)
                    && panel.scroll.max_offset().y > px(0.)
                {
                    menu.back(depth);
                    menu.panels[depth].selected = None;
                    cx.notify();
                }
                cx.stop_propagation();
            }));
        for (index, item) in current.items.iter().enumerate() {
            let (name, disabled, checked, detail) = match item {
                OwnedMenuItem::Separator => {
                    rows = rows.child(
                        div()
                            .flex_none()
                            .h(px(1.))
                            .my(px(4.))
                            .mx(px(8.))
                            .bg(rgb(theme.active)),
                    );
                    continue;
                }
                OwnedMenuItem::Submenu(menu) => {
                    (menu.name.to_string(), menu.disabled, false, "›".to_owned())
                }
                OwnedMenuItem::Action {
                    name,
                    action,
                    disabled,
                    checked,
                    ..
                } => {
                    let detail = self.application_shortcut(action.as_ref(), cx);
                    (name.clone(), *disabled, *checked, detail)
                }
                OwnedMenuItem::SystemMenu(menu) => {
                    (menu.name.to_string(), true, false, String::new())
                }
            };
            let selector = format!("application-item-{name}");
            let spoken = match detail.as_str() {
                "" | "›" => name.clone(),
                shortcut => format!("{name}, {shortcut}"),
            };
            let selected = panel.selected == Some(index);
            let expanded = selected && menu.panels.len() > depth + 1;
            let item = div()
                .id(("application-item", index))
                .role(if checked {
                    Role::MenuItemCheckBox
                } else {
                    Role::MenuItem
                })
                .aria_label(spoken)
                .when(checked, |item| item.aria_toggled(Toggled::True))
                .relative()
                .when(
                    matches!(item, OwnedMenuItem::Submenu(_)) && !disabled,
                    |item| {
                        crate::accessibility::expandable(
                            item,
                            expanded,
                            cx.weak_entity(),
                            move |this, window, cx| {
                                if expanded {
                                    if let Some(menu) = &mut this.menu.application {
                                        menu.back(depth);
                                        cx.notify();
                                    }
                                } else {
                                    this.application_choose(depth, index, window, cx);
                                }
                            },
                        )
                    },
                )
                .when(selected && depth == menu.active, |item| {
                    item.aria_active_descendant()
                });
            rows = rows.child(
                crate::accessibility::disabled(item, disabled)
                    .debug_selector(move || selector.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(if width < px(180.) { px(4.) } else { px(8.) })
                    .px(if width < px(180.) { px(4.) } else { px(8.) })
                    .py(px(3.))
                    .min_h(row_height)
                    .rounded(px(crate::config::corners::CONTROL))
                    .when(selected, |row| row.bg(rgb(theme.active)))
                    .when(disabled, |row| row.text_color(rgb(theme.muted)))
                    .when(!disabled, |row| row.cursor_pointer())
                    .when(width >= px(180.) || checked, |row| {
                        row.child(div().flex_none().w(px(14.)).child(if checked {
                            "✓"
                        } else {
                            ""
                        }))
                    })
                    .child(div().flex_1().min_w_0().whitespace_normal().child(name))
                    .when(
                        detail == "›" || width >= px(240. * font.size / 12.),
                        |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.48))
                                    .truncate()
                                    .text_color(rgb(theme.muted))
                                    .child(detail),
                            )
                        },
                    )
                    .on_mouse_move(
                        cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                            if !window.last_input_was_keyboard() {
                                this.application_hover(depth, index, event.position, cx);
                            }
                        }),
                    )
                    .when(!disabled, |row| {
                        row.on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.application_choose(depth, index, window, cx);
                        }))
                    })
                    .when(expanded, |row| {
                        let Some(child) = submenu(current, index) else {
                            return row;
                        };
                        let next =
                            size(self.panel_width(child, remaining, false), dimensions.height);
                        // Deferred children escape the scroll clip. Attach to the
                        // whole panel edge, so flipping also leaves no pointer gap.
                        let target = Bounds::new(point(-inset, px(0.)), size(width, row_height));
                        row.child(
                            deferred(
                                div().absolute().top_0().left_0().child(
                                    anchored()
                                        .position_mode(AnchoredPositionMode::Local)
                                        .attach(target, Anchor::TopRight)
                                        .offset(point(-px(1.), -inset))
                                        .snap_to_window_with_margin(px(8.))
                                        .child(self.application_panel(
                                            menu,
                                            depth + 1,
                                            child,
                                            next,
                                            remaining - next.width,
                                            cx,
                                        )),
                                ),
                            )
                            .with_priority(depth + 2),
                        )
                    }),
            );
        }
        let bounds = panel.bounds.clone();
        let panel = div()
            .id(("application-menu-panel", depth))
            .role(Role::Menu)
            .aria_label(current.name.clone())
            .when(depth == menu.active, |panel| {
                panel
                    .track_focus(&self.menu.focus)
                    .on_key_down(cx.listener(Self::application_key))
            })
            .debug_selector(move || {
                if depth == 0 {
                    "application-menu-panel".into()
                } else {
                    format!("application-menu-panel-{depth}")
                }
            })
            .relative()
            .w(width)
            .max_h(dimensions.height)
            .flex()
            .flex_col()
            .overflow_hidden()
            .p(px(5.))
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.foreground))
            .text_font(font)
            .text_size(px(font.size))
            .line_height(px(font.line_height()))
            .border_1()
            .border_color(rgb(theme.active))
            .rounded(px(crate::config::corners::PANEL))
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(rows);
        // Native web views must yield to every visible level, including shadows.
        #[cfg(any(not(target_os = "macos"), test, feature = "integration-test"))]
        let cover = self.menu.cover.clone();
        panel.child(
            canvas(
                move |rect, _, _| {
                    bounds.set(rect);
                    #[cfg(any(not(target_os = "macos"), test, feature = "integration-test"))]
                    {
                        use crate::menu::Cover;
                        let mut region = rect.dilate(px(8.));
                        if depth > 0
                            && let Cover::Panel(parent) = cover.get()
                        {
                            region = parent.union(&region);
                        }
                        cover.set(Cover::Panel(region));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}
