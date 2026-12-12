//! Requests share outstanding discovery by target and directory. A slow
//! server can finish after a list reply and notify the clients that missed it.
use super::{Host, Record, host::Access};
use crate::Tool;
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const WORKERS: usize = 8;
const MAX_JOBS: usize = 64;
const LIST_WAIT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Discovery {
    queue: Mutex<Queue>,
    changed: Condvar,
}
#[derive(Default)]
struct Queue {
    workers: usize,
    jobs: Vec<Pending>,
}
struct Pending {
    job: Arc<Job>,
    running: bool,
    missed: Vec<Weak<AtomicU64>>,
}
struct Job {
    access: Access,
    record: Record,
    cwd: PathBuf,
    queued: Instant,
    tools: OnceLock<Option<Snapshot>>,
}
struct Snapshot {
    tools: Vec<Tool>,
    version: (Arc<AtomicU64>, u64),
}

// A handler only watches the upstream sessions in its last visible listing.
// Do not retain the session or hold its I/O lock while polling for changes.
pub(super) struct Watch {
    current: Arc<AtomicU64>,
    seen: Cell<u64>,
}
impl Watch {
    pub(super) fn changed(&self) -> bool {
        let now = self.current.load(Ordering::Relaxed);
        self.seen.replace(now) != now
    }
}
impl Queue {
    fn enqueue(&mut self, record: &Record, cwd: PathBuf, access: Access) -> Option<Arc<Job>> {
        if let Some(pending) = self
            .jobs
            .iter()
            .find(|p| p.job.record == *record && p.job.cwd == cwd && p.job.access == access)
        {
            return Some(pending.job.clone());
        }
        if self.jobs.len() >= MAX_JOBS {
            return None;
        }
        let job = Arc::new(Job {
            access,
            record: record.clone(),
            cwd,
            queued: Instant::now(),
            tools: OnceLock::new(),
        });
        self.jobs.push(Pending {
            job: job.clone(),
            running: false,
            missed: Vec::new(),
        });
        Some(job)
    }
}
impl Discovery {
    pub(super) fn list<'a>(
        &self,
        host: &Host,
        targets: impl Iterator<Item = (&'a Record, PathBuf, Access)>,
        revision: &Arc<AtomicU64>,
        watches: &mut Vec<Watch>,
    ) -> Vec<Tool> {
        let Ok(mut queue) = self.queue.lock() else {
            return vec![];
        };
        let jobs: Vec<_> = targets
            .filter_map(|(r, cwd, access)| queue.enqueue(r, cwd, access))
            .collect();
        while queue.workers < WORKERS.min(queue.jobs.len()) {
            let host = host.clone();
            if thread::Builder::new()
                .name("mcp-discover".into())
                .spawn(move || host.discovery.work(&host))
                .is_err()
            {
                if queue.workers == 0 {
                    queue.jobs.clear();
                    return vec![];
                }
                break;
            }
            queue.workers += 1;
        }
        let Ok((mut queue, _)) = self.changed.wait_timeout_while(queue, LIST_WAIT, |_| {
            // A job that already exhausted its budget must not delay every
            // subsequent list while the upstream is still connecting.
            jobs.iter()
                .any(|j| j.tools.get().is_none() && j.queued.elapsed() < LIST_WAIT)
        }) else {
            return vec![];
        };
        // Subscribe while still holding the completion lock. Results arriving
        // after this point belong to the next listing, even during cloning.
        let mut ready = Vec::new();
        for job in &jobs {
            if let Some(result) = job.tools.get() {
                if let Some(snapshot) = result {
                    ready.push((job, snapshot));
                }
            } else if let Some(pending) = queue.jobs.iter_mut().find(|p| Arc::ptr_eq(&p.job, job)) {
                let listener = Arc::downgrade(revision);
                pending
                    .missed
                    .retain(|old| old.strong_count() != 0 && !old.ptr_eq(&listener));
                pending.missed.push(listener);
            }
        }
        drop(queue);
        let Ok(current) = host.config.read() else {
            return vec![];
        };
        // Preserve configured order independently of completion order.
        ready
            .into_iter()
            .filter(|(j, _)| {
                current.find(&j.record.server.name).ok() == Some(&j.record)
                    && current.visible(&j.record, &j.access.agent, j.access.folder.as_deref())
                    && current.partition(&j.record, &j.access.agent) == j.access.partition
            })
            .flat_map(|(_, snapshot)| {
                let (current, listed) = &snapshot.version;
                watches.push(Watch {
                    current: current.clone(),
                    seen: Cell::new(*listed),
                });
                snapshot.tools.iter().cloned()
            })
            .collect()
    }

    fn work(&self, host: &Host) {
        loop {
            let job = {
                let Ok(mut queue) = self.queue.lock() else {
                    return;
                };
                let Some(pending) = queue.jobs.iter_mut().find(|p| !p.running) else {
                    queue.workers -= 1;
                    return;
                };
                pending.running = true;
                pending.job.clone()
            };
            let tools = host
                .with_access(&job.record, job.cwd.clone(), &job.access, |up| {
                    Ok(Snapshot {
                        tools: up.tools.clone(),
                        version: up.watch(),
                    })
                })
                .ok();
            let Ok(mut queue) = self.queue.lock() else {
                return;
            };
            if let Some(index) = queue.jobs.iter().position(|p| Arc::ptr_eq(&p.job, &job)) {
                let pending = queue.jobs.remove(index);
                // Even a successful empty list needs a watch on the next pass.
                if tools.is_some() {
                    for client in pending.missed.iter().filter_map(Weak::upgrade) {
                        client.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            let _ = job.tools.set(tools);
            self.changed.notify_all();
        }
    }
}
