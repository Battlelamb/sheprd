//! The primary desktop is the meeting point for connected machines. A
//! discovery round has no dependency on a local checkout or an open chat UI.
use crate::{teleport::Host, traces::replication};
use sheprd_memory::pod::network::{Exchange, MAX_BYTES, Network, Snapshot};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(12);
const CONCURRENT: usize = 4;
type Hosts = BTreeMap<String, Host>;

pub(crate) fn install(cx: &mut gpui::App) {
    cx.spawn(async move |cx| {
        let mut discovery = Discovery::default();
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            cx.update(|cx| {
                let hosts = replication::wanted_for(cx, |view| view.config.features.virtual_pods)
                    .into_iter()
                    .map(|(key, peer)| (key, peer.host))
                    .collect();
                discovery.poll(hosts);
            });
        }
    })
    .detach();
}

struct Job {
    cancelled: Arc<AtomicBool>,
    done: mpsc::Receiver<BTreeSet<String>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct Discovery {
    hosts: Hosts,
    delivered: BTreeSet<String>,
    next: Option<Instant>,
    job: Option<Job>,
}

impl Discovery {
    fn poll(&mut self, hosts: Hosts) {
        if self.hosts != hosts {
            if let Some(job) = &self.job {
                job.cancelled.store(true, Ordering::Release);
            }
            self.hosts = hosts;
            self.next = None;
        }
        if let Some(job) = &self.job {
            match job.done.try_recv() {
                Ok(delivered) => self.delivered = delivered,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
            self.job = None;
        }
        if self.hosts.is_empty() || self.next.is_some_and(|next| Instant::now() < next) {
            return;
        }
        self.next = Some(Instant::now() + INTERVAL);
        let hosts = self.hosts.clone();
        let previous = self.delivered.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let (send, done) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("pod-discovery".into())
            .spawn(move || {
                let result = round(&hosts, &previous, &flag).unwrap_or(previous);
                let _ = send.send(result);
            })
            .is_ok()
        {
            self.job = Some(Job { cancelled, done });
        }
    }
}

// Limit concurrent connections and keep a slow machine off the UI thread.
fn visit<T: Send>(
    hosts: &Hosts,
    cancelled: &AtomicBool,
    f: impl Fn(&str, &Host) -> Option<T> + Sync,
) -> BTreeMap<String, T> {
    let mut results = BTreeMap::new();
    let entries: Vec<_> = hosts.iter().collect();
    for chunk in entries.chunks(CONCURRENT) {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        std::thread::scope(|scope| {
            let mut jobs = Vec::new();
            let f = &f;
            for &(key, host) in chunk {
                if let Ok(job) = std::thread::Builder::new()
                    .name("pod-host".into())
                    .spawn_scoped(scope, move || f(key, host))
                {
                    jobs.push((key, job));
                }
            }
            for (key, job) in jobs {
                if let Ok(Some(result)) = job.join() {
                    results.insert(key.clone(), result);
                }
            }
        });
    }
    results
}

fn exchange(host: &Host, message: Exchange, cancelled: &AtomicBool) -> Option<Exchange> {
    let input = message.encode().ok()?;
    let mut output = Vec::new();
    let script = crate::chat::remote_program_script("pod exchange"); // i18n: data
    host.stream(
        &script,
        input.as_slice(),
        &mut output,
        sheprd_client::ScriptLimits {
            output: MAX_BYTES as u64,
            idle: Duration::from_secs(5),
        },
        cancelled,
    )
    .ok()?;
    Exchange::decode(&output).ok()
}

fn round(
    hosts: &Hosts,
    previous: &BTreeSet<String>,
    cancelled: &AtomicBool,
) -> sheprd_memory::Result<BTreeSet<String>> {
    let mut network = Network::open()?;
    let remote = visit(hosts, cancelled, |_, host| {
        match exchange(host, Exchange::PullV1, cancelled)? {
            Exchange::LocalV1(snapshot) => Some(snapshot),
            _ => None,
        }
    });
    if cancelled.load(Ordering::Acquire) {
        return Ok(previous.clone());
    }
    let now = chrono::Utc::now().timestamp();
    let local = network.snapshot(now)?;
    network.receive(&local.for_host(&local, remote.values()), now)?;
    let delivered = visit(hosts, cancelled, |key, host| {
        let target: &Snapshot = remote.get(key)?;
        let matches = local.for_host(target, std::iter::once(&local).chain(remote.values()));
        let active = !matches.is_empty();
        // A withdrawal also needs a delivery. Quiet hosts only get a pull.
        if active || previous.contains(key) {
            return match exchange(host, Exchange::DeliverV1(matches), cancelled) {
                Some(Exchange::AckV1) => Some(active),
                _ => None,
            };
        }
        Some(false)
    });
    Ok(hosts
        .keys()
        .filter(|key| {
            delivered
                .get(*key)
                .copied()
                .unwrap_or_else(|| previous.contains(*key))
        })
        .cloned()
        .collect())
}
