//! Requests share outstanding discovery by target and directory. A slow
//! server can finish after a list reply and notify the clients that missed it.
use super::{Host, Record};
use crate::Tool;
use std::{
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
    record: Record,
    cwd: PathBuf,
    queued: Instant,
    tools: OnceLock<Vec<Tool>>,
}
impl Queue {
    fn enqueue(&mut self, record: &Record, cwd: PathBuf) -> Option<Arc<Job>> {
        if let Some(pending) = self
            .jobs
            .iter()
            .find(|p| p.job.record == *record && p.job.cwd == cwd)
        {
            return Some(pending.job.clone());
        }
        if self.jobs.len() >= MAX_JOBS {
            return None;
        }
        let job = Arc::new(Job {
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
        targets: impl Iterator<Item = (&'a Record, PathBuf)>,
        revision: &Arc<AtomicU64>,
    ) -> Vec<Tool> {
        let Ok(mut queue) = self.queue.lock() else {
            return vec![];
        };
        let jobs: Vec<_> = targets
            .filter_map(|(r, cwd)| queue.enqueue(r, cwd))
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
            if let Some(tools) = job.tools.get() {
                ready.push((&job.record, tools));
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
            .filter(|(r, _)| current.find(&r.server.name).ok() == Some(*r) && current.trusted(r))
            .flat_map(|(_, tools)| tools.iter().cloned())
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
                .with(&job.record, job.cwd.clone(), |up| Ok(up.tools.clone()))
                .unwrap_or_default();
            let Ok(mut queue) = self.queue.lock() else {
                return;
            };
            if let Some(index) = queue.jobs.iter().position(|p| Arc::ptr_eq(&p.job, &job)) {
                let pending = queue.jobs.remove(index);
                if !tools.is_empty() {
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
