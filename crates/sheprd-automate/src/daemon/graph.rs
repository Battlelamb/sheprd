//! Use the normal worker path, including caps, per-script exclusion and stop.
use super::*;
use crate::store::graph::Ready;

trait TaskExecutor {
    /// Claim atomically before dispatch. False leaves the task for a future tick.
    fn try_dispatch(&mut self, task: &Ready) -> bool;
}

// Launch at most one per tick so workers can reserve slots before the next
// admission check. A held task must not starve independent branches.
fn dispatch_ready(executor: &mut impl TaskExecutor, ready: &[Ready]) {
    for task in ready {
        if executor.try_dispatch(task) {
            break;
        }
    }
}

impl TaskExecutor for Daemon<'_> {
    fn try_dispatch(&mut self, task: &Ready) -> bool {
        let Some(script) = self.loaded.get(&task.path) else {
            return false;
        };
        if self.live.contains_key(&task.path)
            || script.fingerprint.hash != task.hash
            || runner::room(
                &self.store,
                &self.settings,
                &self.slots,
                &script.plan,
                &task.path,
            ) == 0
        {
            return false;
        }
        self.start_with_task(&task.path, 0, Reason::Manual, None, None, Some(task));
        self.live.contains_key(&task.path)
    }
}

impl Daemon<'_> {
    pub(super) fn tick_graphs(&mut self, paused: bool) -> Result<()> {
        self.store.settle_tasks()?;
        if !paused {
            let ready = self.store.ready_tasks()?;
            dispatch_ready(self, &ready);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
