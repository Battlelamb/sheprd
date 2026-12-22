//! A phone's size, held on a tmux terminal while its view is open: a
//! control client at the phone's size, which tmux sizes the window to as
//! its latest client. Once it detaches, tmux sizes the window back to the
//! clients left, as Herdr 1 does when a direct attach drops. Its output is
//! drained on a thread of its own and dropped: the view reads the screen.

use crate::hub::{Error, Result};
use sheprd_backend::{Backend, Role, Size, SurfaceUpdate, Terminal};
use sheprd_tmux::Tmux;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    thread,
    time::Duration,
};

/// How long the drain waits for output before it looks for a new size or
/// a drop.
const DRAIN: Duration = Duration::from_millis(250);
/// Sizes asked for and not applied yet; one more is refused, and the view
/// holds the terminal again.
const PENDING: usize = 4;

type Waker = Arc<dyn Fn() + Send + Sync>;

/// Held until dropped, which detaches the client within [`DRAIN`].
pub(crate) struct Hold {
    alive: Arc<AtomicBool>,
    sizes: SyncSender<Size>,
    stop: Arc<AtomicBool>,
    wake: Option<Waker>,
}

impl Hold {
    /// Holds `pane`'s terminal on `tmux` at `cols` by `rows`. Blocks on
    /// tmux: call it off the async threads.
    pub(in crate::hub) fn open(tmux: &Tmux, pane: &str, cols: u16, rows: u16) -> Result<Self> {
        let id = super::terminal_id(pane).ok_or(Error::UnknownChat)?;
        let size = Size::new(cols, rows).map_err(|_| Error::Response)?;
        let mut terminal = tmux.attach(&id, size, Role::Active)?;
        // An attach shows the pane at its size; a driver then asks for its own.
        terminal.resize(size)?;
        let wake = terminal.waker();
        let (sizes, pending) = sync_channel(PENDING);
        let alive = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let (running, stopping) = (alive.clone(), stop.clone());
        thread::Builder::new()
            .name("tmux-phone-size".into())
            .spawn(move || {
                drain(terminal, &pending, &stopping);
                running.store(false, Ordering::Release);
            })
            .map_err(|_| Error::NotConnected)?;
        Ok(Self {
            alive,
            sizes,
            stop,
            wake,
        })
    }

    /// Whether its client is still attached.
    pub(crate) fn is_attached(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Holds the terminal at a new size; false when it no longer can.
    pub(crate) fn resize(&self, cols: u16, rows: u16) -> bool {
        let Ok(size) = Size::new(cols, rows) else {
            return false;
        };
        if !self.is_attached() || self.sizes.try_send(size).is_err() {
            return false;
        }
        if let Some(wake) = &self.wake {
            wake();
        }
        true
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(wake) = &self.wake {
            wake();
        }
    }
}

/// Applies each size asked for and drops the output, until the hold is
/// dropped or the terminal ends; dropping `terminal` detaches its client.
fn drain(mut terminal: impl Terminal, sizes: &Receiver<Size>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        loop {
            match sizes.try_recv() {
                Ok(size) => {
                    if terminal.resize(size).is_err() {
                        return;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        match terminal.next(DRAIN) {
            Ok(updates) if updates.iter().any(|u| matches!(u, SurfaceUpdate::Ended(_))) => return,
            Ok(_) => {}
            Err(_) => return,
        }
    }
}
