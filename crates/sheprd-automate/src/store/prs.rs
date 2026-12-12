//! What each `on_pr` trigger fired on (kind `on-pr:<trigger>:<event>`, item
//! `owner/repo#N`, fingerprint the head commit) and since when it watches a
//! repository (kind `on-pr-watch:<trigger>:<event>`, item `owner/repo`), kept
//! as dispatches so they survive a daemon restart.

use super::Store;
use crate::Result;
use rusqlite::params;
use sheprd_automation::PrEvent;

/// One `on_pr` trigger. The event is part of its key, so a script edited to
/// watch another one starts over.
#[derive(Clone, Copy, Debug)]
pub struct PrTrigger<'a> {
    pub script: &'a str,
    pub index: usize,
    pub on: PrEvent,
}

impl PrTrigger<'_> {
    fn fired(&self) -> String {
        format!("on-pr:{}:{}", self.index, self.on.name())
    }

    fn watch(&self) -> String {
        format!("on-pr-watch:{}:{}", self.index, self.on.name())
    }
}

fn item(slug: &str, number: u64) -> String {
    format!("{slug}#{number}")
}

impl Store {
    /// Whether `trigger` already looked at the pull requests of `slug`.
    pub fn watches_prs(&self, trigger: PrTrigger<'_>, slug: &str) -> Result<bool> {
        self.has_dispatch(trigger.script, &trigger.watch(), slug, "")
    }

    /// Records that `trigger` watches `slug` from now on, with `already` the
    /// `(number, head)` of those in its state, which must not fire.
    pub fn start_pr_watch(
        &self,
        trigger: PrTrigger<'_>,
        slug: &str,
        already: &[(u64, &str)],
        now: i64,
    ) -> Result<()> {
        // The watch last: cut short, the next poll starts over.
        for (number, head) in already {
            self.record_fired_pr(trigger, slug, *number, head, now)?;
        }
        self.record_dispatch(trigger.script, &trigger.watch(), slug, "", None, now)
    }

    /// Forgets since when `script` watches, so that what happened while it
    /// was off does not fire once it is back.
    pub fn stop_pr_watch(&self, script: &str) -> Result<()> {
        // Asked on every tick: take the write lock only for something to write.
        let watching: bool = self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM dispatches
             WHERE script = ?1 AND kind LIKE 'on-pr-watch:%')",
            params![script],
            |row| row.get(0),
        )?;
        if !watching {
            return Ok(());
        }
        self.connection.execute(
            "DELETE FROM dispatches WHERE script = ?1 AND kind LIKE 'on-pr-watch:%'",
            params![script],
        )?;
        Ok(())
    }

    /// Whether `trigger` fired on commit `head` of the pull request.
    pub fn fired_pr(
        &self,
        trigger: PrTrigger<'_>,
        slug: &str,
        number: u64,
        head: &str,
    ) -> Result<bool> {
        self.has_dispatch(trigger.script, &trigger.fired(), &item(slug, number), head)
    }

    /// Forgets that `trigger` fired on the pull request, so that it fires
    /// again while its state holds.
    pub fn forget_fired_pr(&self, trigger: PrTrigger<'_>, slug: &str, number: u64) -> Result<()> {
        self.connection.execute(
            "DELETE FROM dispatches WHERE script = ?1 AND kind = ?2 AND item_key = ?3",
            params![trigger.script, trigger.fired(), item(slug, number)],
        )?;
        Ok(())
    }

    pub fn record_fired_pr(
        &self,
        trigger: PrTrigger<'_>,
        slug: &str,
        number: u64,
        head: &str,
        now: i64,
    ) -> Result<()> {
        self.record_dispatch(
            trigger.script,
            &trigger.fired(),
            &item(slug, number),
            head,
            None,
            now,
        )
    }
}

impl Store {
    // One cursor per approved binding. Replace it atomically, including any
    // pending digest, without a schema change for older daemon builds.
    pub(crate) fn linked_cursor(&self, path: &str, key: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self.connection.query_row("SELECT fingerprint FROM dispatches WHERE script=?1 AND kind='linked-pr' AND item_key=?2",
            params![path,key],|row|row.get(0)).optional()?)
    }

    // A pause or stop clears this row in the same transaction as the
    // switch. An in-flight reader must never restore a discarded update.
    pub(crate) fn save_linked_cursor(
        &self,
        path: &str,
        key: &str,
        previous: Option<&str>,
        value: &str,
        now: i64,
    ) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        if self.linked_cursor(path, key)?.as_deref() != previous {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM dispatches WHERE script=?1 AND kind='linked-pr' AND item_key=?2",
            params![path, key],
        )?;
        tx.execute("INSERT INTO dispatches(script,kind,item_key,fingerprint,dispatched_at) VALUES(?1,'linked-pr',?2,?3,?4)",params![path,key,value,now])?;
        tx.commit()?;
        Ok(true)
    }
}
