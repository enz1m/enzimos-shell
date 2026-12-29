//! Per-model status shared by Settings, Welcome and Assistant.

use crate::{i18n::tr, tr};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const STATUS: &str = "enzui-settings-model-download";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Phase {
    Queued,
    Downloading { done: u64, total: u64 },
    Verifying,
    Installed,
    Cancelled,
    Failed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reading {
    pub model: String,
    pub phase: Phase,
    pub worker: u32,
    pub start: u64,
    /// The models a batch fetches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
}

impl Reading {
    pub fn pending(&self) -> bool {
        matches!(
            self.phase,
            Phase::Queued | Phase::Downloading { .. } | Phase::Verifying
        )
    }

    /// Ended without its model.
    pub fn stopped(&self) -> bool {
        matches!(self.phase, Phase::Failed(_) | Phase::Cancelled)
    }

    pub fn fraction(&self) -> f32 {
        match self.phase {
            Phase::Downloading { done, total } if total > 0 => done as f32 / total as f32,
            Phase::Installed => 1.0,
            _ => 0.0,
        }
    }

    pub fn label(&self) -> String {
        match &self.phase {
            Phase::Downloading { total, .. } if *total > 0 => {
                tr!("shell-model-downloading-percent", "arg0" => format!("{:.0}", self.fraction() * 100.0))
            }
            Phase::Downloading { .. } => tr("shell-model-downloading").into(),
            Phase::Queued => tr("shell-model-download-queued").into(),
            Phase::Verifying => tr("shell-model-verifying").into(),
            Phase::Installed => tr("shell-model-installed").into(),
            Phase::Cancelled => tr("shell-cancelled").into(),
            Phase::Failed(error) => error.clone(),
        }
    }

    pub fn persist(&self) -> Option<()> {
        let file = status_path(&self.model)?;
        let mut staged = tempfile::NamedTempFile::new_in(file.parent()?).ok()?;
        serde_json::to_writer(staged.as_file_mut(), self).ok()?;
        staged.persist(file).ok()?;
        Some(())
    }
}

pub fn runtime_path() -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    runtime.is_absolute().then_some(runtime)
}

fn status_path(id: &str) -> Option<PathBuf> {
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_'))
    .then(|| runtime_path().map(|runtime| runtime.join(format!("{STATUS}-{id}.json"))))
    .flatten()
}

pub fn started(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

/// Every recorded model download.
pub fn readings() -> Vec<Reading> {
    let Some(dir) = runtime_path().and_then(|runtime| std::fs::read_dir(runtime).ok()) else {
        return Vec::new();
    };
    dir.filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let id = name
                .to_str()?
                .strip_prefix(STATUS)?
                .strip_prefix('-')?
                .strip_suffix(".json")?
                .to_owned();
            reading(&id)
        })
        .collect()
}

pub fn reading(id: &str) -> Option<Reading> {
    let path = status_path(id)?;
    if path.metadata().ok()?.len() > 4096 {
        return None;
    }
    let mut state: Reading = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if state.model != id {
        return None;
    }
    if state.pending() && started(state.worker) != Some(state.start) {
        state.phase = Phase::Failed(tr("shell-model-download-interrupted").into());
    }
    Some(state)
}
