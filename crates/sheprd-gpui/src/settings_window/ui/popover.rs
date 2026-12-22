//! Settings' dropdowns: the app's shared [`crate::dropdown`], keyed by the
//! page's field, with a label that mutes the words around a value that
//! follows Herdr.
use crate::{
    config::Theme,
    dropdown::{self, Choice, Key},
    i18n::fl,
    settings_window::inputs::DropdownField,
};
use gpui::{prelude::*, *};
use std::ops::Range;

/// The open list the view holds in `self.dropdown: Option<Dropdown>`.
pub(in crate::settings_window) struct Dropdown {
    pub field: DropdownField,
    pub list: dropdown::Dropdown,
}

impl Dropdown {
    pub(in crate::settings_window) fn open(
        field: DropdownField,
        options: Vec<SharedString>,
        selected: usize,
        face: Font,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let choices = options.into_iter().map(Choice::from).collect();
        Self::open_choices(field, choices, selected, face, window, cx)
    }

    /// Like [`Self::open`], with options that may carry a detail line.
    pub(in crate::settings_window) fn open_choices(
        field: DropdownField,
        choices: Vec<Choice>,
        selected: usize,
        face: Font,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        Self {
            field,
            list: dropdown::Dropdown::open(field.selector(), choices, selected, window, cx)
                .measured_in(face, cx),
        }
    }

    pub(in crate::settings_window) fn focus(&self) -> &FocusHandle {
        self.list.focus()
    }

    pub(in crate::settings_window) fn key(&mut self, event: &KeyDownEvent) -> Key {
        self.list.key(event)
    }
}

/// The button, plus its list when `open` is this dropdown.
#[allow(clippy::too_many_arguments)]
pub(in crate::settings_window) fn dropdown(
    theme: &Theme,
    id: &'static str,
    label: impl Into<SharedString>,
    shared_prefix: bool,
    enabled: bool,
    open: Option<&Dropdown>,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let label = match follow_herdr_value(&label).filter(|_| shared_prefix) {
        // One line, so the words around Herdr's value stay a single message.
        Some(value) => {
            let muted = HighlightStyle {
                color: Some(rgb(theme.muted).into()),
                ..Default::default()
            };
            let around = [0..value.start, value.end..label.len()];
            div().child(
                StyledText::new(label.clone()).with_highlights(
                    around
                        .into_iter()
                        .filter(|range| !range.is_empty())
                        .map(|range| (range, muted)),
                ),
            )
        }
        None => div().child(label),
    };
    dropdown::dropdown(
        theme,
        id,
        label,
        enabled,
        open.map(|open| &open.list),
        on_open,
        on_pick,
        on_dismiss,
    )
}

/// Where Herdr's value sits in a label that follows Herdr
/// (`settings-use-herdr`), so the button can mute the words around it.
fn follow_herdr_value(label: &str) -> Option<Range<usize>> {
    // Formatted around a character no value holds, the message shows where
    // the value goes in any language.
    const MARK: &str = "\u{0}";
    let template = fl!("settings-use-herdr", value = MARK);
    let (before, after) = template.split_once(MARK)?;
    label.strip_prefix(before)?.strip_suffix(after)?;
    Some(before.len()..label.len() - after.len())
}

#[cfg(test)]
mod tests;
