//! Local Snapper history and reviewed OS backup/restore jobs.
//! Missing backend queries or fields remain unavailable rather than becoming empty results.

use enzimos_shell::i18n::tr;
mod retention;
pub use retention::{BackupPreset, BackupRetention, Cleanup, CleanupState};

use super::{SystemSettings, demo, enzimos};
use serde_json::{Value, json};
use std::time::Duration;

/// One local Snapper snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub number: u64,
    pub date: String,
    pub kind: SnapshotKind,
    pub description: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotKind {
    Automatic,
    Before,
    After,
    Manual,
}

/// Where a recovery point is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Local,
    Remote,
    Both,
}

/// One recovery point in the encrypted repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    /// restic's full snapshot ID: 64 lowercase hex digits.
    pub id: String,
    pub time: String,
    pub place: Place,
    pub complete: bool,
    pub size: Option<u64>,
}

/// How the last backup ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastBackup {
    pub time: String,
    pub state: String,
    pub point: Option<String>,
}

/// How many home snapshots of each kind future cleanup keeps (schema 30).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    pub hourly: u32,
    pub daily: u32,
    pub weekly: u32,
    pub monthly: u32,
    pub yearly: u32,
    pub manual: u32,
}
impl Retention {
    pub const MAX: u32 = 1000;
    pub fn from_json(value: &Value) -> Option<Self> {
        let count = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        };
        Some(Self {
            hourly: count("hourly")?,
            daily: count("daily")?,
            weekly: count("weekly")?,
            monthly: count("monthly")?,
            yearly: count("yearly")?,
            manual: count("manual")?,
        })
    }
    /// The backend's bounds: each count at most 1000, at least one snapshot
    /// taken by hand, and 1–1000 timeline snapshots in all.
    pub fn valid(self) -> bool {
        let timeline: u64 = [
            self.hourly,
            self.daily,
            self.weekly,
            self.monthly,
            self.yearly,
        ]
        .iter()
        .map(|n| u64::from(*n))
        .sum();
        [
            self.hourly,
            self.daily,
            self.weekly,
            self.monthly,
            self.yearly,
            self.manual,
        ]
        .iter()
        .all(|n| *n <= Self::MAX)
            && self.manual >= 1
            && (1..=u64::from(Self::MAX)).contains(&timeline)
    }
    fn to_json(self) -> Value {
        json!({"hourly": self.hourly, "daily": self.daily, "weekly": self.weekly, "monthly": self.monthly, "yearly": self.yearly, "manual": self.manual})
    }
}

/// Where one restored item goes, as names to show and a path to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    /// The new item's name.
    pub name: String,
    /// The folder the backup has it in, below the home folder; empty for the
    /// home folder itself.
    pub original: String,
    /// It goes to the home folder because the original folder is gone.
    pub moved: bool,
    /// The folder that has it now.
    pub folder: std::path::PathBuf,
}
impl Restored {
    fn from_json(home: &std::path::Path, value: &Value) -> Option<Self> {
        use std::os::unix::ffi::OsStringExt;
        let field = |key: &str| value.get(key).and_then(Value::as_str).and_then(decoded);
        let name = field("name").filter(|name| !name.is_empty())?;
        let (original, folder) = (field("original")?, field("folder")?);
        let place = std::path::PathBuf::from(std::ffi::OsString::from_vec(folder.clone()));
        if place
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return None;
        }
        Some(Self {
            name: String::from_utf8_lossy(&name).into_owned(),
            moved: original != folder,
            original: String::from_utf8_lossy(&original).into_owned(),
            folder: home.join(place),
        })
    }
}

/// A restore the backend planned: what to show before an administrator
/// approves it.
#[derive(Clone, Debug)]
pub struct RestorePlan {
    pub place: Restored,
    /// Unknown for a folder until the restore has listed it.
    pub bytes: Option<u64>,
    planned: Option<enzimos::Planned>,
}

impl RestorePlan {
    pub(super) fn reviewed(
        home: &std::path::Path,
        review: &Value,
        planned: Option<enzimos::Planned>,
    ) -> Option<Self> {
        Some(Self {
            place: Restored::from_json(home, review)?,
            bytes: review["bytes"].as_u64(),
            planned,
        })
    }
}

/// How far a running restore is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestoreProgress {
    pub bytes: u64,
    pub total: u64,
}

const LISTED: usize = 100;

pub fn full_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.chars().take(200).collect())
}

fn snapshot_rows(value: Option<&Value>) -> Vec<Snapshot> {
    let Some(rows) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut rows: Vec<Snapshot> = rows
        .iter()
        .filter_map(|row| {
            let number = row.get("number")?.as_u64().filter(|n| *n > 0)?;
            let kind = match row.get("kind").and_then(Value::as_str) {
                Some("pre") => SnapshotKind::Before,
                Some("post") => SnapshotKind::After,
                Some("single")
                    if row.get("cleanup").and_then(Value::as_str) == Some("timeline") =>
                {
                    SnapshotKind::Automatic
                }
                Some("single")
                    if row
                        .get("description")
                        .and_then(Value::as_str)
                        .is_some_and(|d| d.starts_with("enzimOS required update fallback")) =>
                {
                    SnapshotKind::Before
                }
                Some("single") => SnapshotKind::Manual,
                Some("timeline") => SnapshotKind::Automatic,
                _ => return None,
            };
            Some(Snapshot {
                number,
                date: row.get("date").and_then(text)?,
                kind,
                description: row.get("description").and_then(text).unwrap_or_default(),
            })
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.number));
    rows.truncate(LISTED);
    rows
}

/// The `snapshots` query: newest first, (system, home).
pub fn snapshots(value: &Value) -> (Vec<Snapshot>, Vec<Snapshot>) {
    (
        snapshot_rows(value.get("root")),
        snapshot_rows(value.get("home")),
    )
}

/// The `backup-points` query: newest first; rows without a full ID are dropped.
pub fn points(value: &Value) -> Vec<Point> {
    let Some(rows) = value.as_array() else {
        return Vec::new();
    };
    let mut points: Vec<Point> = rows
        .iter()
        .filter_map(|row| {
            let id = row.get("id")?.as_str().filter(|id| full_id(id))?.to_owned();
            let place = match row.get("where").and_then(Value::as_str) {
                Some("remote") => Place::Remote,
                Some("both") => Place::Both,
                _ => Place::Local,
            };
            Some(Point {
                id,
                time: row.get("time").and_then(text)?,
                place,
                complete: row
                    .get("complete")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                size: row.get("size_bytes").and_then(Value::as_u64),
            })
        })
        .collect();
    points.sort_by(|a, b| b.time.cmp(&a.time));
    points.truncate(LISTED);
    points
}

pub fn last_backup(backups: &Value) -> Option<LastBackup> {
    let last = backups.get("last_backup")?;
    Some(LastBackup {
        time: last.get("time").and_then(text)?,
        state: last.get("state").and_then(text).unwrap_or_default(),
        point: last
            .get("point")
            .and_then(Value::as_str)
            .filter(|id| full_id(id))
            .map(str::to_owned),
    })
}

/// A path typed relative to the home folder, as the backend's selective
/// restore names it (`/backup-source/home/<user>/…`), or why it cannot be.
pub fn source_path(home: &std::path::Path, typed: &str) -> Result<String, &'static str> {
    let user = home
        .strip_prefix("/home")
        .ok()
        .and_then(|rest| rest.to_str())
        .filter(|user| !user.is_empty() && !user.contains('/'))
        .filter(|user| {
            user.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        })
        .ok_or_else(|| tr("shell-restoring-works-for-accounts-whose-home-folder-is-in-home"))?;
    let typed = typed.trim().trim_start_matches("~/").trim_matches('/');
    if typed.is_empty() {
        return Err(tr(
            "shell-type-the-file-or-folder-s-place-in-your-home-folder-like-documents-report-od",
        ));
    }
    if typed.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(tr(
            "shell-use-a-plain-path-inside-your-home-folder-without-or",
        ));
    }
    let path = format!("/backup-source/home/{user}/{}", encoded(typed));
    if path.len() > 4096 {
        return Err(tr("shell-this-path-is-too-long"));
    }
    Ok(path)
}

/// `%` and control characters as `%XX`, like the backend writes paths.
fn encoded(text: &str) -> String {
    use std::fmt::Write;
    let mut path = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '%' || c.is_control() {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(path, "%{byte:02X}");
            }
        } else {
            path.push(c);
        }
    }
    path
}

/// The bytes of a path the backend wrote with `%XX`.
fn decoded(text: &str) -> Option<Vec<u8>> {
    let mut parts = text.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        let code = part
            .get(..2)
            .filter(|code| code.bytes().all(|b| b.is_ascii_hexdigit()))?;
        bytes.push(u8::from_str_radix(code, 16).ok()?);
        bytes.extend_from_slice(&part.as_bytes()[2..]);
    }
    Some(bytes)
}

/// A fresh identifier for one restore.
pub fn restore_id() -> String {
    format!(
        "settings-{}",
        enzimos::request_id().chars().take(20).collect::<String>()
    )
}

const STEP: Duration = Duration::from_secs(600);

impl SystemSettings {
    /// Plans restoring one file or folder: the backend says where it goes and
    /// under which name, before anything is asked.
    pub async fn plan_restore(
        &self,
        point: &str,
        path: &str,
        id: &str,
    ) -> Result<RestorePlan, String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if !full_id(point) {
            return Err(tr("shell-that-recovery-point-is-not-known").into());
        }
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or_else(|| tr("shell-your-home-folder-is-not-known"))?;
        let source = source_path(&home, path).map_err(String::from)?;
        if self.demo {
            tokio::time::sleep(Duration::from_millis(600)).await;
            return demo::restore_plan(&home, &source)
                .ok_or_else(|| enzimos::Refusal::Code("restore-not-in-backup".into()).message());
        }
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        let planned = backend
            .plan(
                29,
                "own-file-restore",
                Some(json!({"id": id, "snapshot": point, "path": source})),
            )
            .await
            .map_err(|refusal| refusal.message())?;
        RestorePlan::reviewed(&home, &planned.reply["review"], Some(planned.clone()))
            .ok_or_else(|| enzimos::Refusal::Invalid.message())
    }
    /// Runs a reviewed restore after one administrator approval.
    pub async fn finish_restore(
        &self,
        plan: RestorePlan,
        mut progress: impl FnMut(RestoreProgress),
    ) -> Result<Restored, String> {
        let Some(planned) = plan.planned else {
            return demo::restore(plan, progress).await;
        };
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        // The backend gives up on a drive or share that stops answering.
        let patience = Duration::from_secs(7 * 24 * 3600);
        let result = backend
            .finish_observed(
                &planned,
                patience,
                |_| {},
                |state| {
                    let count = |key: &str| state["live"][key].as_u64();
                    if let (Some(bytes), Some(total)) = (count("bytes"), count("total_bytes")) {
                        progress(RestoreProgress { bytes, total });
                    }
                },
            )
            .await;
        match result {
            Ok(result) => match result["code"].as_str() {
                Some(code) => Err(enzimos::Refusal::Code(code.into()).message()),
                None => Restored::from_json(&home, &result)
                    .ok_or_else(|| enzimos::Refusal::Invalid.message()),
            },
            Err(refusal) if refusal.is_uncertain() => Err(tr(
                "shell-the-restore-may-or-may-not-have-finished-nothing-more-was-done-check-your-ho",
            )
            .into()),
            Err(refusal) => Err(refusal.message()),
        }
    }
    /// Stops a running restore; `finish_restore` then returns.
    pub async fn stop_restore(&self, plan: RestorePlan) {
        match plan.planned {
            None => demo::stop_restore(),
            Some(planned) => {
                if let Some(backend) = self.enzimos().await {
                    let _ = backend.stop(&planned).await;
                }
            }
        }
    }
    /// Takes a snapshot of the home folder now; returns its number.
    pub async fn snapshot_home(&self) -> Result<u64, String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if self.demo {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            return Ok(141);
        }
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        backend.snapshot_home().await.map_err(|refusal| {
            if refusal.is_uncertain() {
                tr("shell-the-snapshot-may-or-may-not-have-been-taken-check-the-list-before-taking-ano").into()
            } else {
                refusal.message()
            }
        })
    }
    /// Sets how many home snapshots future cleanup keeps (schema 30). The
    /// snapshots there are now are not removed by this.
    pub async fn set_home_retention(&self, retention: Retention) -> Result<(), String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if !retention.valid() {
            return Err(tr(
                "shell-keep-at-least-one-snapshot-taken-by-hand-and-between-1-and-1000-timed-ones",
            )
            .into());
        }
        if self.demo {
            tokio::time::sleep(Duration::from_millis(800)).await;
            demo::set_retention(retention);
            return Ok(());
        }
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        backend
            .run(30, "home-retention-set", Some(retention.to_json()), STEP)
            .await
            .map(drop)
            .map_err(|refusal| refusal.message())
    }
    pub async fn set_backup_retention(&self, policy: BackupRetention) -> Result<(), String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if !policy.valid() {
            return Err(
                tr("shell-keep-1-1000-newest-backups-and-0-1000-in-each-calendar-tier").into(),
            );
        }
        if self.demo {
            tokio::time::sleep(Duration::from_millis(800)).await;
            demo::set_backup_retention(policy);
            return Ok(());
        }
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        backend
            .run(31, "backup-retention-set", Some(policy.selection()), STEP)
            .await
            .map(drop)
            .map_err(|refusal| refusal.message())
    }
    /// Copies a recovery point to the network share (`to_share`), or brings
    /// one kept only there back to this computer's repository.
    pub async fn move_point(&self, point: &str, to_share: bool) -> Result<(), String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if !full_id(point) {
            return Err(tr("shell-that-recovery-point-is-not-known").into());
        }
        if self.demo {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            demo::move_point(point, to_share);
            return Ok(());
        }
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        let hours = Duration::from_secs(3 * 3600);
        let result = if to_share {
            backend
                .run(
                    22,
                    "remote-replicate",
                    Some(json!({"snapshot": point})),
                    hours,
                )
                .await
        } else {
            backend
                .run(
                    23,
                    "remote-retrieve",
                    Some(json!({"id": restore_id(), "snapshot": point})),
                    hours,
                )
                .await
        };
        result.map(drop).map_err(|refusal| refusal.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_name_can_be_asked_for_and_shown() {
        let home = std::path::Path::new("/home/anna");
        assert_eq!(
            source_path(home, "~/Képek/100% é.jpg").unwrap(),
            "/backup-source/home/anna/Képek/100%25 é.jpg"
        );
        assert!(source_path(home, "Documents/../../b").is_err());
        let place = Restored::from_json(
            home,
            &json!({"name": "a%25%FF", "original": "Old", "folder": ""}),
        )
        .unwrap();
        assert_eq!(
            (place.name.as_str(), place.moved, place.folder.as_path()),
            ("a%\u{fffd}", true, home)
        );
    }
    #[test]
    fn restore_ids_are_safe_backend_ids() {
        let id = restore_id();
        assert!(id.len() <= 81 && id.starts_with("settings-"));
        assert!(
            id.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        );
        assert_ne!(id, restore_id());
    }
}
