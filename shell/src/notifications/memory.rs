//! Group recent, account-scoped memory losses. A cached cgroup is a display
//! hint only. Reopening always uses a reviewed launcher, never a process command.
use crate::{
    desktop_session::{Mode, mode, remote},
    search::{AppTarget, Target, catalogue},
    system_settings::enzimos::Backend,
    window_feed,
};
use iced::futures::SinkExt;
use rustix::fs::inotify;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::unix::AsyncFd;

const MINUTE: u64 = 60_000_000;
const MANAGER: &str = "dev.enzim.TaskManager";

#[derive(Clone, Debug)]
pub struct Notice {
    pub summary: String,
    pub body: String,
    pub icon: Option<PathBuf>,
    pub reopen: Option<AppTarget>,
    pub quiet: bool,
}

#[derive(Default)]
struct Losses {
    apps: BTreeMap<String, (Option<PathBuf>, Option<AppTarget>)>,
    stopped: bool,
    refused: bool,
}

fn entry(id: &str) -> Option<crate::search::Item> {
    if id.is_empty()
        || id.len() > 200
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return None;
    }
    catalogue::read_dock_entry(&catalogue::installed_entry(id)?)
}

pub(super) fn manager() -> AppTarget {
    match entry(MANAGER).and_then(|item| item.target) {
        Some(Target::App(target)) => target,
        _ => AppTarget::Prepared("enzim-task-manager".into()),
    }
}

fn app_ids(group: &str) -> Vec<String> {
    let cgroup = format!("0::{group}");
    if let Some((_, id)) = window_feed::unit_of(&cgroup) {
        vec![id]
    } else {
        window_feed::launched_app_ids(&cgroup)
    }
}

fn service(group: &str) -> Option<&str> {
    group
        .rsplit('/')
        .filter_map(|unit| unit.strip_suffix(".service"))
        .find(|name| !name.starts_with("user@") && !name.is_empty())
}

impl Losses {
    fn add(&mut self, event: &Value, cached: Option<&String>) {
        match event["kind"].as_str() {
            Some("refused") => {
                self.refused = true;
                return;
            }
            Some("stopped") => {
                self.stopped = true;
                return;
            }
            Some("closed") => {}
            _ => return,
        }
        let name = event["name"].as_str().unwrap_or_default();
        let group = event["group"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "/")
            .or_else(|| cached.map(String::as_str))
            .unwrap_or_default();
        if group.contains("/enzimos-ai.slice/")
            || name.starts_with("enzimos-ai-")
            || name.starts_with("enzimos-inferen")
        {
            self.stopped = true;
            return;
        }
        let mut ids = app_ids(group);
        if ids.is_empty() {
            // A short-lived app can exit before the wakeup arrives.
            let desktop = match name {
                "enzim-mail" => Some("dev.enzim.Mail"),
                "enzim-calendar" => Some("dev.enzim.Calendar"),
                "enzim-messages" => Some("dev.enzim.Messages"),
                "enzim-music" => Some("dev.enzim.Music"),
                "enzim-photos" => Some("dev.enzim.Photos"),
                "enzim-reader" => Some("dev.enzim.Reader"),
                "enzim-remote" => Some("dev.enzim.Remote"),
                "enzim-store" => Some("dev.enzim.Store"),
                "enzim-video" => Some("dev.enzim.Video"),
                "task-manager-ap" => Some(MANAGER),
                "terminal-emulat" => Some("dev.enzim.Terminal"),
                _ => crate::catalog::desktop_id(name),
            };
            if let Some(id) = desktop {
                ids.push(id.into());
            }
            if let Some(unit) = service(group) {
                ids.push(unit.into());
            }
            ids.push(name.to_owned());
        }
        if let Some(item) = ids.iter().find_map(|id| entry(id)) {
            let reopen = match item.target {
                Some(Target::App(target)) => Some(target),
                _ => None,
            };
            let icon = item
                .image
                .or_else(|| crate::icon_theme::lookup(item.theme_icon.as_deref()?, 48));
            self.apps.insert(item.title, (icon, reopen));
        } else {
            let label = service(group)
                .map(|name| {
                    crate::tr!("shell-memory-background-service", "name" => name.replace('-', " "))
                })
                .or_else(|| {
                    ids.first()
                        .filter(|id| !id.is_empty())
                        .map(|id| id.rsplit('.').next().unwrap_or(id).to_owned())
                })
                .unwrap_or_else(|| crate::i18n::tr("shell-memory-background-process").to_owned());
            self.apps
                .insert(catalogue::display_text(&label, 80), (None, None));
        }
    }

    fn notice(&self, quiet: bool) -> Option<Notice> {
        let count = self.apps.len();
        let (summary, body) = if count > 0 {
            let mut names = self
                .apps
                .keys()
                .take(3)
                .map(|name| catalogue::display_text(name, 42))
                .collect::<Vec<_>>()
                .join(", ");
            if count > 3 {
                names = crate::tr!("shell-memory-names-and-more", "names" => names, "count" => count - 3);
            }
            let title = if count == 1 {
                crate::tr!("shell-memory-app-closed", "app" => names.clone())
            } else {
                crate::i18n::tr("shell-memory-apps-closed").to_owned()
            };
            let mut body = if count > 1 {
                format!("{names}. ")
            } else {
                String::new()
            };
            body.push_str(crate::i18n::tr(if self.stopped {
                "shell-memory-ai-also-stopped"
            } else if self.refused {
                "shell-memory-ai-could-not-start"
            } else {
                "shell-memory-free-before-reopening"
            }));
            (title, body)
        } else if self.stopped {
            (
                crate::i18n::tr("shell-memory-ai-stopped-title").to_owned(),
                crate::i18n::tr("shell-memory-close-unused-apps").to_owned(),
            )
        } else if self.refused {
            (
                crate::i18n::tr("shell-memory-ai-refused-title").to_owned(),
                crate::i18n::tr("shell-memory-close-unused-apps").to_owned(),
            )
        } else {
            return None;
        };
        let (icon, reopen) = if count == 1 {
            self.apps.values().next()?.clone()
        } else {
            (None, None)
        };
        Some(Notice {
            summary,
            body,
            icon,
            reopen,
            quiet,
        })
    }
}

// Capture unit membership once per burst while a signalled app may still
// be exiting. Discard the hints after the burst so recycled PIDs cannot inherit them.
fn inventory() -> BTreeMap<u32, String> {
    let uid = rustix::process::getuid().as_raw();
    let mut groups = BTreeMap::new();
    let base = format!("/user.slice/user-{uid}.slice/user@{uid}.service");
    for slice in [
        "app.slice",
        "background.slice",
        "session.slice",
        "enzimos.slice/enzimos-ai.slice",
    ] {
        let dir = format!("/sys/fs/cgroup{base}/{slice}");
        let Ok(units) = fs::read_dir(dir) else {
            continue;
        };
        for unit in units.flatten().take(256) {
            let Some(name) = unit.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !name.ends_with(".scope") && !name.ends_with(".service") {
                continue;
            }
            if let Ok(pids) = fs::read_to_string(unit.path().join("cgroup.procs")) {
                for pid in pids.lines().take(512).filter_map(|s| s.parse().ok()) {
                    groups.insert(pid, format!("{base}/{slice}/{name}"));
                    if groups.len() >= 4096 {
                        return groups;
                    }
                }
            }
        }
    }
    groups
}

#[allow(
    unsafe_code,
    reason = "Register the owned inotify descriptor with Tokio"
)]
fn watch(dir: &Path, flags: inotify::WatchFlags) -> io::Result<AsyncFd<OwnedFd>> {
    let fd = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)?;
    inotify::add_watch(&fd, dir, flags)?;
    // SAFETY: AsyncFd owns the descriptor until deregistration and its number stays fixed.
    unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }
        .map_err(Into::into)
}

// A service restart replaces the runtime directory. Watch its parent only
// while it is missing, installing the parent watch before checking again.
async fn listen(dir: &Path) -> io::Result<AsyncFd<OwnedFd>> {
    use inotify::WatchFlags as Flags;
    let events = Flags::CLOSE_WRITE | Flags::DELETE_SELF;
    match watch(dir, events) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = watch(dir.parent().ok_or(error)?, Flags::CREATE | Flags::MOVED_TO)?;
            loop {
                match watch(dir, events) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => wake(&parent).await?,
                    result => return result,
                }
            }
        }
        result => result,
    }
}

async fn wake(fd: &AsyncFd<OwnedFd>) -> io::Result<()> {
    loop {
        let mut ready = fd.readable().await?;
        if let Ok(result) = ready.try_io(|inner| {
            rustix::io::read(inner.get_ref(), &mut [0u8; 4096][..]).map_err(io::Error::from)
        }) {
            return result.map(|_| ());
        }
    }
}

fn now() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

#[derive(Default)]
struct Batch {
    since: u64,
    seen: BTreeSet<(u64, Option<u32>)>,
    pending: bool,
    started: u64,
    losses: Losses,
}

impl Batch {
    fn accept(&mut self, rows: &[Value], groups: &BTreeMap<u32, String>) -> Option<Notice> {
        self.pending = false;
        let mut changed = false;
        // A later loss may arrive before an earlier SIGTERM has taken effect.
        // Keep individual receipts for the backend's two-minute lookback.
        let cutoff = now().saturating_sub(2 * MINUTE);
        self.seen.retain(|(time, _)| *time >= cutoff);
        let mut quiet = true;
        for row in rows {
            let Some(time) = row["time"].as_u64().filter(|time| *time > self.since) else {
                continue;
            };
            let pid = row["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
            if self.seen.contains(&(time, pid)) {
                continue;
            }
            if let Some(pid) = pid
                && fs::metadata(format!("/proc/{pid}")).is_ok()
            {
                self.pending = true;
                continue;
            }
            self.seen.insert((time, pid));
            changed = true;
            if self.started == 0 || time.saturating_sub(self.started) >= 2 * MINUTE {
                self.started = time;
                self.losses = Losses::default();
                quiet = false;
            }
            self.losses.add(row, pid.and_then(|pid| groups.get(&pid)));
        }
        if !changed {
            return None;
        }
        self.losses.notice(quiet)
    }
}

pub fn changes() -> impl iced::futures::Stream<Item = Notice> {
    iced::stream::channel(1, async |mut output| {
        if mode() != Mode::Installed || remote() {
            return;
        }
        let mut batch = Batch {
            since: now(),
            ..Batch::default()
        };
        let dir = Path::new("/run/enzimos-memory-events");
        let Ok(mut fd) = listen(dir).await else {
            return;
        };
        while wake(&fd).await.is_ok() {
            // Rearm before querying so a second burst stays queued.
            let Ok(next) = listen(dir).await else {
                return;
            };
            fd = next;
            let mut groups = tokio::task::spawn_blocking(inventory)
                .await
                .unwrap_or_default();
            // The journal entry may precede process exit. Retry only during
            // this burst, including transient backend activation failures.
            for delay in [300, 900, 1800] {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let Some(backend) = Backend::connect().await else {
                    continue;
                };
                let Ok(result) = backend.query("memory-events").await else {
                    continue;
                };
                let Ok((state, hints, notice)) = tokio::task::spawn_blocking(move || {
                    let rows = result["events"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    let notice = batch.accept(rows, &groups);
                    (batch, groups, notice)
                })
                .await
                else {
                    return;
                };
                batch = state;
                groups = hints;
                if let Some(notice) = notice
                    && output.send(notice).await.is_err()
                {
                    return;
                }
                if !batch.pending {
                    break;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wake_only_after_a_write_closes() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let fd = listen(dir.path()).await.unwrap();
                let file = fs::File::create(dir.path().join("changed")).unwrap();
                assert!(
                    tokio::time::timeout(Duration::from_millis(25), wake(&fd))
                        .await
                        .is_err()
                );
                drop(file);
                tokio::time::timeout(Duration::from_secs(2), wake(&fd))
                    .await
                    .unwrap()
                    .unwrap();
                assert!(
                    tokio::time::timeout(Duration::from_millis(25), wake(&fd))
                        .await
                        .is_err()
                );
            });
    }

    #[test]
    fn reattach_after_the_runtime_directory_is_replaced() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let parent = tempfile::tempdir().unwrap();
                let dir = parent.path().join("events");
                fs::create_dir(&dir).unwrap();
                let fd = listen(&dir).await.unwrap();
                fs::remove_dir(&dir).unwrap();
                let limit = Duration::from_secs(2);
                tokio::time::timeout(limit, wake(&fd))
                    .await
                    .unwrap()
                    .unwrap();
                let (fd, ()) = tokio::join!(tokio::time::timeout(limit, listen(&dir)), async {
                    tokio::task::yield_now().await;
                    fs::create_dir(&dir).unwrap();
                });
                fs::write(dir.join("changed"), []).unwrap();
                tokio::time::timeout(limit, wake(&fd.unwrap().unwrap()))
                    .await
                    .unwrap()
                    .unwrap();
            });
    }

    #[test]
    fn an_earlier_loss_can_finish_after_a_later_one() {
        let mut batch = Batch::default();
        let groups = BTreeMap::new();
        let time = now();
        let later = json!({"kind":"refused","time":time});
        let earlier = json!({"kind":"stopped","time":time-1});
        assert!(
            !batch
                .accept(std::slice::from_ref(&later), &groups)
                .unwrap()
                .quiet
        );
        let rows = [earlier, later];
        assert!(batch.accept(&rows, &groups).unwrap().quiet);
        assert!(batch.accept(&rows, &groups).is_none());
    }
}
