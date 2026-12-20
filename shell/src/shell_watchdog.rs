use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_millis(500);
type Activity = (&'static str, Instant);
static STATE: Mutex<Option<Activity>> = Mutex::new(None);
// Set only while idle. During animation the pending timer observes the
// current handler without requesting a wake on every event.
static IDLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WAKE: Condvar = Condvar::new();

pub(super) struct Guard;

pub(super) fn enter(operation: &'static str) -> Guard {
    static START: OnceLock<()> = OnceLock::new();
    START.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("ui-watchdog".into())
            .spawn(watch);
    });
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    *state = Some((operation, Instant::now()));
    if IDLE.swap(false, std::sync::atomic::Ordering::Relaxed) {
        WAKE.notify_one();
    }
    Guard
}

impl Drop for Guard {
    fn drop(&mut self) {
        *STATE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

fn watch() {
    let mut reported = None;
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        let Some((operation, start)) = state.filter(|(_, start)| reported != Some(*start)) else {
            IDLE.store(true, std::sync::atomic::Ordering::Relaxed);
            state = WAKE.wait(state).unwrap_or_else(PoisonError::into_inner);
            // A short callback may already have returned. No newer one can
            // reach its deadline during the next interval.
            if state.is_none() {
                drop(state);
                std::thread::sleep(LIMIT);
                state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
            }
            continue;
        };
        if let Some(left) = LIMIT.checked_sub(start.elapsed()) {
            state = WAKE
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        }
        reported = Some(start);
        drop(state);
        let syscall =
            std::fs::read_to_string(format!("/proc/self/task/{}/syscall", std::process::id()))
                .ok()
                .and_then(|line| line.split_whitespace().next().map(str::to_owned))
                .unwrap_or_default();
        if *STATE.lock().unwrap_or_else(PoisonError::into_inner) != Some((operation, start)) {
            state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        let message = format!(
            "PRIORITY=4\nSYSLOG_IDENTIFIER=enzimos-shell\nMESSAGE=UI handler {operation} elapsed {} ms (sampled syscall {syscall})\n",
            start.elapsed().as_millis()
        );
        if let Ok(socket) = std::os::unix::net::UnixDatagram::unbound() {
            let _ = socket.set_nonblocking(true);
            let _ = socket.send_to(message.as_bytes(), "/run/systemd/journal/socket");
        }
        state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    }
}
