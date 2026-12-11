//! Additional drivers: detected hardware, its driver state and reviewed System1 changes.
use crate::{
    i18n::tr,
    system_settings::enzimos::{Backend, Planned, Refusal},
};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};

pub const SETTINGS_ROUTE: &str = "updates/drivers";
pub(crate) const BACKGROUND_UNIT: &str = "enzimos-hardware-drivers.service";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Status {
    pub available: bool,
    /// A live update waits for a restart; no driver can change until then.
    #[serde(default)]
    pub restart_first: bool,
    #[serde(default)]
    pub running_kernel: String,
    pub drivers: Vec<Driver>,
    #[serde(default)]
    pub build_tools: Option<BuildTools>,
}

/// The DKMS toolchain and kernel headers, shared by every driver built on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct BuildTools {
    pub download_bytes: u64,
    pub installed_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Driver {
    pub id: String,
    pub package: String,
    pub policy: Policy,
    pub licence: Licence,
    pub detected: bool,
    pub version: Option<String>,
    pub variant: Option<String>,
    pub state: State,
    #[serde(default)]
    pub kernels: Vec<KernelBuild>,
    #[serde(default)]
    pub headers_needed: Vec<String>,
    #[serde(default)]
    pub dismissed: bool,
    #[serde(default)]
    pub background: Option<Background>,
    #[serde(default)]
    pub origin: Option<String>,
    pub removable: bool,
    #[serde(default)]
    pub download_bytes: Option<u64>,
    #[serde(default)]
    pub installed_bytes: Option<u64>,
    #[serde(default)]
    pub uses_build_tools: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Policy {
    Automatic,
    Offered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Licence {
    Free,
    Community,
    Proprietary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Available,
    InUse,
    RestartNeeded,
    NotNeeded,
    Building,
    BuildFailed,
    HeadersMissing,
    NotBuilt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Background {
    Pending,
    DeferredMetered,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct KernelBuild {
    pub release: String,
    pub pkgbase: String,
    pub state: KernelState,
    pub log: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KernelState {
    Built,
    Building,
    HeadersMissing,
    Failed,
    Pending,
}

/// A change Settings asks System1 to review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Install,
    Remove,
    /// Add the kernel headers DKMS needs for kernels installed after the driver.
    Headers,
}

impl Change {
    fn wire(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Remove => "remove",
            Self::Headers => "headers",
        }
    }
}

impl Driver {
    pub fn title(&self) -> &'static str {
        tr(match self.id.as_str() {
            "intel-ipu6-camera" => "shell-driver-intel-ipu6-camera",
            "intel-ipu7-camera" => "shell-driver-intel-ipu7-camera",
            "broadcom-sta-wifi" => "shell-driver-broadcom-sta-wifi",
            "surface-touch" => "shell-driver-surface-touch",
            "broadcom-cv3-fingerprint" => "shell-driver-broadcom-cv3-fingerprint",
            "face-unlock" => "shell-driver-face-unlock",
            _ => "shell-additional-drivers",
        })
    }

    /// What the driver enables, in plain language.
    pub fn description(&self) -> &'static str {
        tr(match self.id.as_str() {
            "intel-ipu6-camera" => "shell-driver-intel-ipu6-camera-detail",
            "intel-ipu7-camera" => "shell-driver-intel-ipu7-camera-detail",
            "broadcom-sta-wifi" => "shell-driver-broadcom-sta-wifi-detail",
            "surface-touch" => "shell-driver-surface-touch-detail",
            "broadcom-cv3-fingerprint" => "shell-driver-broadcom-cv3-fingerprint-detail",
            "face-unlock" => "shell-driver-face-unlock-detail",
            _ => "shell-additional-drivers-description",
        })
    }

    pub fn icon(&self) -> &'static str {
        match self.id.as_str() {
            "intel-ipu6-camera" | "intel-ipu7-camera" => "camera",
            "broadcom-sta-wifi" => "wifi",
            "surface-touch" => "pen-tool",
            "broadcom-cv3-fingerprint" => "fingerprint-pattern",
            "face-unlock" => "scan-face",
            _ => "cpu",
        }
    }

    pub fn installed(&self) -> bool {
        self.version.is_some()
    }

    /// The kernel whose state the summary names: the first one that needs attention.
    pub fn attention(&self) -> Option<&KernelBuild> {
        let wanted = match self.state {
            State::Building => KernelState::Building,
            State::BuildFailed => KernelState::Failed,
            State::HeadersMissing => KernelState::HeadersMissing,
            State::NotBuilt => KernelState::Pending,
            _ => return None,
        };
        self.kernels.iter().find(|kernel| kernel.state == wanted)
    }

    /// Whether the driver is worth a notification: present, missing, not removed by the
    /// user, and either waiting for the user or unable to install by itself.
    pub fn offer_worthy(&self) -> bool {
        self.detected
            && !self.installed()
            && !self.dismissed
            && (self.policy == Policy::Offered
                || matches!(
                    self.background,
                    Some(Background::Failed | Background::DeferredMetered)
                ))
    }

    /// Whether the background service installed it and it waits for a restart.
    pub fn restart_after_automatic_install(&self) -> bool {
        self.state == State::RestartNeeded && self.origin.as_deref() == Some("hardware")
    }
}

pub async fn read() -> Option<Status> {
    let backend = Backend::connect().await?;
    let result = backend.query("hardware-drivers").await.ok()?;
    (result["schema"] == 1)
        .then(|| serde_json::from_value(result).ok())
        .flatten()
}

fn refusal(error: &Refusal) -> String {
    if let Refusal::Code(code) = error {
        return match code.as_str() {
            "ai-update-required" => tr("shell-driver-error-update-required").into(),
            "ai-component-unpublished" | "ai-component-repository-unavailable" => {
                tr("shell-driver-error-unavailable").into()
            }
            "ai-component-trust-refused" => tr("shell-driver-error-trust").into(),
            "ai-component-repair-required" => tr("ai-component-repair-required").into(),
            "job-plan-changed" => tr("ai-component-review-changed").into(),
            _ => error.message(),
        };
    }
    error.message()
}

fn unavailable() -> String {
    tr("shell-the-enzimos-system-service-is-not-available").to_owned()
}

/// Ask System1 for the exact package changes, for review before approval.
///
/// # Errors
/// Returns a localized message when System1 cannot prepare a plan.
pub async fn plan(package: String, change: Change) -> Result<Planned, String> {
    let backend = Backend::connect().await.ok_or_else(unavailable)?;
    let planned = backend
        .plan(
            45,
            "hardware-driver-change",
            Some(serde_json::json!({"package":package,"change":change.wire()})),
        )
        .await
        .map_err(|error| refusal(&error))?;
    if package_count(&planned, change) == 0 {
        return Err(tr("shell-driver-error-failed").into());
    }
    Ok(planned)
}

fn field(change: Change) -> &'static str {
    if change == Change::Remove {
        "removals"
    } else {
        "packages"
    }
}

/// The number of packages a reviewed plan installs or removes.
pub fn package_count(planned: &Planned, change: Change) -> usize {
    planned.reply["ai_component_review"][field(change)]
        .as_array()
        .map_or(0, Vec::len)
}

/// The packages and versions a reviewed plan installs or removes.
pub fn package_details(planned: &Planned, change: Change) -> Option<String> {
    let rows = planned.reply["ai_component_review"][field(change)].as_array()?;
    rows.iter()
        .map(|row| {
            Some(format!(
                "{} {}",
                row["name"].as_str()?,
                row["version"].as_str()?
            ))
        })
        .collect::<Option<Vec<_>>>()
        .map(|rows| rows.join(", "))
}

/// Run the reviewed plan after administrator approval.
///
/// # Errors
/// Returns a localized message if approval or the transaction fails.
pub async fn change(planned: Planned, change: Change) -> Result<(), String> {
    let backend = Backend::connect().await.ok_or_else(unavailable)?;
    let result = backend
        .finish(&planned, Duration::from_secs(2400))
        .await
        .map_err(|error| refusal(&error))?;
    match result["status"].as_str() {
        Some("installed") if change != Change::Remove => Ok(()),
        Some("removed") if change == Change::Remove => Ok(()),
        Some("changed") => Err(tr("ai-component-review-changed").into()),
        Some("repair-required") => Err(tr("ai-component-repair-required").into()),
        Some("trust-refused") => Err(tr("shell-driver-error-trust").into()),
        Some("unavailable") => Err(tr("shell-driver-error-unavailable").into()),
        Some("update-required") => Err(tr("shell-driver-error-update-required").into()),
        Some("busy") => {
            Err(tr("shell-enzimos-is-busy-with-another-change-try-again-in-a-moment").into())
        }
        _ => Err(tr("shell-driver-error-failed").into()),
    }
}

/// Build a DKMS driver again for one kernel, after administrator approval.
///
/// # Errors
/// Returns a localized message if approval fails or the build fails again.
pub async fn rebuild(package: String, kernel: String) -> Result<(), String> {
    let backend = Backend::connect().await.ok_or_else(unavailable)?;
    let planned = backend
        .plan(
            46,
            "hardware-driver-rebuild",
            Some(serde_json::json!({"package":package,"kernel":kernel.clone()})),
        )
        .await
        .map_err(|error| refusal(&error))?;
    let result = backend
        .finish(&planned, Duration::from_secs(1500))
        .await
        .map_err(|error| refusal(&error))?;
    match result["status"].as_str() {
        Some("built") => Ok(()),
        _ => Err(crate::tr!("shell-driver-build-failed", "kernel" => kernel)),
    }
}

/// A size in bytes as megabytes, for download and disk use.
pub fn size_text(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1_000_000.0;
    if megabytes >= 10.0 {
        format!("{megabytes:.0} MB")
    } else {
        format!("{megabytes:.1} MB")
    }
}

/// What a notification should say, if anything new happened since the last one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Drivers wait for the user; the first new one is named.
    Available(Driver),
    /// The background service installed drivers that start after a restart.
    Restart(Driver),
}

fn notice_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("enzui/hardware-drivers-notice.json"))
}

/// What was already announced: offered drivers, and drivers announced as needing a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
struct Announced {
    #[serde(default)]
    offered: Vec<String>,
    #[serde(default)]
    restart: Vec<String>,
}

/// Decide the next notification for a status: drivers installed in the background that wait for
/// a restart first, then drivers waiting for the user. Each driver is announced once, so a
/// dismissed notification is never repeated for it.
fn decide(status: &Status, announced: &mut Announced) -> Option<Notice> {
    let restart = status
        .drivers
        .iter()
        .filter(|d| d.restart_after_automatic_install() && !announced.restart.contains(&d.package))
        .collect::<Vec<_>>();
    if let Some(first) = restart.first() {
        announced
            .restart
            .extend(restart.iter().map(|d| d.package.clone()));
        return Some(Notice::Restart((*first).clone()));
    }
    let offered = status
        .drivers
        .iter()
        .filter(|d| d.offer_worthy() && !announced.offered.contains(&d.package))
        .collect::<Vec<_>>();
    let first = offered.first()?;
    announced
        .offered
        .extend(offered.iter().map(|d| d.package.clone()));
    Some(Notice::Available((*first).clone()))
}

async fn wait_for_background() {
    use iced::futures::StreamExt as _;
    let Ok(system) = zbus::Connection::system().await else {
        return std::future::pending().await;
    };
    let Ok(manager) = zbus::Proxy::new(
        &system,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await
    else {
        return std::future::pending().await;
    };
    let Ok(mut changes) = manager
        .receive_signal_with_args("JobRemoved", &[(2, BACKGROUND_UNIT)])
        .await
    else {
        return std::future::pending().await;
    };
    let _ = manager.call::<_, _, ()>("Subscribe", &()).await;
    if changes.next().await.is_none() {
        std::future::pending::<()>().await;
    }
}

/// Wait for the next driver notification: now, or after the background service finishes.
pub async fn next_notice() -> Option<Notice> {
    if crate::desktop_session::mode() != crate::desktop_session::Mode::Installed
        || crate::desktop_session::remote()
    {
        return None;
    }
    let path = notice_path()?;
    loop {
        if let Some(status) = read().await.filter(|status| status.available) {
            let mut announced: Announced = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            if let Some(notice) = decide(&status, &mut announced) {
                enzui_core::atomic_state::save_atomic_raw(
                    &path,
                    &serde_json::to_vec(&announced).ok()?,
                )
                .ok()?;
                return Some(notice);
            }
        }
        wait_for_background().await;
    }
}

/// A representative status for the demo backend and screenshots. `ENZUI_DRIVERS_DEMO`
/// selects a scenario: `issues`, `building`, `none` or `unavailable`; the default shows
/// drivers on offer.
pub fn demo() -> Status {
    demo_scenario(std::env::var("ENZUI_DRIVERS_DEMO").as_deref().unwrap_or(""))
}

fn demo_driver(id: &str, package: &str, policy: Policy, licence: Licence, state: State) -> Driver {
    let installed = !matches!(state, State::Available);
    Driver {
        id: id.into(),
        package: package.into(),
        policy,
        licence,
        detected: true,
        version: installed.then(|| "0.1.0-1".into()),
        variant: Some("package".into()),
        state,
        kernels: Vec::new(),
        headers_needed: Vec::new(),
        dismissed: false,
        background: None,
        origin: installed.then(|| "hardware".into()),
        removable: installed,
        download_bytes: Some(4_200_000),
        installed_bytes: Some(15_100_000),
        uses_build_tools: false,
    }
}

fn kernel(pkgbase: &str, release: &str, state: KernelState) -> KernelBuild {
    KernelBuild {
        release: release.into(),
        pkgbase: pkgbase.into(),
        state,
        log: (state == KernelState::Failed)
            .then(|| "/var/lib/dkms/ipts/0.1.0/build/make.log".into()),
    }
}

fn demo_scenario(scenario: &str) -> Status {
    let free = Licence::Free;
    let linux = "7.3.8-arch1-1";
    let lts = "6.18.67-1-lts";
    let mut drivers = Vec::new();
    match scenario {
        "none" => {}
        "issues" | "building" => {
            let building = scenario == "building";
            let mut touch = demo_driver(
                "surface-touch",
                "enzimos-ipts-dkms",
                Policy::Automatic,
                free,
                if building { State::Building } else { State::BuildFailed },
            );
            touch.variant = Some("dkms".into());
            touch.kernels = vec![
                kernel("linux", linux, KernelState::Built),
                kernel(
                    "linux-lts",
                    lts,
                    if building { KernelState::Building } else { KernelState::Failed },
                ),
            ];
            let mut wifi = demo_driver(
                "broadcom-sta-wifi",
                "broadcom-wl-dkms",
                Policy::Offered,
                Licence::Proprietary,
                State::HeadersMissing,
            );
            wifi.origin = Some("user".into());
            wifi.variant = Some("dkms".into());
            wifi.headers_needed = vec!["linux-zen-headers".into()];
            wifi.kernels = vec![
                kernel("linux", linux, KernelState::Built),
                kernel("linux-zen", "7.3.8-zen1-1-zen", KernelState::HeadersMissing),
            ];
            let mut camera = demo_driver(
                "intel-ipu6-camera",
                "enzimos-driver-intel-camera",
                Policy::Automatic,
                free,
                State::Available,
            );
            camera.background = Some(if building {
                Background::Pending
            } else {
                Background::DeferredMetered
            });
            let mut fingerprint = demo_driver(
                "broadcom-cv3-fingerprint",
                "enzimos-driver-cv3-tod",
                Policy::Offered,
                Licence::Community,
                State::NotNeeded,
            );
            fingerprint.detected = false;
            fingerprint.origin = Some("user".into());
            let mut face = demo_driver(
                "face-unlock",
                "enzimos-face-unlock",
                Policy::Offered,
                Licence::Community,
                State::Available,
            );
            face.dismissed = true;
            drivers.extend([touch, wifi, camera, fingerprint, face]);
        }
        _ => {
            let mut touch = demo_driver(
                "surface-touch",
                "enzimos-ipts-dkms",
                Policy::Automatic,
                free,
                State::InUse,
            );
            touch.variant = Some("dkms".into());
            touch.kernels = vec![
                kernel("linux", linux, KernelState::Built),
                kernel("linux-lts", lts, KernelState::Built),
            ];
            let mut wifi = demo_driver(
                "broadcom-sta-wifi",
                "broadcom-wl-dkms",
                Policy::Offered,
                Licence::Proprietary,
                State::Available,
            );
            wifi.variant = Some("dkms".into());
            wifi.uses_build_tools = true;
            wifi.download_bytes = Some(1_724_000);
            wifi.installed_bytes = Some(7_959_000);
            let mut fingerprint = demo_driver(
                "broadcom-cv3-fingerprint",
                "enzimos-driver-cv3-tod",
                Policy::Offered,
                Licence::Community,
                State::Available,
            );
            fingerprint.download_bytes = Some(2_300_000);
            drivers.extend([
                demo_driver(
                    "intel-ipu6-camera",
                    "enzimos-driver-intel-camera",
                    Policy::Automatic,
                    free,
                    State::RestartNeeded,
                ),
                touch,
                wifi,
                fingerprint,
            ]);
        }
    }
    Status {
        available: scenario != "unavailable",
        restart_first: scenario == "restart",
        running_kernel: linux.into(),
        drivers,
        build_tools: Some(BuildTools {
            download_bytes: 186_000_000,
            installed_bytes: 812_000_000,
        }),
    }
}

/// The plan the demo backend shows for a change.
pub fn demo_plan(package: &str, change: Change) -> Planned {
    let names = match (package, change) {
        (_, Change::Headers) => vec!["linux-zen-headers"],
        ("broadcom-wl-dkms", Change::Install) => {
            vec!["broadcom-wl-dkms", "dkms", "gcc", "make", "linux-headers"]
        }
        _ => vec![package],
    };
    let rows = names
        .iter()
        .map(|name| serde_json::json!({"name": name, "version": "1.0-1"}))
        .collect::<Vec<_>>();
    Planned::demo(serde_json::json!({"ai_component_review": {field(change): rows}}))
}

/// The demo backend's state after a confirmed change.
pub fn demo_apply(status: &mut Status, package: &str, change: Change) {
    for driver in status.drivers.iter_mut().filter(|d| d.package == package) {
        match change {
            Change::Remove => {
                driver.version = None;
                driver.state = State::Available;
                driver.dismissed = true;
                driver.removable = false;
            }
            Change::Install | Change::Headers => {
                driver.version = Some("1.0-1".into());
                driver.state = State::RestartNeeded;
                driver.removable = true;
                driver.dismissed = false;
                driver.headers_needed.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifies_once_per_new_driver_and_once_per_automatic_restart() {
        let mut status = demo_scenario("");
        let mut announced = Announced::default();
        // The camera was installed in the background and waits for a restart.
        assert!(matches!(
            decide(&status, &mut announced),
            Some(Notice::Restart(ref driver)) if driver.id == "intel-ipu6-camera"
        ));
        // The drivers on offer follow in their own notification, naming the first.
        assert!(matches!(
            decide(&status, &mut announced),
            Some(Notice::Available(ref driver)) if driver.id == "broadcom-sta-wifi"
        ));
        assert_eq!(announced.offered, ["broadcom-wl-dkms", "enzimos-driver-cv3-tod"]);
        // Nothing new: no notification, even after the user dismissed the last one.
        assert_eq!(decide(&status, &mut announced), None);
        // A newly detected offered driver is announced.
        let mut face = status.drivers[3].clone();
        face.id = "face-unlock".into();
        face.package = "enzimos-face-unlock".into();
        status.drivers.push(face);
        assert!(matches!(
            decide(&status, &mut announced),
            Some(Notice::Available(ref driver)) if driver.id == "face-unlock"
        ));
    }

    #[test]
    fn automatic_drivers_notify_only_when_they_cannot_install_themselves() {
        let mut driver = demo_scenario("").drivers[0].clone();
        driver.version = None;
        driver.state = State::Available;
        driver.background = Some(Background::Pending);
        assert!(!driver.offer_worthy());
        driver.background = Some(Background::DeferredMetered);
        assert!(driver.offer_worthy());
        driver.dismissed = true;
        assert!(!driver.offer_worthy());
    }

    #[test]
    fn status_parses_the_backend_document() {
        let status: Status = serde_json::from_value(serde_json::json!({
            "schema": 1, "available": true, "running_kernel": "7.3.8-arch1-1",
            "kernels": [], "metered_limit_bytes": 26214400,
            "build_tools": {"packages": ["dkms"], "download_bytes": 1, "installed_bytes": 2},
            "drivers": [{
                "id": "surface-touch", "package": "enzimos-ipts-dkms", "devices": [],
                "policy": "automatic", "licence": "free", "detected": true,
                "version": "0.1.0-3", "installed_package": "enzimos-ipts-dkms",
                "variant": "dkms", "plan": null, "state": "build-failed",
                "kernels": [{"release": "6.18.67-1-lts", "pkgbase": "linux-lts",
                    "state": "failed", "log": "/var/lib/dkms/ipts/0.1.0/build/make.log"}],
                "headers_needed": [], "origin": "hardware", "dismissed": false,
                "background": null, "recommended": false, "removable": true
            }]
        }))
        .unwrap();
        let driver = &status.drivers[0];
        assert_eq!(driver.state, State::BuildFailed);
        assert_eq!(driver.attention().unwrap().pkgbase, "linux-lts");
    }
}
