//! Sharing the You page on X. X's new-post address cannot carry an image,
//! so the card is drawn off the UI thread, put on the clipboard, and saved
//! beside the person's downloads; then X opens with the post's text filled
//! in, and a toast says to paste the card.

use crate::{SheprdWindow, i18n::fl};
use gpui::{ClipboardItem, Context, Image, ImageFormat};
use sheprd_traces::habits::{
    Summary,
    card::{self, Design},
    share,
};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Where the card is saved: Downloads when there is one, else the app's
/// private state directory, never a directory other users can write.
fn folder() -> Option<PathBuf> {
    let downloads = std::env::home_dir()
        .map(|home| home.join("Downloads")) // i18n: data
        .filter(|downloads| downloads.is_dir());
    downloads.or_else(|| {
        let cards = sheprd_client::local_path::state_dir()?
            .join("habits")
            .join("cards"); // i18n: data
        std::fs::create_dir_all(&cards).ok()?;
        Some(cards)
    })
}

/// `Sheprd-You-30d-receipt-2026-12-09.png`, or `…-2.png` and on when taken.
fn name(summary: &Summary, design: Design, attempt: u32) -> String {
    let date = chrono::Local::now().date_naive();
    let range = summary.range.as_str();
    let design = design.as_str();
    if attempt == 0 {
        format!("Sheprd-You-{range}-{design}-{date}.png") // i18n: data
    } else {
        format!("Sheprd-You-{range}-{design}-{date}-{}.png", attempt + 1) // i18n: data
    }
}

/// The most names tried before giving up on a folder full of cards.
const ATTEMPTS: u32 = 100;

/// Why the card could not be made.
#[derive(Debug)]
enum Failure {
    Draw(card::Error),
    NoFolder,
    Save(PathBuf, io::Error),
}

impl Failure {
    fn message(&self) -> String {
        match self {
            Self::Draw(error) => fl!("usage-you-share-draw-failed", error = error.to_string()),
            Self::NoFolder => fl!("usage-you-share-no-folder"),
            Self::Save(path, error) => fl!(
                "usage-you-share-save-failed",
                path = path.display().to_string(),
                error = error.to_string()
            ),
        }
    }
}

/// Draws the card and saves it in `folder` under a name no file holds
/// yet: creating it fails on anything already there, a link included, so
/// a save never writes through to another file.
fn draw(summary: &Summary, design: Design, folder: &Path) -> Result<(Vec<u8>, PathBuf), Failure> {
    let png = card::png(summary, design).map_err(Failure::Draw)?;
    let mut last = None;
    for attempt in 0..ATTEMPTS {
        let path = folder.join(name(summary, design, attempt));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(&png)
                    .map_err(|error| Failure::Save(path.clone(), error))?;
                return Ok((png, path));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last = Some((path, error))
            }
            Err(error) => return Err(Failure::Save(path, error)),
        }
    }
    Err(last.map_or(Failure::NoFolder, |(path, error)| {
        Failure::Save(path, error)
    }))
}

impl SheprdWindow {
    pub(crate) fn usage_you_sharing(&self) -> bool {
        self.usage_you.sharing.is_some()
    }

    /// Copies and saves the card of `summary`, the one the picker
    /// previewed, in `design`, then opens X with its text.
    pub(super) fn share_usage_you(
        &mut self,
        design: Design,
        summary: Arc<Summary>,
        cx: &mut Context<Self>,
    ) {
        if self.usage_you.sharing.is_some() {
            return;
        }
        self.usage_you.design = design;
        let intent = share::intent(&summary);
        let work = cx.background_executor().spawn(async move {
            let folder = folder().ok_or(Failure::NoFolder)?;
            draw(&summary, design, &folder)
        });
        self.usage_you.sharing = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.usage_you.sharing = None;
                match result {
                    Ok((png, path)) => {
                        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                            ImageFormat::Png,
                            png,
                        )));
                        cx.open_url(&intent);
                        this.local_transfer_notice(
                            &fl!("usage-you-share-done-title"),
                            fl!("usage-you-share-done", path = path.display().to_string()),
                            cx,
                        );
                    }
                    Err(error) => this.local_transfer_notice(
                        &fl!("usage-you-share-failed-title"),
                        error.message(),
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Failure, draw, name};
    use sheprd_traces::habits::{
        Query, Range, Summary,
        card::{self, Design},
    };

    fn drawn(summary: &Summary, dir: &std::path::Path) -> Option<std::path::PathBuf> {
        match draw(summary, Design::Receipt, dir) {
            Ok((png, path)) => {
                assert!(png.starts_with(b"\x89PNG"));
                Some(path)
            }
            // A computer without fonts cannot draw; any other failure is a bug.
            Err(Failure::Draw(card::Error::NoFonts)) => None,
            Err(error) => panic!("{error:?}"),
        }
    }

    #[test]
    fn the_card_never_writes_over_a_file_already_there() {
        let summary = Summary::empty(&Query::ending(Range::Week, 1_794_916_800_000, 0, None));
        assert!(name(&summary, Design::Receipt, 0).starts_with("Sheprd-You-7d-receipt-"));
        assert!(name(&summary, Design::Receipt, 1).ends_with("-2.png"));
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
        // Someone else's file, or a link to one, at the card's name stays.
        let taken = dir.path().join(name(&summary, Design::Receipt, 0));
        std::fs::write(&taken, b"theirs").unwrap_or_else(|error| panic!("{error}"));
        let Some(path) = drawn(&summary, dir.path()) else {
            return;
        };
        assert_eq!(std::fs::read(&taken).ok().as_deref(), Some(&b"theirs"[..]));
        assert_eq!(path, dir.path().join(name(&summary, Design::Receipt, 1)));
    }
}
