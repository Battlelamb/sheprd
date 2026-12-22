//! The icons the app draws, over those the toolkit's controls bring.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        [$((
            concat!("icons/", $name, ".svg"),
            include_bytes!(concat!("../../../../assets/icons/", $name, ".svg")).as_slice(),
        )),*]
    };
}

const ICONS: [(&str, &[u8]); 26] = icons![
    // keep-sorted start
    "agent-claude",
    "agent-codex",
    "agent-copilot",
    "agent-cursor",
    "agent-gemini",
    "agent-generic",
    "agent-opencode",
    "close",
    "computer",
    "copy",
    "download",
    "fan-out",
    "hand",
    "library",
    "pause",
    "pencil",
    "pin",
    "play",
    "plug",
    "plus",
    "pulse",
    "settings",
    "shield",
    "stop",
    "trash",
    "user",
    // keep-sorted end
];

pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        match ICONS.iter().find(|(name, _)| *name == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut found = gpui_kit::assets::Assets.list(path)?;
        found.extend(
            ICONS
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(found)
    }
}
