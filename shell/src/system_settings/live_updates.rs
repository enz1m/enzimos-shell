//! Live system updates: the managed enzimOS provider with dated restore points
//! (System1 `live-updates`) and the plain Pacman provider of other Arch systems.

use super::{SystemSettings, UpdateJobPhase, enzimos};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use serde_json::{Value, json};
use std::time::Duration;

/// Status the plain Pacman worker publishes for Settings.
pub const HOST_STATUS: &str = "/var/lib/enzimos-host-updates/status.json";
/// How far a managed update or its download is, for display only.
const PROGRESS: &str = "/run/enzimos-update-progress.json";
/// The fixed root-owned worker that marks a plain Pacman provider as installed.
pub const HOST_WORKER: &str = "/usr/lib/enzimos-host-updates/host-update";
/// Present wherever `dev.enzim.System1` can be started on demand.
const SYSTEM1_ACTIVATION: &str = "/usr/share/dbus-1/system-services/dev.enzim.System1.service";
const HOST_CHECK: &str = "enzimos-host-update-check.service";

const CHECK: u32 = 36;
const APPLY: u32 = 37;
const TRY: u32 = 38;
const KEEP: u32 = 39;
const CONFIRM: u32 = 40;
const REPAIR: u32 = 41;
const PRUNE: u32 = 42;
const ADOPT: u32 = 43;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Finished,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// enzimOS: Pacman on the running system with a restore point first.
    Managed,
    /// Another Arch-based system: the host's own full Pacman upgrade.
    Host,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    /// The version installed now, when the package is installed.
    pub installed: Option<String>,
}

/// Why the computer needs to restart or the session to sign out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    Kernel,
    Firmware,
    Startup,
    BootFiles,
    Desktop,
}

impl Reason {
    fn parse(value: &Value) -> Option<Self> {
        Some(match value.as_str()? {
            "kernel" => Self::Kernel,
            "firmware" => Self::Firmware,
            "startup" => Self::Startup,
            "boot-files" => Self::BootFiles,
            "desktop" => Self::Desktop,
            _ => return None,
        })
    }
    /// The reason in plain words.
    pub fn sentence(self) -> &'static str {
        tr(match self {
            Self::Kernel => "shell-live-reason-kernel",
            Self::Firmware => "shell-live-reason-firmware",
            Self::Startup => "shell-live-reason-startup",
            Self::BootFiles => "shell-live-reason-boot-files",
            Self::Desktop => "shell-live-reason-desktop",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activation {
    Restart(Vec<Reason>),
    /// When the update finished, so a later session needs no sign-out.
    SignOut(Option<i64>),
}

impl Activation {
    fn parse(value: &Value) -> Option<Self> {
        let reasons = |value: &Value| {
            let mut reasons: Vec<Reason> = value
                .as_array()
                .into_iter()
                .flatten()
                .take(8)
                .filter_map(Reason::parse)
                .collect();
            if let Some(one) = Reason::parse(&value["reason"]) {
                reasons.push(one);
            }
            reasons.sort_unstable();
            reasons.dedup();
            reasons
        };
        match value["action"].as_str()? {
            "restart" => {
                let mut list = reasons(&value["reasons"]);
                if list.is_empty() {
                    list = reasons(value);
                }
                if list.is_empty() {
                    list.push(Reason::BootFiles);
                }
                Some(Self::Restart(list))
            }
            "sign-out" => Some(Self::SignOut(value["applied_seconds"].as_i64())),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Review {
    NotChecked,
    UpToDate,
    Available {
        count: u64,
        removals: u64,
        /// Warnings for held packages in the update and removal lists.
        held: Vec<String>,
        download_bytes: Option<u64>,
        packages: Vec<Package>,
        removed: Vec<Package>,
        review_sha256: Option<String>,
        predicted: Option<Activation>,
    },
    /// Found on a metered connection and not downloaded yet.
    Metered {
        count: u64,
        download_bytes: Option<u64>,
    },
    /// A dependency needs a later fix; nothing can be installed yet.
    Postponed,
    InsufficientEfiSpace,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Downloading,
    Saving,
    Installing,
    Finishing,
}

impl Stage {
    fn parse(value: &Value) -> Option<Self> {
        Some(match value.as_str()? {
            "downloading" => Self::Downloading,
            "saving" => Self::Saving,
            "installing" => Self::Installing,
            "finishing" => Self::Finishing,
            _ => return None,
        })
    }
}

/// How far the running update or package download is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub stage: Option<Stage>,
    /// Share of the whole, in thousandths; never full before the end.
    pub permille: Option<u16>,
    /// Bytes while downloading and packages while installing: done and total.
    pub counted: Option<(u64, u64)>,
}

impl Progress {
    fn sample() -> Option<Value> {
        let file = std::fs::File::open(PROGRESS).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file()
            || meta.len() > 4096
            || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(10)
        {
            return None;
        }
        let value: Value = serde_json::from_reader(file).ok()?;
        let process = std::path::Path::new("/proc").join(value["pid"].as_u64()?.to_string());
        process.exists().then_some(value)
    }

    pub fn published(id: &str, check: bool) -> Option<Self> {
        let value = Self::sample()?;
        (value["id"] == id && value["kind"] == if check { "check" } else { "install" })
            .then(|| Self::parse(&value))
    }

    fn parse(value: &Value) -> Self {
        let total = value["total"].as_u64().filter(|total| *total > 0);
        Self {
            stage: Stage::parse(&value["stage"]),
            permille: value["permille"]
                .as_u64()
                .map(|permille| permille.min(999) as u16),
            counted: value["done"]
                .as_u64()
                .zip(total)
                .map(|(done, total)| (done.min(total), total)),
        }
    }

    /// The stage alone, from services that publish no progress.
    pub fn staged(stage: &Value) -> Option<Self> {
        Some(Self {
            stage: Some(Stage::parse(stage)?),
            permille: None,
            counted: None,
        })
    }

    pub fn text(progress: Option<&Self>) -> String {
        let counted = progress.and_then(|progress| progress.counted);
        match (progress.and_then(|progress| progress.stage), counted) {
            (Some(Stage::Downloading), Some((done, total))) => {
                let (done, total) = (
                    crate::disks::size_text(done),
                    crate::disks::size_text(total),
                );
                // One unit is enough when both share it.
                let done = match (
                    done.rsplit_once(char::is_whitespace),
                    total.rsplit_once(char::is_whitespace),
                ) {
                    (Some((number, unit)), Some((_, whole))) if unit == whole => number.to_owned(),
                    _ => done,
                };
                tr!("shell-live-stage-downloading-of", "done" => done, "total" => total)
            }
            (Some(Stage::Installing), Some((done, total))) => {
                tr!("shell-live-stage-installing-of", "done" => done, "total" => total)
            }
            (stage, _) => tr(match stage {
                Some(Stage::Downloading) => "shell-live-stage-downloading",
                Some(Stage::Saving) => "shell-live-stage-saving",
                Some(Stage::Installing) => "shell-live-stage-installing",
                Some(Stage::Finishing) => "shell-live-stage-finishing",
                None => "shell-starting",
            })
            .to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointState {
    Current,
    ReadyAfterRestart,
    Previous,
    DidntStart,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub id: String,
    /// UTC seconds; `None` when no trustworthy date was recorded.
    pub when: Option<i64>,
    pub state: PointState,
    pub changes: u64,
    pub kernel: Option<String>,
    pub kernel_changed: bool,
    /// Saved before an update that did not finish.
    pub interrupted: bool,
    /// Saved as the initial baseline when live updates were enabled.
    pub baseline: bool,
}

/// How the last supervised install ended, from the durable job record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    NothingToDo,
    Failed(String),
    Interrupted,
}

/// A finished transaction that still needs an administrator's repair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repair {
    /// Packages are installed; their startup files could not be published.
    BootFiles,
    /// A setup step failed after changing system files; the previous version is kept.
    HookChangedRoot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    pub id: String,
    pub source: String,
    pub awaiting_keep: bool,
}

/// Why this enzimOS system has not switched to live updates yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switching {
    /// Setup work is still running; the switch happens by itself.
    Waiting,
    /// Not enough free space for a restore point.
    Space,
    /// An earlier update did not finish; a restart may be needed.
    Unfinished,
    /// Another reason; the administrator can try again.
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeDamage {
    Desktop,
    Services,
    Both,
}

impl RuntimeDamage {
    pub fn detail(self) -> &'static str {
        tr(match self {
            Self::Desktop => "shell-runtime-desktop",
            Self::Services => "shell-runtime-services",
            Self::Both => "shell-runtime-both",
        })
    }

    fn parse(value: &Value) -> Option<Self> {
        let packages = value.as_array()?;
        match (
            packages
                .iter()
                .any(|name| name == "enzimos-desktop-runtime"),
            packages.iter().any(|name| name == "enzimos-native-runtime"),
        ) {
            (true, true) => Some(Self::Both),
            (true, false) => Some(Self::Desktop),
            (false, true) => Some(Self::Services),
            _ => None,
        }
    }
}

/// What a restart does after an update: `system_copy` when the update went into
/// a copy of the system, which lacks later apps.
pub fn restart_detail(system_copy: bool) -> &'static str {
    tr(if system_copy {
        "shell-live-restart-system-copy"
    } else {
        "shell-live-restart-detail"
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overview {
    pub damage: Option<RuntimeDamage>,
    pub incomplete: bool,
    /// The system files have not been checked since the last start or package change.
    pub unchecked: bool,
    pub recovery_required: bool,
    pub repair_pending: bool,
    pub runtime_action: Option<&'static str>,
    pub provider: Provider,
    /// The installed boot manager has slots and lacks EFI restore points.
    pub depthcharge: bool,
    /// This start of an updated system copy lacks changes made before it.
    pub changes_missing: bool,
    /// The folders with data among them.
    pub missing_folders: Vec<String>,
    /// Set while the system is still switching from the earlier updater.
    pub switching: Option<Switching>,
    pub review: Review,
    pub checked: Option<i64>,
    pub running: bool,
    /// Only `progress` is known: the service is being replaced.
    pub unread: bool,
    /// Also set, while nothing is installed, by a check that downloads packages.
    pub progress: Option<Progress>,
    /// Package writes stopped part way; the restore point is the safe default.
    pub interrupted: bool,
    pub repair: Option<Repair>,
    pub activation: Option<Activation>,
    /// The last install in this boot.
    pub last: Option<Outcome>,
    pub last_applied: Option<i64>,
    pub points: Vec<Point>,
    pub keep: u64,
    pub removable_points: u64,
    pub boot_free: Option<u64>,
    pub preview: bool,
    pub restored: Option<Restored>,
    /// The worker's latest job receipt, as the provider reported it.
    pub receipt: Value,
}

fn text(value: &Value, max: usize) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

fn packages(value: &Value) -> Vec<Package> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .take(512)
        .filter_map(|row| {
            Some(Package {
                name: text(&row["name"], 160)?,
                version: text(&row["version"], 160)?,
                installed: None,
            })
        })
        .collect()
}

fn held_details(value: &Value) -> Vec<String> {
    let removed = value["held_removals"].as_array();
    let (remove, update): (Vec<_>, Vec<_>) = value["held"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| text(name, 160))
        .partition(|name| removed.is_some_and(|rows| rows.iter().any(|row| row == name)));
    let mut details = Vec::new();
    if !update.is_empty() {
        details.push(tr!("shell-live-held", "packages" => update.join(", ")));
    }
    if !remove.is_empty() {
        details.push(tr!("shell-live-held-remove", "packages" => remove.join(", ")));
    }
    details
}

fn review(value: &Value) -> Review {
    match value["status"].as_str() {
        // "installed": the reviewed set was applied; nothing more until the next check.
        Some("up-to-date" | "installed") => Review::UpToDate,
        Some("available" | "download-required") => match (
            value["count"].as_u64(),
            value["removal_count"].as_u64(),
            text(&value["review_sha256"], 64).filter(|s| s.len() == 64),
        ) {
            (Some(count), Some(removals), Some(review_sha256)) => Review::Available {
                count,
                removals,
                held: held_details(value),
                download_bytes: value["download_bytes"].as_u64(),
                packages: packages(&value["packages"]),
                removed: packages(&value["removals"]),
                review_sha256: (value["status"] == "available").then_some(review_sha256),
                predicted: Activation::parse(&value["predicted"]),
            },
            _ => Review::Failed,
        },
        Some("metered") => match value["count"].as_u64() {
            Some(count) => Review::Metered {
                count,
                download_bytes: value["download_bytes"].as_u64(),
            },
            None => Review::Failed,
        },
        Some("postponed") => Review::Postponed,
        Some("insufficient-efi-space") => Review::InsufficientEfiSpace,
        Some("failed") => Review::Failed,
        _ => Review::NotChecked,
    }
}

fn outcome(job: &Value) -> Option<Outcome> {
    match job["phase"].as_str()? {
        "complete" => match job["result"].as_str()? {
            "nothing-to-do" => Some(Outcome::NothingToDo),
            "applied" | "applied-restart" | "applied-sign-out" => Some(Outcome::Applied),
            // A result this Settings does not know is not reported as success.
            _ => None,
        },
        "failed" | "refused" => Some(Outcome::Failed(
            job["result"]
                .as_str()
                .or_else(|| job["message"].as_str())
                .unwrap_or_default()
                .chars()
                .take(400)
                .collect(),
        )),
        "interrupted" => Some(Outcome::Interrupted),
        _ => None,
    }
}

// Both providers can retain an interrupted job when they publish a new review.
fn last_outcome(value: &Value, last: Option<Outcome>) -> Option<Outcome> {
    if last != Some(Outcome::Interrupted) {
        return last;
    }
    let Some(checked) = value["review"]["checked_seconds"].as_i64() else {
        return last;
    };
    let since_job = value["job"]["utc_seconds"]
        .as_i64()
        .is_some_and(|started| checked > started);
    let this_boot = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|stat| {
            stat.lines()
                .find_map(|line| line.strip_prefix("btime ")?.parse::<i64>().ok())
        })
        .is_some_and(|boot| (boot..=chrono::Utc::now().timestamp()).contains(&checked));
    if since_job || this_boot { None } else { last }
}

fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|id| id.trim().to_owned())
}

impl Overview {
    /// What to say when changes are missing after an update.
    pub fn missing_detail(&self) -> String {
        if self.missing_folders.is_empty() {
            tr("shell-live-changes-missing-detail").to_owned()
        } else {
            crate::tr!("shell-live-changes-missing-folders",
                "folders" => self.missing_folders.join(", "))
        }
    }

    /// Fills in the version each package to be installed replaces, from Pacman's
    /// local database.
    pub fn read_installed(&mut self, database: &std::path::Path) {
        let Review::Available { packages, .. } = &mut self.review else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(database) else {
            return;
        };
        let installed: std::collections::HashMap<String, String> = entries
            .flatten()
            .filter_map(|entry| {
                let entry = entry.file_name().into_string().ok()?;
                let (rest, release) = entry.rsplit_once('-')?;
                let (name, version) = rest.rsplit_once('-')?;
                Some((name.to_owned(), format!("{version}-{release}")))
            })
            .collect();
        for package in packages {
            package.installed = installed.get(&package.name).cloned();
        }
    }

    /// Automatic setup can finish without a user-initiated update job.
    pub fn needs_poll(&self) -> bool {
        self.running || self.unread || self.switching == Some(Switching::Waiting)
    }

    /// During service replacement a sample can describe the work, but cannot
    /// start a job or settle an earlier request.
    pub fn unavailable(previous: Option<&Self>) -> Option<Self> {
        let sample = Progress::sample()?;
        let mut view = Self::host(&Value::Null);
        view.provider = Provider::Managed;
        view.unread = true;
        if let Some(old) = previous.filter(|old| old.running) {
            view.running = true;
            view.receipt = old.receipt.clone();
            let id = view.receipt["request_id"]
                .as_str()
                .or_else(|| view.receipt["review_sha256"].as_str());
            if id == sample["id"].as_str()
                && id.is_some()
                && sample["kind"] == if view.checking() { "check" } else { "install" }
            {
                view.progress = Some(Progress::parse(&sample));
            }
        }
        Some(view)
    }

    pub fn checking(&self) -> bool {
        self.running && self.receipt["kind"] == "check"
    }

    pub fn installing(&self) -> bool {
        self.running && !self.checking()
    }

    /// `Query live-updates` from the managed provider.
    pub fn managed(value: &Value) -> Option<Self> {
        if value["mode"] == "switching" {
            let adoption = &value["adoption"];
            let switching = match (adoption["state"].as_str(), adoption["reason"].as_str()) {
                (Some("deferred"), Some("space")) => Switching::Space,
                (Some("deferred"), Some("previous-update-unfinished")) => Switching::Unfinished,
                (Some("deferred"), _) => Switching::Blocked,
                _ => Switching::Waiting,
            };
            let mut overview = Self::host(&Value::Null);
            overview.provider = Provider::Managed;
            overview.switching = Some(switching);
            return Some(overview);
        }
        if value["mode"] != "managed" {
            return None;
        }
        let status = &value["status"];
        let job = &value["job"];
        let running = matches!(job["phase"].as_str(), Some("queued" | "running"));
        let this_boot =
            job["boot_id"].as_str().is_some() && job["boot_id"].as_str() == boot_id().as_deref();
        let points = value["points"]
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
            .filter_map(|row| {
                Some(Point {
                    id: text(&row["id"], 96)?,
                    when: row["utc_seconds"].as_i64(),
                    state: match row["state"].as_str() {
                        Some("current") => PointState::Current,
                        Some("ready-after-restart") => PointState::ReadyAfterRestart,
                        Some("didnt-start") => PointState::DidntStart,
                        _ => PointState::Previous,
                    },
                    changes: row["changes"].as_u64().unwrap_or(0),
                    kernel: text(&row["kernel"], 96),
                    kernel_changed: row["kernel_changed"] == true,
                    interrupted: row["interrupted"] == true,
                    baseline: row["baseline"] == true,
                })
            })
            .collect();
        let runtime = &value["runtime"];
        let damage = RuntimeDamage::parse(&runtime["damaged"]);
        let unchecked = value.get("runtime").is_some_and(Value::is_null);
        let incomplete = value.get("runtime").is_some()
            && !unchecked
            && (!runtime["damaged"].is_array()
                || runtime["unverified"]
                    .as_array()
                    .is_some_and(|rows| !rows.is_empty()));
        let recovery_required = runtime["recovery"] == true;
        let action = if !incomplete
            && !recovery_required
            && damage.is_some()
            && runtime["damaged"] == value["review"]["runtime_repair"]
        {
            match value["review"]["runtime_action"].as_str() {
                Some("reinstall") => Some("shell-runtime-install"),
                Some("update") => Some("shell-runtime-update"),
                _ => None,
            }
        } else {
            None
        };
        let stale = value["review"]["runtime_repair"].is_array() && action.is_none();
        Some(Self {
            damage,
            incomplete,
            unchecked,
            recovery_required,
            repair_pending: value["repair_pending"] == true,
            runtime_action: action,
            provider: Provider::Managed,
            depthcharge: value["boot_management"] == "depthcharge-android-v4",
            changes_missing: value["changes_missing"] == true,
            missing_folders: value["missing_folders"]
                .as_array()
                .into_iter()
                .flatten()
                .take(32)
                .filter_map(|folder| text(folder, 4096))
                .collect(),
            switching: None,
            review: if stale {
                Review::NotChecked
            } else {
                review(&value["review"])
            },
            checked: value["review"]["checked_seconds"].as_i64(),
            running,
            unread: false,
            progress: running
                .then(|| {
                    job["request_id"]
                        .as_str()
                        .or_else(|| job["review_sha256"].as_str())
                        .and_then(|id| Progress::published(id, job["kind"] == "check"))
                        .or_else(|| Progress::staged(&value["stage"]))
                })
                .flatten(),
            interrupted: status["interrupted"] == true,
            repair: match value["repair"].as_str() {
                Some("boot-files") => Some(Repair::BootFiles),
                Some("hook-changed-root") => Some(Repair::HookChangedRoot),
                _ => None,
            },
            activation: Activation::parse(&value["activation"]),
            last: last_outcome(value, outcome(job).filter(|_| this_boot)),
            last_applied: value["last_applied_seconds"].as_i64(),
            points,
            keep: value["keep"].as_u64().unwrap_or(3),
            removable_points: value["removable_points"].as_u64().unwrap_or(0),
            boot_free: value["boot_free_bytes"].as_u64(),
            preview: value["preview"] == true,
            receipt: value["job"].clone(),
            restored: value["restored"].is_object().then(|| Restored {
                id: text(&value["restored"]["id"], 96).unwrap_or_default(),
                source: text(&value["restored"]["source"], 96).unwrap_or_default(),
                awaiting_keep: value["restored"]["awaiting_keep"] == true,
            }),
        })
    }

    /// How a pending install ended, when the reported receipt is that
    /// request's and its result is one this Settings understands.
    pub fn receipt_result(
        &self,
        pending: &enzimos::PendingInstall,
    ) -> Option<Result<Installed, String>> {
        installed(&pending.result(&self.receipt)?)
    }

    /// The running preview, when it is the version saved before the interrupted update.
    pub fn way_back(&self) -> Option<&Point> {
        self.points
            .iter()
            .find(|point| self.preview && point.interrupted && point.state == PointState::Current)
    }

    /// Whether a restart is needed to activate the pending changes.
    pub fn restart_required(&self) -> bool {
        matches!(self.activation, Some(Activation::Restart(_)))
    }

    /// The plain Pacman provider's published status.
    pub fn host(value: &Value) -> Self {
        let job = &value["job"];
        let this_boot =
            job["boot_id"].as_str().is_some() && job["boot_id"].as_str() == boot_id().as_deref();
        // A worker that stopped without recording its end left the update interrupted.
        let alive = job["pid"]
            .as_u64()
            .is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists());
        let running = job["phase"] == "running" && this_boot && alive;
        let last = if job["phase"] == "running" && !running {
            Some(Outcome::Interrupted)
        } else {
            outcome(job).filter(|_| this_boot)
        };
        Self {
            damage: None,
            incomplete: false,
            unchecked: false,
            recovery_required: false,
            repair_pending: false,
            runtime_action: None,
            provider: Provider::Host,
            depthcharge: false,
            changes_missing: false,
            missing_folders: Vec::new(),
            switching: None,
            review: review(&value["review"]),
            checked: value["review"]["checked_seconds"].as_i64(),
            running,
            unread: false,
            progress: running.then(|| Progress::staged(&job["stage"])).flatten(),
            interrupted: false,
            repair: None,
            activation: Activation::parse(&job["activation"]).filter(|_| this_boot),
            last: last_outcome(value, last),
            last_applied: value["last_applied_seconds"].as_i64(),
            points: Vec::new(),
            keep: 0,
            removable_points: 0,
            boot_free: None,
            preview: false,
            restored: None,
            receipt: Value::Null,
        }
    }
}

/// Whether an update replaced this program's executable on disk. Services
/// that check their peer's installed executable then refuse this process.
pub fn executable_replaced() -> bool {
    replaced(std::fs::read_link("/proc/self/exe").ok().as_deref())
}

fn replaced(link: Option<&std::path::Path>) -> bool {
    link.and_then(std::path::Path::to_str)
        .is_some_and(|path| path.ends_with(" (deleted)"))
}

/// Start the installed version of this program in place of the running one,
/// reopening a visible page or keeping a windowless worker in its original mode.
pub fn restart_self(page: Option<&str>) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let Ok(link) = std::fs::read_link("/proc/self/exe") else {
        return std::io::Error::other("running executable unknown");
    };
    let path = link
        .to_str()
        .map(|path| path.trim_end_matches(" (deleted)").to_owned())
        .unwrap_or_default();
    let mut command = std::process::Command::new(path);
    if let Some(page) = page {
        command
            .arg("--reopen-settings")
            .env("ENZUI_SETTINGS_PAGE", page)
            .env_remove("ENZUI_SETTINGS_PLUGIN");
    } else {
        command.args(std::env::args_os().skip(1));
    }
    command.exec()
}

/// What a failed install means and what to do, from its backend diagnostic.
pub fn failure_message(raw: &str) -> String {
    failure_detail(raw).unwrap_or_else(|| tr("shell-live-failed-generic").into())
}

fn failure_detail(raw: &str) -> Option<String> {
    named_failure(raw).or_else(|| failure_key(raw).map(|key| tr(key).into()))
}

/// What a diagnostic that names the package, file or option in the way says about it.
fn named_failure(raw: &str) -> Option<String> {
    let after = |start| raw.split_once(start).map(|(_, rest)| rest);
    if let Some((file, package)) =
        after("file in the way: ").and_then(|rest| rest.rsplit_once(" owned by "))
    {
        Some(if package == "no package" {
            crate::tr!("shell-live-failed-file", "file" => file)
        } else {
            crate::tr!("shell-live-failed-file-owned", "file" => file, "package" => package)
        })
    } else if let Some((file, (package, other))) = after("file in two packages: ")
        .and_then(|rest| rest.rsplit_once(" in "))
        .and_then(|(file, packages)| Some((file, packages.split_once(" and ")?)))
    {
        Some(
            crate::tr!("shell-live-failed-file-twice", "file" => file, "package" => package, "other" => other),
        )
    } else if let Some((package, dependency)) =
        after("dependency would break: ").and_then(|rest| rest.split_once(" needs "))
    {
        Some(
            crate::tr!("shell-live-failed-dependency", "package" => package, "dependency" => dependency),
        )
    } else {
        after("Pacman option not supported: ")
            .map(|option| crate::tr!("shell-live-failed-option", "option" => option))
    }
}

/// Whether an install ended with `message` because the service was busy.
pub fn service_busy(message: &str) -> bool {
    [
        enzimos::code_message("service-busy"),
        tr("shell-live-failed-busy"),
    ]
    .contains(&message)
}

fn failure_key(raw: &str) -> Option<&'static str> {
    let raw = raw.to_ascii_lowercase();
    let has = |phrases: &[&str]| phrases.iter().any(|phrase| raw.contains(phrase));
    Some(if raw.contains("restart to finish the previous update") {
        "shell-live-failed-restart-first"
    } else if raw.contains("retention") {
        "shell-live-failed-retention"
    } else if raw.contains("update-efi-space-insufficient") {
        "shell-update-refused-efi-space"
    } else if has(&[
        "clock moved backwards",
        "system time stepped backward",
        "system clock precedes",
    ]) {
        "shell-live-failed-clock"
    } else if has(&[
        "insufficient esp",
        "esp headroom",
        "boot volume space",
        "not enough space on the boot volume",
    ]) {
        "shell-live-failed-boot-space"
    } else if has(&[
        "no space left",
        "not enough free disk space",
        "disk full",
        "enospc",
        "insufficient btrfs space",
        "insufficient free space",
        "headroom",
    ]) {
        "shell-live-failed-disk-space"
    } else if raw == "service-busy"
        || has(&[
            "unable to lock database",
            "could not lock database",
            "database is locked",
            "transaction is already active",
            "live update job is already active",
            "transaction is active or its lock requires review",
        ])
    {
        "shell-live-failed-busy"
    } else if has(&["changed", "stale"]) {
        "shell-live-failed-changed"
    } else if has(&[
        "signature",
        "trust",
        "epoch",
        "expired",
        "invalid or corrupted database",
    ]) {
        "shell-live-failed-verify"
    } else if has(&["pacman sync refresh", "failed to synchronize all databases"]) {
        "shell-live-failed-sync"
    } else if has(&[
        "network",
        "download",
        "could not resolve",
        "failed retrieving file",
        "failed to retrieve some files",
    ]) {
        "shell-live-failed-network"
    } else if has(&["conflict", "manual"]) {
        "shell-live-failed-manual"
    } else {
        return None;
    })
}

/// The install outcome an update result names; `None` for a result this
/// Settings does not know.
fn installed(result: &Value) -> Option<Result<Installed, String>> {
    Some(match result["status"].as_str()? {
        "nothing-to-do" => Ok(Installed::NothingToDo),
        "applied-restart" => Ok(Installed::AppliedRestart),
        "applied" | "applied-sign-out" => Ok(Installed::Applied),
        "review-changed" => Ok(Installed::ReviewChanged),
        "interrupted" => Err(tr("shell-live-interrupted-title").into()),
        "failed" => Err(failure_message(
            result["message"].as_str().unwrap_or_default(),
        )),
        _ => return None,
    })
}

/// How an install request ended, as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    Applied,
    AppliedRestart,
    NothingToDo,
    ReviewChanged,
}

impl SystemSettings {
    /// The live update provider this computer has, if any.
    pub async fn live_updates(&self) -> Option<Result<Overview, String>> {
        if self.demo {
            return None;
        }
        if let Some(backend) = self.enzimos().await {
            let Ok(capabilities) = backend.capabilities().await else {
                // A dead bus connection is replaced on the next read.
                self.enzimos.invalidate().await;
                return Some(Err(enzimos::Refusal::Unavailable.message()));
            };
            if capabilities["live_updates"]["provider"] != "managed" {
                return None;
            }
            return Some(match backend.query("live-updates").await {
                Ok(value) => {
                    Overview::managed(&value).ok_or_else(|| enzimos::Refusal::Invalid.message())
                }
                Err(refusal) => Err(refusal.message()),
            });
        }
        if std::path::Path::new(SYSTEM1_ACTIVATION).exists() {
            // This system has the backend, but it cannot be reached right now.
            return Some(Err(enzimos::Refusal::Unavailable.message()));
        }
        if !std::path::Path::new(HOST_WORKER).exists() {
            return None;
        }
        Some(Ok(match std::fs::read(HOST_STATUS) {
            Ok(bytes) if bytes.len() <= 1 << 20 => {
                Overview::host(&serde_json::from_slice(&bytes).unwrap_or(Value::Null))
            }
            _ => Overview::host(&Value::Null),
        }))
    }

    fn live_allowed(&self) -> Result<(), String> {
        if self.writes_allowed {
            Ok(())
        } else {
            Err(tr("shell-system-changes-are-off-in-this-preview").into())
        }
    }

    async fn live_run(
        &self,
        schema: u32,
        operation: &str,
        selection: Option<Value>,
        on_phase: impl FnMut(UpdateJobPhase),
    ) -> Result<Value, String> {
        self.live_run_observed(schema, operation, selection, on_phase, &mut None)
            .await
    }

    /// Like `live_run`; an update whose result is unknown leaves its request
    /// in `pending`, so only that request's receipt can settle it later.
    async fn live_run_observed(
        &self,
        schema: u32,
        operation: &str,
        selection: Option<Value>,
        on_phase: impl FnMut(UpdateJobPhase),
        pending: &mut Option<enzimos::PendingInstall>,
    ) -> Result<Value, String> {
        self.live_allowed()?;
        // Updates wait while the independent recovery environment is prepared.
        if operation == "live-update-apply"
            && let Some(job) = super::recovery_job().await
        {
            return Err(super::recovery_wait_message(job));
        }
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        if operation == "live-update-apply" {
            let view = backend
                .query("live-updates")
                .await
                .map_err(|reason| reason.message())?;
            let overview =
                Overview::managed(&view).ok_or_else(|| enzimos::Refusal::Invalid.message())?;
            if overview.restart_required() {
                return Err(tr("shell-live-failed-restart-first").into());
            }
        }
        let planned = backend
            .plan(schema, operation, selection)
            .await
            .map_err(|refusal| match refusal {
                enzimos::Refusal::Code(code) if code == "operation-unavailable" => {
                    tr("shell-live-not-available-now").to_owned()
                }
                other => other.message(),
            })?;
        backend
            .finish_observed(&planned, Duration::from_secs(4 * 3600), on_phase, |_| {})
            .await
            .map_err(|refusal| {
                if let enzimos::Refusal::UncertainUpdate(request) = &refusal {
                    *pending = Some((**request).clone());
                }
                refusal.message()
            })
    }

    /// Resolve the full update and check that the EFI System Partition can hold it.
    /// On a metered connection the update is only resolved unless `allow_metered`.
    pub async fn live_check(&self, provider: Provider, allow_metered: bool) -> Result<(), String> {
        match self.check_once(provider, allow_metered, None).await? {
            Check::Finished => Ok(()),
            Check::Busy => Err(enzimos::code_message("service-busy").into()),
        }
    }

    /// The backup the service reports as running, to explain why it is busy.
    pub async fn running_backup(&self) -> Option<crate::backup_activity::Running> {
        let status = self.enzimos().await?.query("backups").await.ok()?;
        crate::backup_activity::Running::from_status(&status)
    }

    pub async fn check_once(
        &self,
        provider: Provider,
        allow_metered: bool,
        limit: Option<u64>,
    ) -> Result<Check, String> {
        self.live_allowed()?;
        match provider {
            Provider::Managed => {
                if let Some(job) = super::recovery_job().await {
                    return Err(super::recovery_wait_message(job));
                }
                let backend = self
                    .enzimos()
                    .await
                    .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
                let mut selection = json!({"allow_metered": allow_metered});
                if let Some(bytes) = limit {
                    selection["metered_limit"] = json!(bytes);
                }
                let result = async {
                    let plan = backend
                        .plan(CHECK, "live-update-check", Some(selection))
                        .await?;
                    backend.finish(&plan, Duration::from_secs(4 * 3600)).await
                }
                .await;
                match result {
                    Err(enzimos::Refusal::Code(code))
                        if matches!(code.as_str(), "service-busy" | "job-store-busy") =>
                    {
                        Ok(Check::Busy)
                    }
                    Err(enzimos::Refusal::Code(code)) if code == "operation-unavailable" => {
                        Err(tr("shell-live-not-available-now").into())
                    }
                    Err(error) => Err(error.message()),
                    Ok(result) if result["status"] == "failed" => {
                        if matches!(
                            result["message"].as_str(),
                            Some("service-busy" | "job-store-busy")
                        ) {
                            return Ok(Check::Busy);
                        }
                        Err(result["message"]
                            .as_str()
                            .and_then(failure_detail)
                            .unwrap_or_else(|| tr("shell-update-check-failed").into()))
                    }
                    Ok(_) => Ok(Check::Finished),
                }
            }
            Provider::Host => self
                .controls
                .run_with(
                    "systemctl",
                    &["--job-mode=fail", "start", HOST_CHECK],
                    None,
                    Duration::from_secs(3600),
                )
                .await
                .map(|_| Check::Finished)
                .map_err(|_| tr("shell-update-check-failed").into()),
        }
    }

    /// Install exactly the reviewed package set.
    pub async fn live_install(
        &self,
        provider: Provider,
        review_sha256: &str,
        mut on_phase: impl FnMut(UpdateJobPhase),
        pending: &mut Option<enzimos::PendingInstall>,
    ) -> Result<Installed, String> {
        self.live_allowed()?;
        if review_sha256.len() != 64 || !review_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(enzimos::Refusal::Invalid.message());
        }
        let result = match provider {
            Provider::Managed => {
                let selection = json!({"review_sha256": review_sha256});
                match self
                    .live_run_observed(
                        APPLY,
                        "live-update-apply",
                        Some(selection),
                        on_phase,
                        pending,
                    )
                    .await
                {
                    Ok(value) => value,
                    Err(message)
                        if message == enzimos::code_message("job-plan-changed")
                            || message == tr("shell-live-not-available-now") =>
                    {
                        return Ok(Installed::ReviewChanged);
                    }
                    Err(message) => return Err(message),
                }
            }
            Provider::Host => {
                on_phase(UpdateJobPhase::AwaitingApproval);
                let unit = format!("enzimos-host-update@{review_sha256}.service");
                let started = self
                    .controls
                    .run_with(
                        "systemctl",
                        &["--job-mode=fail", "start", &unit],
                        None,
                        Duration::from_secs(4 * 3600),
                    )
                    .await;
                let status = std::fs::read(HOST_STATUS)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .unwrap_or(Value::Null);
                let job = &status["job"];
                if started.is_err() && job["review_sha256"] != review_sha256 {
                    return Err(tr("shell-live-not-authorized").into());
                }
                json!({"status": match job["phase"].as_str() {
                    Some("complete") => job["result"].clone(),
                    Some("failed") if job["result"] == "review-changed" => json!("review-changed"),
                    Some("failed") => json!("failed"),
                    _ => json!("interrupted"),
                }, "message": job["result"]})
            }
        };
        installed(&result).unwrap_or_else(|| {
            Err(failure_message(
                result["message"].as_str().unwrap_or_default(),
            ))
        })
    }

    /// Select a dated restore point for the next start only.
    pub async fn live_try(&self, id: &str, kernel: &str) -> Result<bool, String> {
        let result = self
            .live_run(
                TRY,
                "live-restore-try",
                Some(json!({"id": id, "kernel": kernel})),
                |_| {},
            )
            .await?;
        Ok(result["status"] == "selected-once")
    }

    /// Prepare to go back to a restore point after the next restart.
    pub async fn live_keep(&self, id: &str) -> Result<bool, String> {
        let result = self
            .live_run(KEEP, "live-restore-keep", Some(json!({"id": id})), |_| {})
            .await?;
        Ok(result["status"] == "selected-once")
    }

    /// Make the restored system that is running now the normal one.
    pub async fn live_confirm(&self, id: &str) -> Result<(), String> {
        self.live_run(
            CONFIRM,
            "live-restore-confirm",
            Some(json!({"id": id})),
            |_| {},
        )
        .await
        .map(drop)
    }

    /// Finish or safely unwind an interrupted update.
    pub async fn live_repair(&self) -> Result<bool, String> {
        let result = self
            .live_run(REPAIR, "live-update-repair", None, |_| {})
            .await?;
        Ok(result["interrupted"] == false)
    }

    /// Remove older unpinned restore points while keeping at least the newest one.
    pub async fn live_prune(&self) -> Result<u64, String> {
        let result = self
            .live_run(PRUNE, "live-restore-prune", None, |_| {})
            .await?;
        Ok(result["removed"].as_u64().unwrap_or(0))
    }

    /// Retry the switch to live updates. `true` once the system has switched.
    pub async fn live_adopt(&self) -> Result<bool, String> {
        let result = self.live_run(ADOPT, "live-adopt", None, |_| {}).await?;
        Ok(result["status"] == "complete")
    }

    /// Settings may match neither the executable at login nor the one now installed.
    /// Ask Shell to confirm instead of sending a privileged compositor command.
    pub async fn confirm_update(&self, restart: bool) -> Result<(), String> {
        use crate::notifications::server::{PATH, SERVICE, UPDATES};
        self.live_allowed()?;
        if !self.controls.allow_power {
            return Err(
                tr("shell-system-power-actions-are-disabled-in-this-nested-preview").into(),
            );
        }
        let request = async {
            let bus = crate::bus::session().await?;
            let reply = bus
                .call_method(Some(SERVICE), PATH, Some(UPDATES), "Confirm", &restart)
                .await
                .ok()?;
            reply.body().deserialize::<bool>().ok()
        };
        match crate::bus::bounded(request).await {
            Some(Some(true)) => Ok(()),
            _ => Err(tr("shell-live-confirm-failed").into()),
        }
    }

    /// When this login session started, in UTC seconds.
    pub async fn session_started(&self) -> Option<i64> {
        let id = std::env::var("XDG_SESSION_ID").ok()?;
        let path = format!("/org/freedesktop/login1/session/{}", login1_path(&id));
        let connection = crate::bus::system().await?;
        let proxy = zbus::Proxy::new(
            &connection,
            "org.freedesktop.login1",
            path,
            "org.freedesktop.login1.Session",
        )
        .await
        .ok()?;
        let micros: u64 = proxy.get_property("Timestamp").await.ok()?;
        i64::try_from(micros / 1_000_000).ok()
    }
}

/// Escape a session ID the way systemd escapes D-Bus object path labels.
fn login1_path(id: &str) -> String {
    id.bytes()
        .enumerate()
        .map(|(i, b)| {
            if b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()) {
                (b as char).to_string()
            } else {
                format!("_{b:02x}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_names_what_is_in_the_way() {
        for (raw, text) in [
            (
                "file in the way: /usr/bin/network owned by no package",
                "/usr/bin/network is in the way. It belongs to no package.",
            ),
            (
                "file in two packages: /usr/bin/a tool in one and other",
                "one and other can't be installed together because both contain /usr/bin/a tool.",
            ),
            (
                "dependency would break: old-tool needs icu=77",
                "old-tool needs icu=77. These updates can't satisfy that requirement.",
            ),
            (
                "enzimos-rolling-transaction exited 1: error: Pacman option not supported: XferCommand",
                "The Pacman option XferCommand isn't supported here.",
            ),
        ] {
            assert_eq!(failure_message(raw), text);
        }
    }

    #[test]
    fn progress_names_what_is_done_and_is_never_full() {
        let read = |value: Value| {
            let progress = Progress::parse(&value);
            (Progress::text(Some(&progress)), progress.permille)
        };
        assert_eq!(
            read(
                json!({"stage":"downloading","permille":212,"done":120_000_000,"total":480_000_000})
            ),
            ("Downloading, 120 of 480 MB.".into(), Some(212))
        );
        assert_eq!(
            read(json!({"stage":"downloading","permille":1,"done":900_000,"total":480_000_000})).0,
            "Downloading, 900 kB of 480 MB."
        );
        assert_eq!(
            read(json!({"stage":"installing","permille":1000,"done":34,"total":96})),
            ("Installing, 34 of 96 packages.".into(), Some(999))
        );
        assert_eq!(
            read(json!({"stage":"preparing"})),
            ("Starting…".into(), None)
        );
    }

    #[test]
    fn runtime_repair_requires_a_matching_review() {
        let mut view = managed();
        view["runtime"] = json!({"damaged":["enzimos-native-runtime"]});
        view["review"]["runtime_action"] = json!("reinstall");
        let read = |view: &Value| Overview::managed(view).expect("managed update status");
        assert_eq!(read(&view).damage, Some(RuntimeDamage::Services));
        assert_eq!(read(&view).runtime_action, None);
        view["review"]["runtime_repair"] = view["runtime"]["damaged"].clone();
        assert_eq!(read(&view).runtime_action, Some("shell-runtime-install"));
        view["review"]["runtime_action"] = json!("update");
        assert_eq!(read(&view).runtime_action, Some("shell-runtime-update"));
        view["runtime"]["damaged"] = json!([]);
        assert_eq!(read(&view).damage, None);
        assert_eq!(read(&view).review, Review::NotChecked);
        assert_eq!(read(&view).runtime_action, None);
        view["runtime"]["unverified"] = json!(["enzimos-native-runtime"]);
        assert!(read(&view).incomplete && !read(&view).unchecked);
        view["runtime"] = Value::Null;
        assert!(!read(&view).incomplete && read(&view).unchecked);
    }

    fn managed() -> Value {
        json!({"schema":1,"mode":"managed","preview":false,"stage":null,
            "status":{"interrupted":false},"keep":3,"removable_points":2,"boot_free_bytes":400_000_000u64,
            "review":{"status":"available","count":11,"removal_count":1,"download_bytes":12_345_678u64,"checked_seconds":1_764_700_000,
                "review_sha256":"a".repeat(64),"packages":[{"name":"linux","version":"6.18.66-1"}],
                "removals":[{"name":"old","version":"1-1"}],
                "predicted":{"action":"restart","reason":"kernel"}},
            "points":[{"id":"pre-update-1-x","utc_seconds":1_764_600_000,"state":"ready-after-restart",
                "changes":11,"kernel":"6.18.65-1-lts","kernel_changed":true}],
            "activation":{"action":"restart","reasons":["kernel","firmware"]},"job":null,"restored":null,
            "repair":"boot-files"})
    }

    #[test]
    fn only_the_pending_requests_receipt_settles_it() {
        let review = "a".repeat(64);
        let view = |job: Value| {
            let mut value = managed();
            value["job"] = job;
            Overview::managed(&value).unwrap()
        };
        let receipt = |id: &str, review: &str, result: &str| {
            json!({"request_id":id,"review_sha256":review,"phase":"complete",
                "result":result,"utc_seconds":200})
        };
        let pending = enzimos::PendingInstall::new("request-b", &review, 100);
        assert_eq!(
            view(receipt("request-a", &review, "applied")).receipt_result(&pending),
            None
        );
        assert_eq!(
            view(receipt("request-b", &"b".repeat(64), "applied")).receipt_result(&pending),
            None
        );
        let mut running = receipt("request-b", &review, "applied");
        running["phase"] = json!("running");
        assert_eq!(view(running).receipt_result(&pending), None);
        assert_eq!(
            view(receipt("request-b", &review, "applied-later-kind")).receipt_result(&pending),
            None
        );
        let mut unnamed = receipt("request-b", &review, "applied");
        unnamed.as_object_mut().unwrap().remove("request_id");
        assert_eq!(view(unnamed).receipt_result(&pending), None);
        let mut unknown = receipt("request-a", &review, "applied-later-kind");
        unknown["boot_id"] = json!(boot_id());
        assert_eq!(view(unknown).last, None);
        assert_eq!(
            view(receipt("request-b", &review, "applied-restart")).receipt_result(&pending),
            Some(Ok(Installed::AppliedRestart))
        );
        let mut failed = receipt("request-b", &review, "boom");
        failed["phase"] = json!("failed");
        assert!(matches!(
            view(failed).receipt_result(&pending),
            Some(Err(_))
        ));
    }
}
