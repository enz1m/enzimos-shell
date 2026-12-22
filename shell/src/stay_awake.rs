//! Caffeine-style session toggle that inhibits automatic screen blanking and
//! idle sleep while keeping lid close, manual sleep, and manual lock working.
//!
//! State persists across Shell restarts in `$XDG_RUNTIME_DIR` stamped with the
//! current kernel boot ID, so it resets to off on reboot.

use enzimos_shell::i18n::tr;
use iced::futures::{SinkExt, StreamExt};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use zbus::zvariant::OwnedFd;

const STATE_DIR: &str = "enzimos-shell";
const STATE_FILE: &str = "stay-awake";
const INHIBIT_WHAT: &str = "idle";
const INHIBIT_WHO: &str = "enzUI";
const INHIBIT_MODE: &str = "block";

/// Current kernel boot ID, or `None` when unreadable.
#[must_use]
pub fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Runtime state path for Stay awake, inside `$XDG_RUNTIME_DIR`.
#[must_use]
pub fn state_path() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(runtime).join(STATE_DIR).join(STATE_FILE))
}

/// Loads whether Stay awake is active for the current boot.
#[must_use]
pub fn load() -> bool {
    let Some(path) = state_path() else {
        return false;
    };
    load_for_boot(&path, boot_id().as_deref())
}

/// Persists Stay awake state for the current boot.
pub fn save(enabled: bool) -> Result<(), String> {
    let Some(path) = state_path() else {
        return Ok(());
    };
    save_for_boot(&path, enabled, boot_id().as_deref())
}

/// Loads Stay awake state from `path`, returning `true` only when the stored
/// boot ID matches `current_boot`. Stale files from an earlier boot are removed.
#[must_use]
pub fn load_for_boot(path: &Path, current_boot: Option<&str>) -> bool {
    let Some(current) = current_boot.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(saved) = std::fs::read_to_string(path) else {
        return false;
    };
    if saved.trim() == current {
        true
    } else {
        let _ = std::fs::remove_file(path);
        false
    }
}

/// Writes or removes the boot-stamped Stay awake marker at `path`.
pub fn save_for_boot(
    path: &Path,
    enabled: bool,
    current_boot: Option<&str>,
) -> Result<(), String> {
    if !enabled {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
    }
    let Some(current) = current_boot.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("kernel boot ID is unavailable".into());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("{current}\n")).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Acquires a logind `idle` block inhibitor on `connection`.
///
/// Blocking `idle` prevents automatic idle actions without blocking lid close,
/// manual `systemctl suspend`, or manual screen lock.
pub async fn acquire_inhibitor(connection: &zbus::Connection) -> Result<OwnedFd, String> {
    let manager = zbus::Proxy::new(
        connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    .map_err(|_| tr("shell-logind-is-not-available"))?;
    manager
        .call(
            "Inhibit",
            &(
                INHIBIT_WHAT,
                INHIBIT_WHO,
                tr("shell-stay-awake-inhibit-reason"),
                INHIBIT_MODE,
            ),
        )
        .await
        .map_err(|e| e.to_string())
}

/// Holds a logind idle block inhibitor while `enabled` is true; releases it
/// immediately when `enabled` becomes false.
pub fn subscription(enabled: bool) -> iced::Subscription<String> {
    if !enabled {
        return iced::Subscription::none();
    }
    iced::Subscription::run(inhibit_stream)
}

fn inhibit_stream() -> impl iced::futures::Stream<Item = String> {
    iced::stream::channel(1, async |mut output| {
        loop {
            match run_inhibit().await {
                Ok(()) => tokio::time::sleep(Duration::from_millis(200)).await,
                Err(error) => {
                    if output.send(error).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    })
}

#[cfg(test)]
static TEST_SYSTEM_BUS: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

async fn system_bus() -> Result<zbus::Connection, String> {
    #[cfg(test)]
    {
        let address = TEST_SYSTEM_BUS.lock().unwrap().clone();
        if let Some(address) = address {
            return zbus::connection::Builder::address(address.as_str())
                .map_err(|e| e.to_string())?
                .build()
                .await
                .map_err(|e| e.to_string());
        }
    }
    zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus").into())
}

async fn run_inhibit() -> Result<(), String> {
    let connection = system_bus().await?;
    run_inhibit_on(&connection).await
}

async fn run_inhibit_on(connection: &zbus::Connection) -> Result<(), String> {
    let manager = zbus::Proxy::new(
        connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    .map_err(|_| tr("shell-logind-is-not-available"))?;
    let mut owners = manager
        .receive_owner_changed()
        .await
        .map_err(|_| tr("shell-logind-is-not-available"))?;
    let _lock = acquire_inhibitor(connection).await?;
    let _ = owners.next().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::fd::OwnedFd as StdOwnedFd,
        sync::{Arc, Mutex},
    };

    type InhibitCall = (String, String, String, String);

    #[derive(Clone, Default)]
    struct MockLogind {
        calls: Arc<Mutex<Vec<InhibitCall>>>,
        peers: Arc<Mutex<Vec<StdOwnedFd>>>,
    }

    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl MockLogind {
        fn inhibit(
            &self,
            what: &str,
            who: &str,
            why: &str,
            mode: &str,
        ) -> zbus::fdo::Result<OwnedFd> {
            self.calls
                .lock()
                .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?
                .push((
                    what.to_owned(),
                    who.to_owned(),
                    why.to_owned(),
                    mode.to_owned(),
                ));
            let (read_end, write_end) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
                .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
            self.peers
                .lock()
                .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?
                .push(read_end);
            Ok(OwnedFd::from(write_end))
        }
    }

    fn peer_closed(fd: &StdOwnedFd) -> bool {
        let mut fds = [rustix::event::PollFd::new(
            fd,
            rustix::event::PollFlags::IN | rustix::event::PollFlags::HUP,
        )];
        let timeout = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        rustix::event::poll(&mut fds, Some(&timeout)).unwrap() > 0
            && fds[0].revents().contains(rustix::event::PollFlags::HUP)
    }

    #[test]
    fn persists_across_shell_restart() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("enzimos-shell").join("stay-awake");
        assert!(!load_for_boot(&path, Some("boot-aaa")));

        save_for_boot(&path, true, Some("boot-aaa")).unwrap();
        assert!(load_for_boot(&path, Some("boot-aaa")));

        save_for_boot(&path, false, Some("boot-aaa")).unwrap();
        assert!(!load_for_boot(&path, Some("boot-aaa")));
        assert!(!path.exists());
    }

    #[test]
    fn resets_on_reboot() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("enzimos-shell").join("stay-awake");
        save_for_boot(&path, true, Some("boot-first")).unwrap();
        assert!(load_for_boot(&path, Some("boot-first")));

        // A new kernel boot ID resets Stay awake to off and cleans up the stale marker.
        assert!(!load_for_boot(&path, Some("boot-second")));
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn inhibitor_held_while_on_and_released_when_off() {
        let bus = crate::test_bus::Bus::start();
        let server = bus.client().await;
        let mock = MockLogind::default();
        server
            .object_server()
            .at("/org/freedesktop/login1", mock.clone())
            .await
            .unwrap();
        server.request_name("org.freedesktop.login1").await.unwrap();

        let client = bus.client().await;
        let held = acquire_inhibitor(&client).await.unwrap();

        {
            let calls = mock.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            let (what, who, _why, mode) = &calls[0];
            assert_eq!(what, "idle");
            assert_eq!(who, "enzUI");
            assert_eq!(mode, "block");
            // Does not block lid close or manual suspend.
            assert!(!what.split(':').any(|item| item == "handle-lid-switch"));
            assert!(!what.split(':').any(|item| item == "sleep"));
        }

        assert_eq!(mock.peers.lock().unwrap().len(), 1);
        assert!(
            !peer_closed(&mock.peers.lock().unwrap()[0]),
            "inhibitor fd must remain open while Stay awake is on"
        );

        drop(held);
        // A process another test is starting can hold a copy until it execs.
        tokio::time::timeout(Duration::from_secs(2), async {
            while !peer_closed(&mock.peers.lock().unwrap()[0]) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("inhibitor fd must close when Stay awake is turned off");
    }

    #[test]
    fn idle_inhibitor_does_not_block_logout_or_lid_close() {
        let uid = rustix::process::getuid().as_raw();
        let lock = crate::inhibitors::Inhibitor {
            who: INHIBIT_WHO.into(),
            why: tr("shell-stay-awake-inhibit-reason").into(),
            what: INHIBIT_WHAT.into(),
            mode: INHIBIT_MODE.into(),
            uid,
        };
        assert!(!lock.blocks_shutdown());
        assert!(crate::inhibitors::relevant(std::slice::from_ref(&lock), false).is_empty());
        assert!(crate::inhibitors::relevant(&[lock], true).is_empty());
        assert_eq!(
            crate::session_preferences::SessionPreferences::default().lid,
            crate::session_preferences::LidAction::LockSuspend
        );
    }

    #[derive(Clone, Default)]
    struct MockUPower {
        lid_closed: Arc<std::sync::atomic::AtomicBool>,
    }

    #[zbus::interface(name = "org.freedesktop.UPower")]
    impl MockUPower {
        #[zbus(property)]
        fn lid_is_closed(&self) -> bool {
            self.lid_closed.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    struct TestBusGuard;
    impl Drop for TestBusGuard {
        fn drop(&mut self) {
            *TEST_SYSTEM_BUS.lock().unwrap() = None;
        }
    }

    #[tokio::test]
    async fn production_subscription_handles_enable_owner_replacement_lid_policy_and_disable() {
        use iced::advanced::subscription::into_recipes;
        use iced_runtime::futures::subscription::Tracker;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let bus = crate::test_bus::Bus::start();
        *TEST_SYSTEM_BUS.lock().unwrap() = Some(bus.address.clone());
        let _guard = TestBusGuard;

        let server1 = bus.client().await;
        let mock1 = MockLogind::default();
        server1
            .object_server()
            .at("/org/freedesktop/login1", mock1.clone())
            .await
            .unwrap();
        server1.request_name("org.freedesktop.login1").await.unwrap();

        let mut tracker = Tracker::new();
        let (tx, _rx) = iced::futures::channel::mpsc::channel(4);

        // Enable through the production subscription(true).
        for fut in tracker.update(into_recipes(subscription(true)).into_iter(), tx.clone()) {
            tokio::spawn(fut);
        }

        tokio::time::timeout(Duration::from_secs(3), async {
            while mock1.calls.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(mock1.calls.lock().unwrap()[0].0, "idle");
        assert_eq!(mock1.calls.lock().unwrap()[0].3, "block");
        assert!(!peer_closed(&mock1.peers.lock().unwrap()[0]));

        // Owner replacement: drop owner 1 and claim org.freedesktop.login1 on owner 2.
        drop(server1);
        let server2 = bus.client().await;
        let mock2 = MockLogind::default();
        server2
            .object_server()
            .at("/org/freedesktop/login1", mock2.clone())
            .await
            .unwrap();
        server2.request_name("org.freedesktop.login1").await.unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while mock2.calls.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !peer_closed(&mock1.peers.lock().unwrap()[0]) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the first owner's inhibitor fd must close");
        assert!(!peer_closed(&mock2.peers.lock().unwrap()[0]));

        // Exercise real power_policy lid handling while Stay awake is active.
        let lid_client = bus.client().await;
        crate::power_policy::run_lid_on(
            &lid_client,
            crate::session_preferences::LidAction::LockSuspend,
            || async {},
        )
        .await
        .unwrap();
        assert!(
            mock2
                .calls
                .lock()
                .unwrap()
                .iter()
                .all(|(what, _, _, _)| what == "idle"),
            "LockSuspend must leave lid-close handling to logind while Stay awake is on"
        );

        let lid_closed = Arc::new(AtomicBool::new(false));
        let upower_conn = bus
            .serve(
                "org.freedesktop.UPower",
                "/org/freedesktop/UPower",
                MockUPower {
                    lid_closed: Arc::clone(&lid_closed),
                },
            )
            .await;
        let locks = Arc::new(AtomicUsize::new(0));
        let locks_for_lid = Arc::clone(&locks);
        let lid_task = tokio::spawn(async move {
            let _ = crate::power_policy::run_lid_on(
                &lid_client,
                crate::session_preferences::LidAction::Lock,
                move || {
                    let locks = Arc::clone(&locks_for_lid);
                    async move {
                        locks.fetch_add(1, Ordering::SeqCst);
                    }
                },
            )
            .await;
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while !mock2
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(what, _, _, _)| what == "handle-lid-switch")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        lid_closed.store(true, Ordering::SeqCst);
        let iface = upower_conn
            .object_server()
            .interface::<_, MockUPower>("/org/freedesktop/UPower")
            .await
            .unwrap();
        iface
            .get()
            .await
            .lid_is_closed_changed(iface.signal_emitter())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while locks.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        lid_task.abort();
        let _ = lid_task.await;
        assert!(!peer_closed(&mock2.peers.lock().unwrap()[0]));

        // Disable through the production subscription(false) on the same Tracker.
        for fut in tracker.update(into_recipes(subscription(false)).into_iter(), tx.clone()) {
            tokio::spawn(fut);
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while !peer_closed(&mock2.peers.lock().unwrap()[0]) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn control_tile_metadata_and_default_layout() {
        use crate::control_layout::Shape;
        let settings = crate::settings::Settings::default();
        let system = crate::system_controls::SystemSnapshot::default();
        assert!(settings.shows(crate::settings::QuickAction::StayAwake));
        assert!(!settings.shows(crate::settings::QuickAction::NightLight));
        assert!(system.available(crate::settings::QuickAction::StayAwake));

        let off = crate::control_tile::Info::read(
            crate::settings::QuickAction::StayAwake,
            &settings,
            &system,
            false,
            true,
            false,
        );
        assert_eq!(off.icon, "coffee");
        assert_eq!(off.title, "Stay awake");
        assert_eq!(off.detail, "Off");
        assert_eq!(off.detail_for(Shape::Pill), "Off");
        assert_eq!(off.detail_for(Shape::Wide), "Off");
        assert_eq!(off.toggle, Some(false));
        assert!(!off.active);
        assert_eq!(
            off.aria_label,
            Some("Stay awake: keep the screen on and prevent sleep")
        );

        let on = crate::control_tile::Info::read(
            crate::settings::QuickAction::StayAwake,
            &settings,
            &system,
            false,
            true,
            true,
        );
        assert_eq!(on.icon, "coffee");
        assert_eq!(on.title, "Stay awake");
        assert_eq!(on.detail, "On");
        assert_eq!(on.detail_for(Shape::Compact), "On");
        assert_eq!(on.detail_for(Shape::Pill), "On");
        assert_eq!(on.detail_for(Shape::Triple), "Screen stays on");
        assert_eq!(on.detail_for(Shape::Wide), "Screen stays on");
        assert_eq!(on.extra, "Screen stays on");
        assert_eq!(on.toggle, Some(true));
        assert!(on.active);
        assert_eq!(
            on.aria_label,
            Some("Stay awake: keep the screen on and prevent sleep")
        );
    }
}
