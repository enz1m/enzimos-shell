//! Live system updates: the managed enzimOS provider with dated restore points
//! (System1 `live-updates`) and the plain Pacman provider of other Arch systems.

use super::{SystemSettings, UpdateJobPhase, enzimos};
use enzimos_shell::i18n::tr;
use serde_json::{Value, json};
use std::time::Duration;

/// Status the plain Pacman worker publishes for Settings.
pub const HOST_STATUS: &str = "/var/lib/enzimos-host-updates/status.json";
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
        download_bytes: Option<u64>,
        packages: Vec<Package>,
        removed: Vec<Package>,
        review_sha256: String,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overview {
    pub damage: Option<RuntimeDamage>,
    pub incomplete: bool,
    pub recovery_required: bool,
    pub repair_pending: bool,
    pub runtime_action: Option<&'static str>,
    pub provider: Provider,
    /// Set while the system is still switching from the earlier updater.
    pub switching: Option<Switching>,
    pub review: Review,
    pub checked: Option<i64>,
    pub running: bool,
    pub stage: Option<Stage>,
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

fn review(value: &Value) -> Review {
    match value["status"].as_str() {
        // "installed": the reviewed set was applied; nothing more until the next check.
        Some("up-to-date" | "installed") => Review::UpToDate,
        Some("available") => match (
            value["count"].as_u64(),
            value["removal_count"].as_u64(),
            text(&value["review_sha256"], 64).filter(|s| s.len() == 64),
        ) {
            (Some(count), Some(removals), Some(review_sha256)) => Review::Available {
                count,
                removals,
                download_bytes: value["download_bytes"].as_u64(),
                packages: packages(&value["packages"]),
                removed: packages(&value["removals"]),
                review_sha256,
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

fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|id| id.trim().to_owned())
}

impl Overview {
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
        self.running || self.switching == Some(Switching::Waiting)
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
        let incomplete = value.get("runtime").is_some()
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
            recovery_required,
            repair_pending: value["repair_pending"] == true,
            runtime_action: action,
            provider: Provider::Managed,
            switching: None,
            review: if stale {
                Review::NotChecked
            } else {
                review(&value["review"])
            },
            checked: value["review"]["checked_seconds"].as_i64(),
            running,
            stage: Stage::parse(&value["stage"]),
            interrupted: status["interrupted"] == true,
            repair: match value["repair"].as_str() {
                Some("boot-files") => Some(Repair::BootFiles),
                Some("hook-changed-root") => Some(Repair::HookChangedRoot),
                _ => None,
            },
            activation: Activation::parse(&value["activation"]),
            last: outcome(job).filter(|_| this_boot),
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
            recovery_required: false,
            repair_pending: false,
            runtime_action: None,
            provider: Provider::Host,
            switching: None,
            review: review(&value["review"]),
            checked: value["review"]["checked_seconds"].as_i64(),
            running,
            stage: running.then(|| Stage::parse(&job["stage"])).flatten(),
            interrupted: false,
            repair: None,
            activation: Activation::parse(&job["activation"]).filter(|_| this_boot),
            last,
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
/// with the same arguments. Returns only when that fails.
pub fn restart_self() -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let Ok(link) = std::fs::read_link("/proc/self/exe") else {
        return std::io::Error::other("running executable unknown");
    };
    let path = link
        .to_str()
        .map(|path| path.trim_end_matches(" (deleted)").to_owned())
        .unwrap_or_default();
    std::process::Command::new(path)
        .args(std::env::args_os().skip(1))
        .exec()
}

/// What a failed install means and what to do, from its backend diagnostic.
pub fn failure_message(raw: &str) -> &'static str {
    tr(failure_key(raw).unwrap_or("shell-live-failed-generic"))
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
        "failed" => Err(failure_message(result["message"].as_str().unwrap_or_default()).into()),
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
        if matches!(operation, "live-update-check" | "live-update-apply")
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
            .finish_observed(&planned, Duration::from_secs(4 * 3600), on_phase)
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
        self.live_allowed()?;
        match provider {
            Provider::Managed => {
                let selection = json!({"allow_metered": allow_metered});
                let result = self
                    .live_run(CHECK, "live-update-check", Some(selection), |_| {})
                    .await?;
                if result["status"] == "failed" {
                    let key = result["message"].as_str().and_then(failure_key);
                    return Err(tr(key.unwrap_or("shell-update-check-failed")).into());
                }
                Ok(())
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
                .map(drop)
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
            Err(failure_message(result["message"].as_str().unwrap_or_default()).into())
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

    /// End the desktop session so updated desktop components start.
    pub async fn sign_out(&self) -> Result<(), String> {
        self.live_allowed()?;
        self.controls
            .apply(&crate::system_controls::Action::LogOut)
            .await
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
    fn managed_review_reports_a_metered_update_without_a_download() {
        assert_eq!(
            review(&json!({"status":"metered","count":3,"download_bytes":567_000_000u64})),
            Review::Metered {
                count: 3,
                download_bytes: Some(567_000_000)
            }
        );
        assert_eq!(review(&json!({"status":"metered"})), Review::Failed);
    }

    #[test]
    fn managed_review_reports_insufficient_efi_space() {
        assert_eq!(
            review(&json!({"status":"insufficient-efi-space"})),
            Review::InsufficientEfiSpace
        );
    }

    #[test]
    fn managed_view_keeps_dates_and_plain_states() {
        let view = Overview::managed(&managed()).unwrap();
        assert_eq!(view.provider, Provider::Managed);
        assert!(view.restart_required());
        let mut sign_out = managed();
        sign_out["activation"] = json!({"action":"sign-out"});
        assert!(!Overview::managed(&sign_out).unwrap().restart_required());
        assert!(matches!(
            view.review,
            Review::Available {
                count: 11,
                removals: 1,
                download_bytes: Some(12_345_678),
                ..
            }
        ));
        assert_eq!(view.removable_points, 2);
        assert_eq!(
            view.activation,
            Some(Activation::Restart(vec![Reason::Kernel, Reason::Firmware]))
        );
        assert_eq!(view.points[0].state, PointState::ReadyAfterRestart);
        assert_eq!(view.repair, Some(Repair::BootFiles));
        assert_eq!(view.points[0].when, Some(1_764_600_000));
        assert!(Overview::managed(&json!({"mode":"disabled"})).is_none());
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

    #[test]
    fn only_an_unlinked_executable_counts_as_replaced() {
        use std::path::Path;
        assert!(replaced(Some(Path::new(
            "/usr/lib/enzimos-desktop/bin/enzimos-settings (deleted)"
        ))));
        assert!(!replaced(Some(Path::new(
            "/usr/lib/enzimos-desktop/bin/enzimos-settings"
        ))));
        assert!(!replaced(None));
    }

    #[test]
    fn switching_view_names_what_holds_the_switch() {
        let view = |adoption: Value| {
            let overview =
                Overview::managed(&json!({"mode":"switching","adoption":adoption})).unwrap();
            assert_eq!(
                overview.needs_poll(),
                overview.switching == Some(Switching::Waiting)
            );
            overview.switching
        };
        assert_eq!(view(Value::Null), Some(Switching::Waiting));
        assert_eq!(
            view(json!({"state":"waiting","reason":"recovery-image"})),
            Some(Switching::Waiting)
        );
        assert_eq!(
            view(json!({"state":"deferred","reason":"space"})),
            Some(Switching::Space)
        );
        assert_eq!(
            view(json!({"state":"deferred","reason":"previous-update-unfinished"})),
            Some(Switching::Unfinished)
        );
        assert_eq!(
            view(json!({"state":"deferred","reason":"update-source"})),
            Some(Switching::Blocked)
        );
        let ready = Overview::managed(&managed()).unwrap();
        assert_eq!(ready.switching, None);
        assert!(!ready.needs_poll());
    }

    #[test]
    fn host_view_has_no_restore_points() {
        let view = Overview::host(&json!({"review":{"status":"up-to-date"}}));
        assert_eq!(view.provider, Provider::Host);
        assert_eq!(view.review, Review::UpToDate);
        assert!(view.points.is_empty());
        assert_eq!(Overview::host(&Value::Null).review, Review::NotChecked);
    }

    #[test]
    fn update_failures_distinguish_sync_clock_lock_and_disk_errors() {
        for (raw, key) in [
            (
                "Pacman sync refresh exited 1: error: failed to synchronize all databases (unexpected error)",
                "sync",
            ),
            (
                "error: failed retrieving file: Could not resolve host",
                "network",
            ),
            ("expired TUF epoch or clock moved backwards", "clock"),
            (
                "TUF repository verification failed: System time stepped backward",
                "clock",
            ),
            (
                "live admission refused: system clock precedes TUF verification time",
                "clock",
            ),
            ("expired TUF release epoch", "verify"),
            (
                "managed Pacman transaction is active or its lock requires review",
                "busy",
            ),
            (
                "Pacman sync refresh exited 1: error: failed to synchronize all databases (unable to lock database)",
                "busy",
            ),
            (
                "Pacman sync refresh exited 1: error: No space left on device",
                "disk-space",
            ),
            (
                "insufficient free space for update download: 100 MiB needed, 10 MiB available",
                "disk-space",
            ),
            (
                "insufficient free space for target download: 100 MiB needed, 10 MiB available",
                "disk-space",
            ),
            (
                "insufficient ESP reserve for managed live update",
                "boot-space",
            ),
            ("generation publication ESP headroom", "boot-space"),
            (
                "live admission refused: Restart to finish the previous update first",
                "restart-first",
            ),
            (
                "live admission refused: dated restore point retention has no unreferenced candidate",
                "retention",
            ),
        ] {
            assert_eq!(
                failure_key(raw).unwrap(),
                format!("shell-live-failed-{key}")
            );
        }
        assert_eq!(
            failure_key("update-efi-space-insufficient"),
            Some("shell-update-refused-efi-space")
        );
        for raw in [
            "reviewed live transaction exited 1: error: expected paths",
            "deployment blocked by policy",
        ] {
            assert_eq!(failure_key(raw), None);
        }
    }

    #[test]
    fn session_paths_match_systemd_escaping() {
        assert_eq!(login1_path("2"), "_32");
        assert_eq!(login1_path("c1"), "c1");
    }
}
