//! Group recent, account-scoped memory losses. A cached cgroup is a display
//! hint only. Reopening always uses a reviewed launcher, never a process command.
use crate::{
    desktop_session::{Mode, mode, remote},
    search::{AppTarget, Target, catalogue},
    system_settings::enzimos::Backend,
    window_feed,
};
use iced::futures::SinkExt;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::PathBuf, time::Duration};

const MINUTE: u64 = 60_000_000;
const MANAGER: &str = "io.github.enzui.TaskManager";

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
        _ => AppTarget::Prepared("task-manager-app".into()),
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
            // A short-lived app can exit between two inventory samples.
            let desktop = match name {
                "mail-app" => Some("io.github.enzui.Mail"),
                "calendar-app" => Some("io.github.enzui.Calendar"),
                "enz-messages" => Some("io.enz.Messages"),
                "music-app" => Some("io.github.enzui.Music"),
                "enz-photos" => Some("org.enzimos.Photos"),
                "reader-app" => Some("io.github.enzui.Reader"),
                "remote-app" => Some("io.github.enzui.Remote"),
                "store-app" => Some("io.github.enzui.Store"),
                "video-app" => Some("io.github.enzui.Video"),
                "task-manager-ap" => Some(MANAGER),
                "terminal-emulat" => Some("io.github.enzui.Terminal"),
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

// Read only unit membership, never command lines or environments. Keep one
// previous inventory because earlyoom logs the PID, not the unit it belonged to.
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

/// Total memory stall time, or `None` where pressure information is unavailable.
fn pressure() -> Option<u64> {
    fs::read_to_string("/proc/pressure/memory")
        .ok()?
        .lines()
        .find(|line| line.starts_with("some "))?
        .rsplit_once("total=")?
        .1
        .trim()
        .parse()
        .ok()
}

fn now() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

#[derive(Default)]
struct Batch {
    seen: u64,
    started: u64,
    losses: Losses,
}

impl Batch {
    fn accept(&mut self, rows: &[Value], groups: &BTreeMap<u32, String>) -> Option<Notice> {
        let mut next = self.seen;
        let mut quiet = true;
        for row in rows {
            let Some(time) = row["time"].as_u64().filter(|time| *time > self.seen) else {
                continue;
            };
            let pid = row["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
            if let Some(pid) = pid
                && fs::metadata(format!("/proc/{pid}")).is_ok()
            {
                continue;
            }
            next = next.max(time);
            if self.started == 0 || time.saturating_sub(self.started) >= 2 * MINUTE {
                self.started = time;
                self.losses = Losses::default();
                quiet = false;
            }
            self.losses.add(row, pid.and_then(|pid| groups.get(&pid)));
        }
        if next == self.seen {
            return None;
        }
        self.seen = next;
        self.losses.notice(quiet)
    }
}

pub fn changes() -> impl iced::futures::Stream<Item = Notice> {
    iced::stream::channel(1, async |mut output| {
        if mode() != Mode::Installed || remote() {
            return;
        }
        let mut batch = Batch {
            seen: now(),
            ..Batch::default()
        };
        let mut groups = tokio::task::spawn_blocking(inventory)
            .await
            .unwrap_or_default();
        let mut stalls = pressure();
        let mut asked = std::time::Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            // Kills follow memory stalls. Without new stalls, ask the backend
            // only often enough to stay inside its two-minute event window.
            let current = pressure();
            if current == stalls && asked.elapsed() < Duration::from_secs(100) {
                groups = tokio::task::spawn_blocking(inventory)
                    .await
                    .unwrap_or_default();
                continue;
            }
            stalls = current;
            asked = std::time::Instant::now();
            let Some(backend) = Backend::connect().await else {
                continue;
            };
            let Ok(result) = backend.query("memory-events").await else {
                continue;
            };
            let Ok((state, current, notice)) = tokio::task::spawn_blocking(move || {
                let notice = result["events"]
                    .as_array()
                    .and_then(|rows| batch.accept(rows, &groups));
                (batch, inventory(), notice)
            })
            .await
            else {
                return;
            };
            batch = state;
            groups = current;
            if let Some(notice) = notice
                && output.send(notice).await.is_err()
            {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn memory_losses_group_scopes_and_distinguish_refusal_from_interruption() {
        let scope = "/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-org.example.Editor-1.scope";
        assert_eq!(app_ids(scope), ["org.example.Editor"]);
        let mut batch = Batch::default();
        let groups = BTreeMap::from([(u32::MAX, scope.to_owned())]);
        let rows = [
            json!({"time":1,"kind":"closed","pid":u32::MAX,"name":"helper"}),
            json!({"time":2,"kind":"closed","group":scope,"name":"editor"}),
            json!({"time":3,"kind":"stopped"}),
        ];
        let first = batch.accept(&rows, &groups).unwrap();
        assert!(!first.quiet && first.body.contains("AI work"));
        assert_eq!(batch.losses.apps.len(), 1);
        assert!(batch.accept(&rows, &groups).is_none());
        let again = batch
            .accept(
                &[json!({"time":4,"kind":"closed","group":"/background.slice/indexer.service"})],
                &groups,
            )
            .unwrap();
        assert!(again.quiet && again.body.contains("indexer") && again.reopen.is_none());
        let refused = batch
            .accept(&[json!({"time":3*MINUTE,"kind":"refused"})], &groups)
            .unwrap();
        assert!(!refused.quiet && refused.summary.contains("start"));
    }
}
