use enzui_shell::settings::Store;
use rustix::fs::inotify;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::time::{Duration, Instant};

pub(super) fn select<'a>(
    outputs: impl Iterator<Item = (usize, &'a str)>,
    preferred: Option<&str>,
) -> Option<usize> {
    outputs
        .filter(|(_, name)| !name.starts_with("ENZREMOTE-"))
        .min_by_key(|&(_, name)| {
            if preferred == Some(name) {
                0
            } else if ["eDP-", "LVDS-", "DSI-"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                1
            } else {
                2
            }
        })
        .map(|(index, _)| index)
}

const RETRY: Duration = Duration::from_secs(1);

pub(super) struct Preference {
    store: Store,
    name: Option<String>,
    watch: Option<OwnedFd>,
    retry: Instant,
}

impl Preference {
    pub(super) fn new(store: Store) -> Self {
        Self {
            watch: Self::watch(&store),
            name: store.primary_display(),
            retry: Instant::now() + RETRY,
            store,
        }
    }

    fn watch(store: &Store) -> Option<OwnedFd> {
        use inotify::{CreateFlags, WatchFlags};
        let watch = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).ok()?;
        inotify::add_watch(
            &watch,
            store.path().parent()?,
            WatchFlags::CLOSE_WRITE
                | WatchFlags::MOVED_TO
                | WatchFlags::MOVED_FROM
                | WatchFlags::DELETE
                | WatchFlags::DELETE_SELF
                | WatchFlags::MOVE_SELF,
        )
        .ok()?;
        Some(watch)
    }

    pub(super) fn current(&mut self) -> Option<&str> {
        if let Some(watch) = &self.watch {
            use inotify::ReadFlags;
            let filename = self.store.path().file_name().map(|name| name.as_bytes());
            let mut buffer = [MaybeUninit::uninit(); 4096];
            let mut reader = inotify::Reader::new(watch, &mut buffer);
            let mut refresh = false;
            let mut removed = false;
            while let Ok(event) = reader.next() {
                removed |= event
                    .events()
                    .intersects(ReadFlags::IGNORED | ReadFlags::MOVE_SELF);
                refresh |= event.events().contains(ReadFlags::QUEUE_OVERFLOW)
                    || event.file_name().is_some_and(|name| {
                        Some(name.to_bytes()) == filename || name.to_bytes() == b"appearance.json"
                    });
            }
            if removed {
                self.watch = None;
                self.retry = Instant::now() + RETRY;
            }
            if refresh || removed {
                self.name = self.store.primary_display();
            }
        } else if Instant::now() >= self.retry {
            self.watch = Self::watch(&self.store);
            self.name = self.store.primary_display();
            self.retry = Instant::now() + RETRY;
        }
        self.name.as_deref()
    }

    pub(super) fn wake(&self) -> Option<BorrowedFd<'_>> {
        self.watch.as_ref().map(AsFd::as_fd)
    }

    pub(super) fn timeout(&self) -> Option<Duration> {
        self.watch
            .is_none()
            .then(|| self.retry.saturating_duration_since(Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzui_shell::settings::Change;

    #[test]
    fn primary_display_falls_back_and_returns_after_hotplug() {
        let external = (0, "HDMI-A-1");
        let internal = (1, "eDP-1");
        let remote = (2, "ENZREMOTE-1");
        assert_eq!(
            select([external, remote, internal].into_iter(), None),
            Some(1)
        );
        assert_eq!(
            select([external, remote, internal].into_iter(), Some(external.1)),
            Some(0)
        );
        assert_eq!(
            select([remote, internal].into_iter(), Some(external.1)),
            Some(1)
        );
        assert_eq!(
            select([remote, external].into_iter(), Some(internal.1)),
            Some(0)
        );
        assert_eq!(
            select([remote, external, internal].into_iter(), Some(external.1)),
            Some(0)
        );
        assert_eq!(select([remote].into_iter(), None), None);
    }

    #[test]
    fn locker_observes_atomic_settings_replacement() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::at(root.path().join("settings.json")).unwrap();
        let mut preference = Preference::new(store.clone());
        assert!(preference.wake().is_some());
        assert_eq!(preference.current(), None);
        store
            .update(Change::PrimaryDisplay(Some("DP-2".into())))
            .unwrap();
        assert_eq!(preference.current(), Some("DP-2"));
        store.update(Change::PrimaryDisplay(None)).unwrap();
        assert_eq!(preference.current(), None);
    }
}
