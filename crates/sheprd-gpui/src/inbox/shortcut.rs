//! The system-wide shortcut that opens the inbox over any app.
//!
//! macOS registers it with the system's hot keys, which ask for no
//! Accessibility permission; Windows and X11 have their own. Wayland lets no
//! app take one, so there the desktop's own shortcuts run
//! `sheprd run floating_inbox`.
// i18n: migrated

use crate::{i18n::fl, keymap::parse_keystroke};
use gpui::{App, Keystroke, Modifiers};

/// The shortcuts Settings offers, first the one Sheprd starts with.
pub(crate) const CHOICES: [&str; 4] = if cfg!(target_os = "macos") {
    [
        "ctrl-cmd-i",
        "ctrl-cmd-space",
        "ctrl-alt-i",
        "alt-shift-cmd-i",
    ]
} else {
    [
        // Not Ctrl-Alt alone, which is AltGr on many keyboards.
        "ctrl-alt-shift-i",
        "ctrl-alt-space",
        "ctrl-shift-space",
        "alt-shift-i",
    ]
};

/// How the shortcut is doing, for Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum State {
    #[default]
    Off,
    On,
    /// It is not one a system-wide shortcut can be.
    Invalid,
    /// Another app holds it, or the system refused it.
    Taken,
    /// This desktop lets no app take one.
    Unsupported,
}

/// `text` as a keystroke that may be taken from every app: one with a
/// modifier other than Shift, or a function key.
pub(crate) fn parse(text: &str) -> Option<Keystroke> {
    let keystroke = parse_keystroke(text).ok()?;
    let Modifiers {
        control,
        alt,
        platform,
        ..
    } = keystroke.modifiers;
    let function = keystroke
        .key
        .strip_prefix('f')
        .is_some_and(|number| number.parse::<u8>().is_ok());
    (!keystroke.key.is_empty() && (control || alt || platform || function)).then_some(keystroke)
}

/// `text` as the platform writes a shortcut.
pub(crate) fn label(text: &str) -> String {
    let Some(keystroke) = parse(text) else {
        return text.to_owned();
    };
    let modifiers = keystroke.modifiers;
    let mac = cfg!(target_os = "macos");
    let mut parts: Vec<String> = [
        (modifiers.control, "⌃", "Ctrl"),   // i18n: data
        (modifiers.alt, "⌥", "Alt"),        // i18n: data
        (modifiers.shift, "⇧", "Shift"),    // i18n: data
        (modifiers.platform, "⌘", "Super"), // i18n: data
    ]
    .into_iter()
    .filter(|(held, ..)| *held)
    .map(|(_, symbol, name)| if mac { symbol } else { name }.to_owned())
    .collect();
    parts.push(if keystroke.key == "space" {
        fl!("inbox-key-space")
    } else {
        keystroke.key.to_uppercase()
    });
    parts.join(if mac { "" } else { "+" })
}

#[cfg(any(target_os = "macos", windows, target_os = "linux"))]
mod native {
    use super::{State, parse};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
    use gpui::{App, Context, Global};

    struct Shortcut {
        manager: GlobalHotKeyManager,
        taken: Option<HotKey>,
        state: State,
    }

    /// None where no shortcut can be taken.
    struct Installed(Option<Shortcut>);

    impl Global for Installed {}

    /// `text` as the system registers it: by the key's place on a US
    /// keyboard.
    pub(super) fn hot_key(text: &str) -> Option<HotKey> {
        let keystroke = parse(text)?;
        let modifiers = keystroke.modifiers;
        let mut parts: Vec<&str> = [
            (modifiers.control, "control"),
            (modifiers.alt, "alt"),
            (modifiers.shift, "shift"),
            (modifiers.platform, "super"),
        ]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .collect();
        // Media keys would be watched through an event tap, which asks for
        // the Accessibility permission.
        if keystroke.key.to_ascii_lowercase().contains("media") {
            return None;
        }
        parts.push(&keystroke.key);
        parts.join("+").parse().ok()
    }

    fn supported() -> bool {
        !cfg!(target_os = "linux")
            || (std::env::var_os("WAYLAND_DISPLAY").is_none()
                && std::env::var_os("DISPLAY").is_some())
    }

    /// Listens for the shortcut; [`apply`] chooses it. Only the app that
    /// answers for the whole machine calls this.
    pub(crate) fn install(cx: &mut App) {
        let manager = supported()
            .then(GlobalHotKeyManager::new)
            .and_then(|manager| {
                manager
                    .inspect_err(|error| tracing::warn!(%error, "No system-wide shortcuts"))
                    .ok()
            });
        let Some(manager) = manager else {
            cx.set_global(Installed(None));
            return;
        };
        let (pressed, presses) = async_channel::bounded(1);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                // One press waiting is enough: a second would close what the
                // first opens.
                let _ = pressed.try_send(());
            }
        }));
        cx.set_global(Installed(Some(Shortcut {
            manager,
            taken: None,
            state: State::Off,
        })));
        cx.spawn(async move |cx| {
            while presses.recv().await.is_ok() {
                cx.update(crate::inbox::toggle);
            }
        })
        .detach();
    }

    /// Takes `text` in place of the shortcut taken before; empty takes none.
    pub(crate) fn apply(text: &str, cx: &mut App) {
        if !cx.has_global::<Installed>() {
            return;
        }
        let Some(shortcut) = &mut cx.global_mut::<Installed>().0 else {
            return;
        };
        let wanted = hot_key(text);
        if wanted.is_some() && wanted == shortcut.taken {
            return;
        }
        if let Some(taken) = shortcut.taken.take()
            && let Err(error) = shortcut.manager.unregister(taken)
        {
            tracing::warn!(%error, "Cannot give back the inbox shortcut");
        }
        shortcut.state = match wanted {
            None if text.trim().is_empty() => State::Off,
            None => State::Invalid,
            Some(wanted) => match shortcut.manager.register(wanted) {
                Ok(()) => {
                    shortcut.taken = Some(wanted);
                    State::On
                }
                Err(error) => {
                    tracing::warn!(%error, "Cannot take the inbox shortcut");
                    State::Taken
                }
            },
        };
    }

    /// Calls `changed` for as long as the view lives whenever [`state`] may
    /// say something else.
    pub(crate) fn observe<T: 'static>(
        cx: &mut Context<T>,
        mut changed: impl FnMut(&mut T, &mut Context<T>) + 'static,
    ) {
        cx.observe_global::<Installed>(move |view, cx| changed(view, cx))
            .detach();
    }

    /// As on a desktop that lets no app take a shortcut.
    #[cfg(test)]
    pub(crate) fn unsupported(cx: &mut App) {
        cx.set_global(Installed(None));
    }

    /// None when this app does not take the shortcut: a second one, the
    /// demo, or a test.
    pub(crate) fn state(cx: &App) -> Option<State> {
        Some(match &cx.try_global::<Installed>()?.0 {
            Some(shortcut) => shortcut.state.clone(),
            None => State::Unsupported,
        })
    }
}

#[cfg(all(test, any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) use native::unsupported;
#[cfg(any(target_os = "macos", windows, target_os = "linux"))]
pub(crate) use native::{apply, install, observe, state};

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) fn observe<T: 'static>(
    _: &mut gpui::Context<T>,
    _: impl FnMut(&mut T, &mut gpui::Context<T>) + 'static,
) {
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) fn install(_: &mut App) {}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) fn apply(_: &str, _: &mut App) {}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) fn state(_: &App) -> Option<State> {
    Some(State::Unsupported)
}

/// What Settings adds under the shortcut when it does not work.
pub(crate) fn trouble(cx: &App) -> Option<String> {
    match state(cx)? {
        State::Off | State::On => None,
        State::Invalid => Some(fl!("inbox-shortcut-invalid")),
        State::Taken => Some(fl!("inbox-shortcut-taken")),
        State::Unsupported => Some(fl!("inbox-shortcut-unsupported")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{CHOICES, label, parse};

    #[test]
    fn only_keys_nobody_types_are_taken_from_every_app() {
        for text in CHOICES.into_iter().chain(["f13", "shift-f5", "ctrl-1"]) {
            assert!(parse(text).is_some(), "{text}");
            #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
            assert!(super::native::hot_key(text).is_some(), "{text}");
        }
        for text in ["", "i", "shift-i", "space", "nonsense-x"] {
            assert!(parse(text).is_none(), "{text}");
        }
    }

    #[test]
    fn a_shortcut_reads_as_the_platform_writes_it() {
        let expected = if cfg!(target_os = "macos") {
            "⌃⌥I"
        } else {
            "Ctrl+Alt+I" // i18n: data
        };
        assert_eq!(label("ctrl-alt-i"), expected);
        // One set by hand that cannot be read stays as written.
        assert_eq!(label("nonsense"), "nonsense");
    }
}
