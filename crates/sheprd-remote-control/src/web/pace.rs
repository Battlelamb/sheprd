//! When a followed terminal's screen is read next. Herdr's API has no
//! output events, so screens are read on a timer; a phone that types
//! raises [`Typed`] for the pane, and its followers read at once and again
//! shortly after, so the echo comes back without waiting out the timer.

use crate::control::DeviceId;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::broadcast::{self, error::RecvError},
    time::Instant,
};

/// How often a terminal's screen is read while a phone follows it.
const SCREEN_INTERVAL: Duration = Duration::from_millis(300);
/// Reads after input reaches a pane, from when it did: at once for a shell
/// echoing in place, then twice more for a program slower to redraw.
const ECHO_READS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(50),
    Duration::from_millis(150),
];
/// Typing signals held for a slow follower; one that falls behind reads
/// as if its pane was typed into.
const TYPED_QUEUE: usize = 64;

/// The panes phones type into, as they do.
pub(crate) struct Typed {
    /// The pane of each input, for every follower's echo reads.
    signals: broadcast::Sender<String>,
    /// Who hears of their own typing. Marked in place rather than sent, so
    /// a follower that reads nothing for a while misses none of it, however
    /// much is typed elsewhere.
    own: Mutex<Vec<Own>>,
}

struct Own {
    pane: String,
    device: DeviceId,
    typed: Weak<AtomicBool>,
}

/// Whether one device typed into one pane, marked as it does.
#[derive(Clone)]
pub(crate) struct OwnTyping(Arc<AtomicBool>);

impl OwnTyping {
    /// Whether it typed since the last time this was asked.
    pub(crate) fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

impl Default for Typed {
    fn default() -> Self {
        Self {
            signals: broadcast::channel(TYPED_QUEUE).0,
            own: Mutex::default(),
        }
    }
}

impl Typed {
    /// Input reached `pane`.
    pub(crate) fn typed(&self, pane: &str) {
        // No follower is not a failure: nobody watches that pane.
        let _ = self.signals.send(pane.to_owned());
    }

    /// `device` typed into `pane`.
    pub(crate) fn typed_by(&self, pane: &str, device: &DeviceId) {
        // Marked first, so the reads the signal brings see it.
        for own in self.own().iter() {
            if own.pane == pane
                && own.device == *device
                && let Some(typed) = own.typed.upgrade()
            {
                typed.store(true, Ordering::Release);
            }
        }
        self.typed(pane);
    }

    /// Hears when `device` types into `pane`, from now until dropped.
    pub(crate) fn own_typing(&self, pane: &str, device: &DeviceId) -> OwnTyping {
        let typed = Arc::new(AtomicBool::new(false));
        let mut own = self.own();
        own.retain(|own| own.typed.strong_count() > 0);
        own.push(Own {
            pane: pane.to_owned(),
            device: device.clone(),
            typed: Arc::downgrade(&typed),
        });
        OwnTyping(typed)
    }

    fn own(&self) -> std::sync::MutexGuard<'_, Vec<Own>> {
        self.own.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The read timing for one follower of `pane`.
    pub(crate) fn pace(&self, pane: &str) -> Pace {
        Pace {
            echoes: VecDeque::new(),
            own: None,
            pane: pane.to_owned(),
            typed: Some(self.signals.subscribe()),
        }
    }

    /// The read timing for `device`'s follower of `pane`, which also hears
    /// when that device typed into it.
    pub(crate) fn pace_for(&self, pane: &str, device: &DeviceId) -> Pace {
        Pace {
            own: Some(self.own_typing(pane, device)),
            ..self.pace(pane)
        }
    }
}

/// One follower's read timing: every [`SCREEN_INTERVAL`], and the
/// [`ECHO_READS`] after its pane is typed into.
pub(crate) struct Pace {
    /// Reads due for an echo, earliest first.
    echoes: VecDeque<Instant>,
    /// The following device's typing, when it is known.
    own: Option<OwnTyping>,
    pane: String,
    /// `None` once the sender is gone, which leaves only the timer.
    typed: Option<broadcast::Receiver<String>>,
}

impl Pace {
    /// Waits until the screen is due to be read again.
    pub(crate) async fn wait(&mut self) {
        let regular = Instant::now() + SCREEN_INTERVAL;
        loop {
            let due = self
                .echoes
                .front()
                .map_or(regular, |echo| regular.min(*echo));
            let typed = async {
                match &mut self.typed {
                    Some(typed) => typed.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = tokio::time::sleep_until(due) => break,
                signal = typed => match signal {
                    Ok(pane) if pane == self.pane => self.typed_now(),
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => self.typed_now(),
                    Err(RecvError::Closed) => self.typed = None,
                },
            }
        }
        // This read covers every echo due by now.
        let now = Instant::now();
        while self.echoes.front().is_some_and(|echo| *echo <= now) {
            self.echoes.pop_front();
        }
    }

    /// Whether the following device typed into the pane since the last
    /// time this was asked.
    pub(crate) fn typed_here(&self) -> bool {
        self.own.as_ref().is_some_and(OwnTyping::take)
    }

    fn typed_now(&mut self) {
        let now = Instant::now();
        self.echoes = ECHO_READS.iter().map(|delay| now + *delay).collect();
    }
}
