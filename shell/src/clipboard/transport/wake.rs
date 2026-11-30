use super::{Command, error};
use rustix::{
    event::{EventfdFlags, eventfd},
    io::{Errno, read, write},
};
use std::{
    os::fd::OwnedFd,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::mpsc;

fn new_signal() -> rustix::io::Result<OwnedFd> {
    eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)
}

fn signal(fd: &OwnedFd) {
    // A saturated counter is already readable. The owned descriptor stays open.
    while write(fd, &1_u64.to_ne_bytes()) == Err(Errno::INTR) {}
}

/// Authority over clipboard history or a restored selection. Once revoked, it
/// stays revoked for the lifetime of the owner.
pub struct Authority {
    active: AtomicBool,
    revocation: Mutex<Option<Arc<OwnedFd>>>,
}

impl Authority {
    #[must_use]
    pub fn new(active: bool) -> Self {
        Self {
            active: AtomicBool::new(active),
            revocation: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn revoke(&self) {
        self.active.store(false, Ordering::Release);
        let revocation = self
            .revocation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(fd) = revocation.as_ref() {
            signal(fd);
        }
    }

    pub(super) fn watch_revocation(&self) -> rustix::io::Result<Arc<OwnedFd>> {
        let mut revocation = self
            .revocation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(fd) = revocation.as_ref() {
            return Ok(Arc::clone(fd));
        }
        let fd = Arc::new(new_signal()?);
        if !self.is_active() {
            signal(&fd);
        }
        *revocation = Some(Arc::clone(&fd));
        // Revocation is permanent. Each observing transport sees readiness
        // until it releases the selection, so this counter is never drained.
        Ok(fd)
    }
}

struct Control {
    fd: OwnedFd,
    stopped: AtomicBool,
}

struct WakeOnDrop(Arc<Control>);

impl WakeOnDrop {
    fn notify(&self) {
        signal(&self.0.fd);
    }
}

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        self.notify();
    }
}

struct Sender {
    // Drop the channel sender before waking the worker on the last drop.
    tx: mpsc::Sender<Command>,
    on_close: WakeOnDrop,
}

#[derive(Clone)]
pub struct CommandSender(Arc<Sender>);

impl CommandSender {
    pub fn try_send(&self, command: Command) -> Result<(), mpsc::error::TrySendError<Command>> {
        self.0.tx.try_send(command)?;
        self.0.on_close.notify();
        Ok(())
    }
}

pub struct Commands {
    rx: mpsc::Receiver<Command>,
    control: Arc<Control>,
}

impl Commands {
    pub fn try_recv(&mut self) -> Result<Command, mpsc::error::TryRecvError> {
        self.rx.try_recv()
    }

    pub(super) fn wake_fd(&self) -> &OwnedFd {
        &self.control.fd
    }

    pub(super) fn has_pending(&self) -> bool {
        !self.rx.is_empty()
    }

    pub(super) fn drain_wake(&self) {
        while read(self.wake_fd(), &mut [0_u8; 8]) == Err(Errno::INTR) {}
    }

    pub(super) fn is_running(&self) -> bool {
        !self.control.stopped.load(Ordering::Acquire)
    }
}

/// Stops the blocking worker when the subscription is dropped, even while a
/// command sender still exists in the Shell state.
pub struct Stop(Arc<Control>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Release);
        signal(&self.0.fd);
    }
}

pub fn channel(capacity: usize) -> Result<(CommandSender, Commands, Stop), String> {
    let control = Arc::new(Control {
        fd: new_signal().map_err(error)?,
        stopped: AtomicBool::new(false),
    });
    let (tx, rx) = mpsc::channel(capacity);
    Ok((
        CommandSender(Arc::new(Sender {
            tx,
            on_close: WakeOnDrop(Arc::clone(&control)),
        })),
        Commands {
            rx,
            control: Arc::clone(&control),
        },
        Stop(control),
    ))
}
