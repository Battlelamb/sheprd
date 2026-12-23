//! The app's colors, light and dark, and the toolkit's controls in them.

use gpui::{App, Hsla, Pixels, SharedString, Window, WindowAppearance, px, rgb};
use gpui_kit::component::{Theme, ThemeConfig, ThemeConfigColors, ThemeMode};
use sheprd_vm_menubar::overview::Driving;
use std::rc::Rc;

pub(crate) const RADIUS: Pixels = px(7.);
pub(crate) const CARD_RADIUS: Pixels = px(10.);

/// Colors by meaning. Orange is the person, blue an agent, amber an agent that
/// needs the person; nothing else uses them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Palette {
    pub(crate) window: Hsla,
    pub(crate) side: Hsla,
    pub(crate) card: Hsla,
    pub(crate) ink: Hsla,
    pub(crate) sub: Hsla,
    pub(crate) faint: Hsla,
    pub(crate) line: Hsla,
    pub(crate) hover: Hsla,
    pub(crate) selected: Hsla,
    pub(crate) you: Hsla,
    pub(crate) you_wash: Hsla,
    pub(crate) on_you: Hsla,
    pub(crate) agent: Hsla,
    pub(crate) agent_wash: Hsla,
    pub(crate) need: Hsla,
    pub(crate) need_wash: Hsla,
    pub(crate) running: Hsla,
    pub(crate) danger: Hsla,
    /// Behind a switch that is off, and the part that moves.
    track: Hsla,
    thumb: Hsla,
}

const LIGHT: [u32; 20] = [
    0xfbfbfa, 0xeff1f2, 0xffffff, 0x20262c, 0x5b6670, 0x737d87, 0xdde1e4, 0xe6e9eb, 0xdde3e8,
    0xb94d1a, 0xfbe9df, 0xffffff, 0x2a67a8, 0xe3edf8, 0x8f5a00, 0xfdf0d3, 0x2f8a55, 0xbd3030,
    0xc3cacf, 0xffffff,
];
const DARK: [u32; 20] = [
    0x1d2126, 0x24292f, 0x282e34, 0xe9edf0, 0xa4afb8, 0x8c97a1, 0x363d44, 0x30363d, 0x39414a,
    0xf08a50, 0x45291b, 0x26140a, 0x74adec, 0x1f344b, 0xecb64c, 0x43351a, 0x5cc08a, 0xf07a7a,
    0x59646e, 0xffffff,
];

impl Palette {
    pub(crate) fn of(window: &Window) -> Self {
        Self::new(is_dark(window.appearance()))
    }

    pub(crate) fn new(dark: bool) -> Self {
        let c = |index: usize| -> Hsla { rgb(if dark { DARK } else { LIGHT }[index]).into() };
        Self {
            window: c(0),
            side: c(1),
            card: c(2),
            ink: c(3),
            sub: c(4),
            faint: c(5),
            line: c(6),
            hover: c(7),
            selected: c(8),
            you: c(9),
            you_wash: c(10),
            on_you: c(11),
            agent: c(12),
            agent_wash: c(13),
            need: c(14),
            need_wash: c(15),
            running: c(16),
            danger: c(17),
            track: c(18),
            thumb: c(19),
        }
    }

    /// Ink and wash for whoever drives.
    pub(crate) fn driving(&self, driving: Driving) -> (Hsla, Hsla) {
        match driving {
            Driving::Nobody => (self.faint, self.side),
            Driving::You => (self.you, self.you_wash),
            Driving::Agent => (self.agent, self.agent_wash),
            Driving::NeedsYou => (self.need, self.need_wash),
        }
    }
}

fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Puts the toolkit's fields, switches, and menus in the app's colors, for the
/// appearance the system has now.
pub(crate) fn apply(appearance: WindowAppearance, cx: &mut App) {
    let dark = is_dark(appearance);
    let palette = Palette::new(dark);
    let color = |color: Hsla| -> Option<SharedString> {
        let rgba = color.to_rgb();
        let byte = |channel: f32| (channel * 255.).round() as u8;
        Some(
            format!(
                "#{:02x}{:02x}{:02x}",
                byte(rgba.r),
                byte(rgba.g),
                byte(rgba.b)
            )
            .into(),
        )
    };
    let mut colors = ThemeConfigColors::default();
    colors.accent = color(palette.hover);
    colors.accent_foreground = color(palette.ink);
    colors.background = color(palette.card);
    colors.border = color(palette.line);
    colors.caret = color(palette.ink);
    colors.danger = color(palette.danger);
    colors.foreground = color(palette.ink);
    colors.input = color(palette.line);
    colors.list_active = color(palette.selected);
    colors.list_hover = color(palette.hover);
    colors.muted = color(palette.side);
    colors.muted_foreground = color(palette.sub);
    colors.popover = color(palette.card);
    colors.popover_foreground = color(palette.ink);
    colors.primary = color(palette.running);
    colors.primary_foreground = color(palette.window);
    colors.ring = color(palette.agent);
    colors.secondary = color(palette.side);
    colors.secondary_foreground = color(palette.ink);
    colors.switch = color(palette.track);
    colors.switch_thumb = color(palette.thumb);
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    // `ThemeConfig` is non-exhaustive: start from its default.
    let mut config = ThemeConfig::default();
    config.colors = colors;
    config.font_size = Some(13.);
    config.mode = mode;
    config.name = "Sheprd VM".into();
    let config = Rc::new(config);
    let theme = Theme::global_mut(cx);
    if dark {
        theme.dark_theme = config;
    } else {
        theme.light_theme = config;
    }
    Theme::change(mode, None, cx);
    Theme::global_mut(cx).font_size = px(13.);
}
