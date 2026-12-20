//! First-login launch policy and model download handoff.
//!
//! The completion record suppresses automatic launches even if its contents are unreadable.

use serde_json::json;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// The app id Welcome registers its window and desktop entry under.
pub const APP_ID: &str = "dev.enzim.Welcome";
/// The argument the autostart entry passes.
pub const FIRST_LOGIN_ARGUMENT: &str = "--first-login";
/// Completion record relative to the user's configuration directory.
pub const RECORD: &str = "enzimos/welcome.json";

/// How Welcome was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// From the session's autostart entry.
    FirstLogin,
    /// From the app list or a terminal.
    Manual,
}

impl Launch {
    #[must_use]
    pub fn from_args<I: IntoIterator<Item = String>>(args: I) -> Self {
        if args.into_iter().any(|arg| arg == FIRST_LOGIN_ARGUMENT) {
            Self::FirstLogin
        } else {
            Self::Manual
        }
    }
}

/// The session facts that decide a first-login launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    /// `ENZUI_DESKTOP_SESSION=installed`: a greetd login, not a preview.
    pub installed: bool,
    /// A remote-access desktop, which is not the account's first sitting.
    pub remote: bool,
}

impl Session {
    #[must_use]
    pub fn from_environment() -> Self {
        Self {
            installed: std::env::var("ENZUI_DESKTOP_SESSION").as_deref() == Ok("installed"),
            remote: std::env::var("ENZUI_REMOTE_SESSION").as_deref() == Ok("1"),
        }
    }
}

/// Whether Welcome shows its window. A manual launch always does; a
/// first-login launch only in a local installed session with no record.
#[must_use]
pub fn opens(launch: Launch, session: Session, completed: bool) -> bool {
    match launch {
        Launch::Manual => true,
        Launch::FirstLogin => session.installed && !session.remote && !completed,
    }
}

/// The completion record's path, or `None` without an absolute home.
#[must_use]
pub fn record_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".config"))
        })
        .map(|config| config.join(RECORD))
}

/// Whether Welcome finished or was skipped on this account.
#[must_use]
pub fn completed(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// What the account chose about AI when Welcome ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ai {
    Skipped,
    Configured,
    DownloadsPending,
}

/// Closing the wizard never revokes consent already saved before queueing.
pub fn local_choice(selected: Option<bool>, closing: bool, failed: bool) -> (Option<bool>, Ai) {
    match (selected, closing, failed) {
        (Some(true), true, true) => (None, Ai::DownloadsPending),
        (_, true, _) | (None, _, _) => (None, Ai::Skipped),
        (Some(true), false, _) => (Some(true), Ai::Configured),
        (Some(false), false, _) => (Some(false), Ai::Skipped),
    }
}

/// The completion record's contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub ai: Ai,
    /// Models Settings accepted for download.
    pub queued: Vec<String>,
}

impl Completion {
    fn to_json(&self) -> serde_json::Value {
        json!({
            "version": 1,
            "ai": match self.ai {
                Ai::Skipped => "skipped",
                Ai::Configured => "configured",
                Ai::DownloadsPending => "downloads-pending",
            },
            "queued": self.queued,
        })
    }
}

/// Writes the record atomically; writing it again replaces it.
///
/// # Errors
///
/// The folder or file cannot be created, written, synced or renamed.
pub fn record(path: &Path, completion: &Completion) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("the record has no folder"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let temporary = path.with_extension("json.new");
    let _ = std::fs::remove_file(&temporary);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(&temporary)?;
        let mut bytes = serde_json::to_vec_pretty(&completion.to_json())?;
        bytes.push(b'\n');
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)?;
        std::fs::File::open(parent)?.sync_all()
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Model ids Settings accepts on its command line: 1 to 64 of `a-z`, `0-9`,
/// `.`, `_` and `-`, starting with a letter or digit.
#[must_use]
pub fn model_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// The scales Welcome's slider stops at on a display running `mode`:
/// every supported scale from 100 % up, plus the current one.
#[must_use]
pub fn scale_stops(mode: crate::system_settings::display::Mode, current: f64) -> Vec<f64> {
    use crate::system_settings::display::{SCALES, supports_scale};
    SCALES
        .into_iter()
        .filter(|&scale| {
            (scale - current).abs() < 1e-6 || (scale >= 1.0 && supports_scale(mode, scale))
        })
        .collect()
}

/// The stop nearest `value`; the first for an empty list.
#[must_use]
pub fn nearest_stop(stops: &[f64], value: f64) -> usize {
    stops
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - value).abs().total_cmp(&(*b - value).abs()))
        .map_or(0, |(index, _)| index)
}

/// Welcome's frame width slider moves in steps of this many pixels.
pub const FRAME_WIDTH_STEP: u16 = 2;

/// A frame width slider position as a valid Frame width setting.
#[must_use]
pub fn frame_width(position: f32) -> u16 {
    let (min, max) = crate::settings::Metric::Frame.bounds();
    let step = f32::from(FRAME_WIDTH_STEP);
    let snapped = (position / step).round() * step;
    if snapped.is_nan() {
        return min;
    }
    (snapped.clamp(f32::from(min), f32::from(max))) as u16
}

/// The suggested on-device text model.
pub const DEFAULT_TEXT_MODEL: &str = "lfm3-vl-2b";

/// The model registry tool.
pub const MODELS_TOOL: &str = crate::local_ai::MODELS_TOOL;

/// The Settings executable beside this one, as installed or built.
#[must_use]
pub fn settings_program() -> PathBuf {
    std::env::var_os("ENZUI_SHELL_BIN_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_owned))
        })
        .unwrap_or_else(|| PathBuf::from("/usr/lib/enzimos-desktop/bin"))
        .join("enzimos-settings")
}

/// The Settings command that queues `ids` for download; `None` for an empty
/// or invalid list.
#[must_use]
pub fn queue_command(program: &Path, ids: &[String]) -> Option<std::process::Command> {
    if ids.is_empty() || ids.len() > 4 || !ids.iter().all(|id| model_id(id)) {
        return None;
    }
    let mut command = std::process::Command::new(program);
    command
        .arg("--queue-models")
        .args(ids)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    Some(command)
}

/// Asks Settings to download and then select `ids`. Success means Settings
/// accepted a durable job, which reports its progress in the bar.
///
/// # Errors
///
/// The list is invalid, Settings could not start, or it refused the job.
pub fn queue_models(program: &Path, ids: &[String]) -> Result<(), String> {
    let command = queue_command(program, ids).ok_or_else(|| "invalid model list".to_owned())?;
    queue(command)
}

/// Asks Settings to fetch the suggested model of every AI feature that has
/// none, as one job that reports its progress in the bar.
///
/// # Errors
///
/// Settings could not start, or it refused the job.
pub fn queue_recommended(program: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new(program);
    command
        .arg("--queue-recommended")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    queue(command)
}

/// Queues downloads and optionally makes those models the service defaults.
///
/// # Errors
/// Settings cannot accept the job.
pub fn queue_models_with_default(
    program: &Path,
    ids: &[String],
    make_default: bool,
) -> Result<(), String> {
    if make_default {
        return queue_models(program, ids);
    }
    let mut command = queue_command(program, ids).ok_or_else(|| "invalid model list".to_owned())?;
    command.arg("--keep-default");
    queue(command)
}

fn queue(mut command: std::process::Command) -> Result<(), String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&output.stderr);
    Err(reason
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("Settings refused the downloads")
        .trim()
        .trim_start_matches("enzimos-settings: ")
        .chars()
        .take(200)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: i32, height: i32) -> crate::system_settings::display::Mode {
        crate::system_settings::display::Mode {
            width,
            height,
            refresh_mhz: 60_000,
            preferred: true,
            custom: false,
        }
    }

    #[test]
    fn scale_stops_are_the_supported_scales_from_full_size() {
        assert_eq!(scale_stops(mode(1366, 768), 1.0), vec![1.0]);
        assert_eq!(
            scale_stops(mode(1920, 1080), 1.0),
            vec![1.0, 1.25, 1.5, 1.75, 2.0]
        );
        assert_eq!(
            scale_stops(mode(2256, 1504), 1.5),
            vec![1.0, 1.25, 1.5, 1.75, 2.0]
        );
        // A scale below 100 % in use stays reachable.
        assert_eq!(scale_stops(mode(1366, 768), 0.75), vec![0.75, 1.0]);
    }

    #[test]
    fn the_slider_snaps_to_the_nearest_stop() {
        let stops = [1.0, 1.25, 1.5, 1.75, 2.0];
        assert_eq!(nearest_stop(&stops, 1.5), 2);
        assert_eq!(nearest_stop(&stops, 1.6), 2);
        assert_eq!(nearest_stop(&stops, 1.7), 3);
        assert_eq!(nearest_stop(&stops, 9.0), 4);
        assert_eq!(nearest_stop(&[], 1.0), 0);
    }

    #[test]
    fn frame_width_snaps_to_steps_inside_the_setting_bounds() {
        let (min, max) = crate::settings::Metric::Frame.bounds();
        assert_eq!(frame_width(7.2), 8);
        assert_eq!(frame_width(8.9), 8);
        assert_eq!(frame_width(-3.0), min);
        assert_eq!(frame_width(100.0), max);
        assert_eq!(frame_width(f32::NAN), min);
        let mut metrics = crate::settings::Metrics::default();
        for position in 0..=30 {
            let width = frame_width(position as f32);
            assert_eq!(width % FRAME_WIDTH_STEP, 0);
            metrics
                .set(crate::settings::Metric::Frame, width)
                .expect("every slider value is a valid frame width");
        }
    }

    #[test]
    fn closing_after_a_queue_failure_keeps_the_saved_opt_in() {
        let (choice, ai) = local_choice(Some(true), true, true);
        assert_eq!(choice, None);
        let saved = Completion { ai, queued: vec![] }.to_json();
        assert_eq!(saved["ai"], "downloads-pending");
        assert_eq!(local_choice(None, false, false).0, None);
        assert_eq!(local_choice(Some(false), false, true).0, Some(false));
        assert_eq!(local_choice(Some(true), false, true).0, Some(true));
    }

    #[test]
    fn recording_is_atomic_private_and_repeatable() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(RECORD);
        assert!(!completed(&path));
        let skipped = Completion {
            ai: Ai::Skipped,
            queued: Vec::new(),
        };
        record(&path, &skipped).unwrap();
        assert!(completed(&path));
        let configured = Completion {
            ai: Ai::Configured,
            queued: vec!["lfm3-vl-2b".into()],
        };
        record(&path, &configured).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["ai"], "configured");
        assert_eq!(saved["queued"], json!(["lfm3-vl-2b"]));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
    }
}
