//! Previews of pages and links, made by an app that showed one: a page has
//! no picture of its own until something draws it, nor a link until its
//! site's social card is read. Any computer may make one,
//! so a preview fills an item's missing one wherever it arrives, apart from
//! the item's own fields, which only its own computer changes.
use rusqlite::{OptionalExtension as _, Transaction, TransactionBehavior, params};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::{Library, hex, keep_thumb, next, now_ms, uuid};
use crate::{Kind, Result, thumb};

/// The page items holding some bytes that have no preview yet.
const UNSHOWN: &str =
    "SELECT id, own, version FROM items WHERE kind = ?1 AND sha = ?2 AND has_thumb = 0";

impl Library {
    /// Whether a page item holding `html` waits for a preview, so a
    /// screenshot of it would be kept.
    pub fn page_unshown(&self, html: &[u8]) -> Result<bool> {
        let sha = hex(&Sha256::digest(html));
        let mut statement = self.connection.prepare(UNSHOWN)?;
        Ok(statement.exists(params![Kind::Mockup.name(), sha])?)
    }

    /// Keeps `picture`, a screenshot of the page `html` as it showed, as the
    /// preview of every page item holding those bytes that has none; how
    /// many it gave one. Each changes, so other computers read it.
    pub fn show_page(&mut self, html: &[u8], picture: &[u8]) -> Result<usize> {
        let sha = hex(&Sha256::digest(html));
        // Encoded before the lock, and the items read under it, so a
        // preview kept meanwhile is not replaced.
        let Some(jpeg) = thumb::of_page(picture) else {
            return Ok(0);
        };
        self.give_previews(UNSHOWN, (Kind::Mockup.name(), sha), &jpeg)
    }

    /// Keeps `picture`, the social card of the site at `url`, as the preview
    /// of every link to it that has none; how many it gave one.
    pub fn show_link(&mut self, url: &str, picture: &[u8]) -> Result<usize> {
        let Some(jpeg) = thumb::of(picture) else {
            return Ok(0);
        };
        self.give_previews(
            "SELECT id, own, version FROM items WHERE kind = ?1 AND url = ?2 AND has_thumb = 0",
            (Kind::Link.name(), url),
            &jpeg,
        )
    }

    /// Gives `jpeg` to the items `unshown` selects with `params`, read under
    /// the write lock. Each changes, so other computers read it.
    fn give_previews(
        &mut self,
        unshown: &str,
        params: impl rusqlite::Params,
        jpeg: &[u8],
    ) -> Result<usize> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<(Uuid, bool, i64)> = {
            let mut statement = transaction.prepare(unshown)?;
            statement
                .query_map(params, |row| Ok((uuid(row, 0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (id, own, version) in &ids {
            let seq = next(&transaction)?;
            // Another computer's item keeps its version, so what its own
            // computer says of it later still wins; the preview reaches it
            // through `fill_thumb`.
            let version = if *own {
                now_ms().max(version.saturating_add(1))
            } else {
                *version
            };
            transaction.execute(
                "UPDATE items SET has_thumb = 1, seq = ?2, version = ?3 WHERE id = ?1",
                params![id.to_string(), seq, version],
            )?;
            keep_thumb(&transaction, *id, Some(jpeg))?;
        }
        transaction.commit()?;
        Ok(ids.len())
    }
}

/// Keeps `jpeg` as item `id`'s preview when it has none, moving it in the
/// order of changes so the computers that read this one get it too.
pub(super) fn fill_thumb(
    transaction: &Transaction<'_>,
    id: Uuid,
    jpeg: Option<&[u8]>,
) -> Result<()> {
    let Some(jpeg) = jpeg else {
        return Ok(());
    };
    let missing = transaction
        .query_row(
            "SELECT 1 FROM items WHERE id = ?1 AND has_thumb = 0",
            [id.to_string()],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if missing {
        let seq = next(transaction)?;
        transaction.execute(
            "UPDATE items SET has_thumb = 1, seq = ?2 WHERE id = ?1",
            params![id.to_string(), seq],
        )?;
        keep_thumb(transaction, id, Some(jpeg))?;
    }
    Ok(())
}
