//! Optional package status and reviewed System1 changes for local inference.
use crate::{i18n::tr, system_settings::enzimos::Backend};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};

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
    pub automatic: bool,
    #[serde(default)]
    pub dismissed: bool,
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

    pub fn install_label(&self) -> String {
        crate::tr!("ai-component-install-size", "size" => self.installed_mib.to_string())
    }
}

pub async fn read() -> Option<Status> {
    let backend = Backend::connect().await?;
    let result = backend.query("ai-components").await.ok()?;
    (result["schema"] == 1)
        .then(|| serde_json::from_value(result).ok())
        .flatten()
}

/// Run an administrator-approved change through System1.
///
/// # Errors
///
/// Returns a localized message if approval or the transaction fails.
pub async fn change(package: String, install: bool) -> Result<(), String> {
    let backend = Backend::connect()
        .await
        .ok_or_else(|| tr("shell-the-enzimos-system-service-is-not-available").to_owned())?;
    let result = backend
        .run(
            44,
            "ai-component-change",
            Some(serde_json::json!({"package":package,"change":if install {"install"} else {"remove"}})),
            Duration::from_secs(1100),
        )
        .await
        .map_err(|error| error.message())?;
    match result["status"].as_str() {
        Some("installed") if install => Ok(()),
        Some("removed") if !install => Ok(()),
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
    Some(base.join("enzui/ai-components-notice.json"))
}

pub async fn notice() -> Option<Component> {
    if crate::desktop_session::mode() != crate::desktop_session::Mode::Installed
        || crate::desktop_session::remote()
    {
        return None;
    }
    let status = read().await.filter(|status| status.available)?;
    let path = notice_path()?;
    let mut missing: Vec<_> = status
        .components
        .into_iter()
        .filter(|row| row.detected && row.version.is_none() && !row.automatic && !row.dismissed)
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
