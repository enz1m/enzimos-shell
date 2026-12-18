//! Optional package status and reviewed System1 changes for local inference.
use crate::{
    i18n::tr,
    system_settings::enzimos::{Backend, Planned, Refusal},
};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};

pub(crate) const HARDWARE_SETUP_UNIT: &str = "enzimos-ai-hardware-setup.service";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Status {
    pub available: bool,
    pub components: Vec<Component>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Component {
    pub package: String,
    pub unit: String,
    pub installed_mib: u32,
    pub detected: bool,
    pub version: Option<String>,
    pub removable: bool,
    #[serde(default)]
    pub automatic: Option<Automatic>,
    pub driver_ready: Option<bool>,
    #[serde(default)]
    pub dismissed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Automatic {
    Pending,
    Failed,
}

impl Component {
    pub fn title(&self) -> &'static str {
        tr(match self.unit.as_str() {
            "cpu" => "ai-component-intel-cpu",
            "gpu" => "ai-component-intel-gpu",
            "npu" => "ai-component-intel-npu",
            _ => "ai-processing-unit",
        })
    }

    /// The status line for a component that can be installed, with its size.
    pub fn available_detail(&self) -> String {
        crate::tr!("ai-component-available", "size" => self.installed_mib.to_string())
    }
}

pub async fn read() -> Option<Status> {
    let backend = Backend::connect().await?;
    let result = backend.query("ai-components").await.ok()?;
    (result["schema"] == 1)
        .then(|| serde_json::from_value(result).ok())
        .flatten()
}

fn refusal(error: &Refusal) -> String {
    if let Refusal::Code(code) = error {
        return match code.as_str() {
            "ai-update-required" => tr("ai-component-update-required").into(),
            "ai-component-unpublished" | "ai-component-repository-unavailable" => {
                tr("ai-component-repository-unavailable").into()
            }
            "ai-component-trust-refused" => tr("ai-component-trust-refused").into(),
            "ai-component-repair-required" => tr("ai-component-repair-required").into(),
            "job-plan-changed" => tr("ai-component-review-changed").into(),
            _ => error.message(),
        };
    }
    error.message()
}

/// Read the exact package changes for user review.
///
/// # Errors
/// Returns a localized message when System1 cannot prepare a plan.
pub async fn plan(package: String, install: bool) -> Result<Planned, String> {
    let backend = Backend::connect()
        .await
        .ok_or_else(|| tr("shell-the-enzimos-system-service-is-not-available").to_owned())?;
    let planned = backend.plan(
        44, "ai-component-change",
        Some(serde_json::json!({"package":package,"change":if install {"install"} else {"remove"}})),
    ).await.map_err(|error| refusal(&error))?;
    let field = if install { "packages" } else { "removals" };
    if package_details(&planned, field).is_none() {
        return Err(tr("ai-component-change-failed").into());
    }
    Ok(planned)
}

/// The number of packages a reviewed plan installs or removes.
pub fn package_count(planned: &Planned, field: &str) -> usize {
    planned.reply["ai_component_review"][field]
        .as_array()
        .map_or(0, Vec::len)
}

pub fn package_details(planned: &Planned, field: &str) -> Option<String> {
    let rows = planned.reply["ai_component_review"][field].as_array()?;
    if rows.is_empty() {
        return None;
    }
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

/// Run the reviewed plan after asking for administrator approval.
///
/// # Errors
/// Returns a localized message if approval or the transaction fails.
pub async fn change(planned: Planned, install: bool) -> Result<(), String> {
    let backend = Backend::connect()
        .await
        .ok_or_else(|| tr("shell-the-enzimos-system-service-is-not-available").to_owned())?;
    let result = backend
        .finish(&planned, Duration::from_secs(1100))
        .await
        .map_err(|error| refusal(&error))?;
    match result["status"].as_str() {
        Some("installed") if install => Ok(()),
        Some("removed") if !install => Ok(()),
        Some("changed") => Err(tr("ai-component-review-changed").into()),
        Some("repair-required") => Err(tr("ai-component-repair-required").into()),
        Some("trust-refused") => Err(tr("ai-component-trust-refused").into()),
        Some("unavailable") => Err(tr("ai-component-repository-unavailable").into()),
        Some("update-required") => Err(tr("ai-component-update-required").into()),
        Some("busy") => {
            Err(tr("shell-enzimos-is-busy-with-another-change-try-again-in-a-moment").into())
        }
        _ => Err(tr("ai-component-change-failed").into()),
    }
}

fn notice_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("enzimos/ai-components-notice.json"))
}

fn missing_for_notice(row: &Component) -> bool {
    row.detected
        && row.version.is_none()
        && row.automatic != Some(Automatic::Pending)
        && !row.dismissed
}

async fn status_after_setup() -> Option<Status> {
    use iced::futures::StreamExt as _;

    let Ok(system) = zbus::Connection::system().await else {
        return read().await.filter(|status| status.available);
    };
    let Ok(manager) = zbus::Proxy::new(
        &system,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await
    else {
        return read().await.filter(|status| status.available);
    };
    let changes = manager
        .receive_signal_with_args("JobRemoved", &[(2, HARDWARE_SETUP_UNIT)])
        .await;
    let subscribed = manager.call::<_, _, ()>("Subscribe", &()).await.is_ok();
    let status = read().await?;
    if subscribed
        && status
            .components
            .iter()
            .any(|row| row.version.is_none() && row.automatic == Some(Automatic::Pending))
        && let Ok(mut changes) = changes
    {
        tokio::time::timeout(Duration::from_secs(31 * 60), changes.next())
            .await
            .ok()??;
        return read().await.filter(|status| status.available);
    }
    status.available.then_some(status)
}

pub async fn notice() -> Option<Component> {
    if crate::desktop_session::mode() != crate::desktop_session::Mode::Installed
        || crate::desktop_session::remote()
    {
        return None;
    }
    let status = status_after_setup().await?;
    let path = notice_path()?;
    let mut missing: Vec<_> = status
        .components
        .into_iter()
        .filter(missing_for_notice)
        .collect();
    missing.sort_by_key(|row| match row.unit.as_str() {
        "gpu" => 0,
        "npu" => 1,
        _ => 2,
    });
    let packages: Vec<_> = missing.iter().map(|row| row.package.as_str()).collect();
    let previous: Vec<String> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if previous == packages {
        return None;
    }
    enzui_core::atomic_state::save_atomic_raw(&path, &serde_json::to_vec(&packages).ok()?).ok()?;
    missing
        .into_iter()
        .find(|row| !previous.contains(&row.package))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_first_boot_is_offered_but_pending_and_dismissed_rows_are_quiet() {
        let mut row = Component {
            package: "enzimos-openvino-npu".into(),
            unit: "npu".into(),
            installed_mib: 1,
            detected: true,
            version: None,
            removable: false,
            dismissed: false,
            automatic: Some(Automatic::Pending),
            driver_ready: Some(false),
        };
        assert!(!missing_for_notice(&row));
        row.automatic = Some(Automatic::Failed);
        assert!(missing_for_notice(&row));
        row.dismissed = true;
        assert!(!missing_for_notice(&row));
    }
}
