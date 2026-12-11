//! Face unlock with an infrared camera (Howdy Next).
//!
//! The engine comes from the `enzimos-face-unlock` driver package. Its face models stay in a
//! root-owned store: the lock screen reaches them through Howdy's setuid helper, and Settings
//! changes them through a polkit-authorized helper that acts only for the calling account.
//! Fingerprint and face share one password receipt and one failure counter.

use crate::fingerprint::{PasswordPolicy, policy_byte, policy_request};
use crate::i18n::tr;
use iced::futures::SinkExt;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// The driver package that provides the engine.
pub const PACKAGE: &str = "enzimos-face-unlock";
/// The Additional drivers identifier of the package.
pub const DRIVER: &str = "face-unlock";
const ADMIN: &str = "/usr/lib/enzui/enzimos-face-unlock";
const CAMERA: &str = "/usr/lib/enzui/enzimos-face-camera";
const ENGINE: &str = "/usr/bin/howdy";
const MODULE: &str = "/usr/lib/security/pam_howdy.so";
const LOCK_SERVICE: &str = "/etc/pam.d/enzui-face";
const GREETER_SERVICE: &str = "/usr/lib/pam.d/enzui-greetd-face";
const FACES: &str = "/var/lib/enzimos-face-unlock/faces";
const CALL: Duration = Duration::from_secs(150);
/// One enrollment: the password prompt, the camera and the scan.
const ENROLL: Duration = Duration::from_secs(180);
/// The mean brightness (0-255) below which the camera is taken to be covered.
pub const DARK_LEVEL: u8 = 24;

/// Where face unlock may be used, from the root-owned opt-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    pub enabled: bool,
    pub lock: bool,
    pub greeter: bool,
}

impl Uses {
    fn from_digit(byte: Option<u8>) -> Self {
        let bits = byte.and_then(|b| b.checked_sub(b'0')).filter(|b| *b < 8);
        bits.map_or_else(Self::default, |bits| Self {
            enabled: bits & 1 != 0,
            lock: bits & 3 == 3,
            greeter: bits & 5 == 5,
        })
    }
}

/// The current account's face unlock opt-in.
#[must_use]
pub fn uses() -> Uses {
    Uses::from_digit(policy_byte(b'A', b""))
}

/// Whether the engine from the driver package is installed.
#[must_use]
pub fn engine_installed() -> bool {
    Path::new(ENGINE).is_file() && Path::new(MODULE).is_file()
}

/// Whether the lock screen can offer face unlock.
#[must_use]
pub fn lock_offered() -> bool {
    engine_installed() && Path::new(LOCK_SERVICE).is_file()
}

/// Whether the installed greeter can offer face sign-in.
#[must_use]
pub fn greeter_supported() -> bool {
    engine_installed() && Path::new(GREETER_SERVICE).is_file() && Path::new(ADMIN).is_file()
}

/// Whether the greeter may offer a face attempt for this account.
#[must_use]
pub fn greeter_ready(uid: u32) -> bool {
    policy_request(b'H', uid.to_string().as_bytes()) == PasswordPolicy::Ready
}

/// The infrared camera node, if this computer has one. Colour cameras never qualify.
pub async fn camera() -> Option<String> {
    let mut command = tokio::process::Command::new(CAMERA);
    command.arg("find").kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output())
        .await
        .ok()?
        .ok()?;
    let node = String::from_utf8(output.stdout).ok()?;
    let node = node.trim();
    (output.status.success() && node.starts_with("/dev/video")).then(|| node.to_owned())
}

/// One enrolled face.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub id: String,
    pub label: String,
    pub added: String,
}

/// Parses Howdy's plain list: `ID,DATE,LABEL` rows after an optional header.
#[must_use]
pub fn parse_faces(text: &str) -> Vec<Face> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, ',').map(str::trim);
            let id = fields.next()?;
            let added = fields.next().unwrap_or_default();
            let label = fields.next().unwrap_or_default();
            (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| Face {
                id: id.to_owned(),
                label: label.to_owned(),
                added: added.to_owned(),
            })
        })
        .take(64)
        .collect()
}

/// The current account's faces, as the helper last recorded them.
#[must_use]
pub fn faces() -> Vec<Face> {
    let uid = rustix::process::getuid().as_raw();
    std::fs::read_to_string(Path::new(FACES).join(uid.to_string()))
        .map(|text| parse_faces(&text))
        .unwrap_or_default()
}

async fn admin(args: &[&str], failure: &'static str) -> Result<(), String> {
    let mut command = tokio::process::Command::new("/usr/bin/pkexec");
    command.arg(ADMIN).args(args).kill_on_drop(true);
    match tokio::time::timeout(CALL, command.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        // pkexec reports a dismissed or refused authorization as 126 or 127.
        Ok(Ok(status)) if matches!(status.code(), Some(126 | 127)) => {
            Err(tr("shell-face-not-authorized").into())
        }
        _ => Err(tr(failure).into()),
    }
}

/// Turns face unlock on (always asks for the password) or off for the current account.
///
/// # Errors
/// Returns a user-facing error when authorization or saving fails.
pub async fn set_enabled(enabled: bool) -> Result<(), String> {
    admin(
        &[if enabled { "enable" } else { "disable" }],
        "shell-face-preference-failed",
    )
    .await
}

/// Where a face may unlock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Lock,
    Greeter,
}

/// Chooses whether a face unlocks the lock screen or signs in at the sign-in screen.
///
/// # Errors
/// Returns a user-facing error when authorization or saving fails.
pub async fn set_use(place: Use, on: bool) -> Result<(), String> {
    let place = match place {
        Use::Lock => "lock",
        Use::Greeter => "greeter",
    };
    admin(
        &["use", place, if on { "on" } else { "off" }],
        "shell-face-preference-failed",
    )
    .await
}

/// Removes one face, or every face when `id` is `None`.
///
/// # Errors
/// Returns a user-facing error when authorization or removal fails.
pub async fn remove(id: Option<String>) -> Result<(), String> {
    match id {
        Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => {
            admin(&["remove", &id], "shell-face-remove-failed").await
        }
        Some(_) => Err(tr("shell-face-remove-failed").into()),
        None => admin(&["clear"], "shell-face-remove-failed").await,
    }
}

/// Why adding a face stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The camera saw only dark frames: a closed shutter or a dark emitter.
    Dark,
    NoFace,
    SeveralFaces,
    NoCamera,
    NotAuthorized,
    Other,
}

impl Failure {
    #[must_use]
    pub fn message(self) -> &'static str {
        tr(match self {
            Self::Dark => "shell-face-camera-dark",
            Self::NoFace => "shell-face-no-face",
            Self::SeveralFaces => "shell-face-several-faces",
            Self::NoCamera => "shell-face-no-camera",
            Self::NotAuthorized => "shell-face-not-authorized",
            Self::Other => "shell-face-add-failed",
        })
    }
}

/// Progress of adding a face.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// The camera is scanning.
    Scanning,
    Done,
    Failed(Failure),
}

/// Reads one line of the helper's output while a face is being added.
#[must_use]
pub fn enroll_line(line: &str) -> Option<Progress> {
    let line = line.trim();
    if line.contains("look straight into the camera") {
        Some(Progress::Scanning)
    } else if line.contains("only black frames") || line.contains("sufficiently bright") {
        Some(Progress::Failed(Failure::Dark))
    } else if line.starts_with("No face detected") || line.starts_with("No usable frames") {
        Some(Progress::Failed(Failure::NoFace))
    } else if line.starts_with("Multiple faces detected") {
        Some(Progress::Failed(Failure::SeveralFaces))
    } else if line == "enzimos-face: no-camera" {
        Some(Progress::Failed(Failure::NoCamera))
    } else {
        None
    }
}

/// Adds a face for the current account through the authorized helper.
pub fn enroll() -> impl iced::futures::Stream<Item = Progress> {
    iced::stream::channel(
        8,
        async move |mut output: iced::futures::channel::mpsc::Sender<Progress>| {
            let outcome = tokio::time::timeout(ENROLL, enroll_into(&mut output))
                .await
                .unwrap_or(Progress::Failed(Failure::Other));
            let _ = output.send(outcome).await;
        },
    )
}

async fn enroll_into(output: &mut iced::futures::channel::mpsc::Sender<Progress>) -> Progress {
    let mut command = tokio::process::Command::new("/usr/bin/pkexec");
    command
        .args([ADMIN, "add"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let Ok(mut child) = command.spawn() else {
        return Progress::Failed(Failure::Other);
    };
    let mut failure = None;
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            match enroll_line(&line) {
                Some(Progress::Failed(reason)) => failure = failure.or(Some(reason)),
                Some(progress) => {
                    let _ = output.send(progress).await;
                }
                None => {}
            }
        }
    }
    match child.wait().await {
        Ok(status) if status.success() => Progress::Done,
        Ok(status) if matches!(status.code(), Some(126 | 127)) => {
            Progress::Failed(Failure::NotAuthorized)
        }
        Ok(status) if status.code() == Some(3) => Progress::Failed(Failure::NoCamera),
        _ => Progress::Failed(failure.unwrap_or(Failure::Other)),
    }
}

/// One preview frame: 8-bit infrared intensities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Frame {
    /// Mean intensity, 0-255.
    #[must_use]
    pub fn level(&self) -> u8 {
        if self.pixels.is_empty() {
            return 0;
        }
        let sum: u64 = self.pixels.iter().map(|p| u64::from(*p)).sum();
        u8::try_from(sum / self.pixels.len() as u64).unwrap_or(u8::MAX)
    }

    /// Grey pixels as RGBA, for an image handle.
    #[must_use]
    pub fn rgba(&self) -> Vec<u8> {
        self.pixels.iter().flat_map(|p| [*p, *p, *p, 255]).collect()
    }
}

/// Reads the preview header: `WIDTH HEIGHT`.
#[must_use]
pub fn preview_size(header: &str) -> Option<(u32, u32)> {
    let mut parts = header.split_whitespace();
    let width = parts.next()?.parse::<u32>().ok()?;
    let height = parts.next()?.parse::<u32>().ok()?;
    (parts.next().is_none() && (1..=1024).contains(&width) && (1..=1024).contains(&height))
        .then_some((width, height))
}

/// A live infrared preview from the camera, as the current user. Ends when the camera stops
/// or is busy (for example while a face is being added).
pub fn preview(device: String) -> impl iced::futures::Stream<Item = Option<Frame>> {
    iced::stream::channel(
        2,
        async move |mut output: iced::futures::channel::mpsc::Sender<Option<Frame>>| {
            let mut command = tokio::process::Command::new(CAMERA);
            command
                .args(["preview", &device])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            if let Ok(mut child) = command.spawn()
                && let Some(stdout) = child.stdout.take()
            {
                let mut reader = BufReader::new(stdout);
                let mut header = String::new();
                let size = tokio::time::timeout(
                    Duration::from_secs(5),
                    reader.read_line(&mut header),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|_| preview_size(&header));
                if let Some((width, height)) = size {
                    let mut pixels = vec![0; (width * height) as usize];
                    while let Ok(Ok(_)) =
                        tokio::time::timeout(Duration::from_secs(3), reader.read_exact(&mut pixels))
                            .await
                    {
                        let frame = Frame {
                            width,
                            height,
                            pixels: pixels.clone(),
                        };
                        if output.send(Some(frame)).await.is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = output.send(None).await;
        },
    )
}

/// Settings' demonstration data.
#[must_use]
pub fn demo_faces() -> Vec<Face> {
    vec![Face {
        id: "1".into(),
        label: "Face 1".into(),
        added: "2026-12-11 21:40:12".into(),
    }]
}

/// A synthetic infrared frame for demonstrations: a lit oval on a dark field.
#[must_use]
pub fn demo_frame(dark: bool) -> Frame {
    let (width, height) = (160_u32, 90_u32);
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| {
            if dark {
                return 12;
            }
            let dx = (x as f32 - 80.0) / 26.0;
            let dy = (y as f32 - 44.0) / 34.0;
            let d = dx * dx + dy * dy;
            if d < 1.0 {
                (200.0 - 90.0 * d) as u8
            } else {
                (40.0 + 20.0 * (y as f32 / 90.0)) as u8
            }
        })
        .collect();
    Frame {
        width,
        height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_come_from_the_policy_digit() {
        assert_eq!(Uses::from_digit(None), Uses::default());
        assert_eq!(Uses::from_digit(Some(b'0')), Uses::default());
        assert_eq!(
            Uses::from_digit(Some(b'1')),
            Uses {
                enabled: true,
                lock: false,
                greeter: false
            }
        );
        assert_eq!(
            Uses::from_digit(Some(b'7')),
            Uses {
                enabled: true,
                lock: true,
                greeter: true
            }
        );
        // A use without the opt-in itself never counts.
        assert_eq!(Uses::from_digit(Some(b'6')), Uses::default());
        assert_eq!(Uses::from_digit(Some(b'9')), Uses::default());
    }

    #[test]
    fn plain_lists_become_faces() {
        let faces = parse_faces("id,date,label\n1,2026-12-11 21:40:12,Face 1\n2,2026-12-12 08:00:00,Face, two\n");
        assert_eq!(faces.len(), 2);
        assert_eq!(faces[0].id, "1");
        assert_eq!(faces[1].label, "Face, two");
        assert!(parse_faces("No face model known for the user\n").is_empty());
    }

    #[test]
    fn enrollment_output_becomes_progress() {
        assert_eq!(
            enroll_line("Please look straight into the camera"),
            Some(Progress::Scanning)
        );
        assert_eq!(
            enroll_line("Camera returned only black frames; check the IR emitter"),
            Some(Progress::Failed(Failure::Dark))
        );
        assert_eq!(
            enroll_line("No face detected, aborting"),
            Some(Progress::Failed(Failure::NoFace))
        );
        assert_eq!(
            enroll_line("Multiple faces detected, aborting"),
            Some(Progress::Failed(Failure::SeveralFaces))
        );
        assert_eq!(
            enroll_line("enzimos-face: no-camera"),
            Some(Progress::Failed(Failure::NoCamera))
        );
        assert_eq!(enroll_line("Scan complete"), None);
    }

    #[test]
    fn preview_frames_report_their_level() {
        assert_eq!(preview_size("160 90\n"), Some((160, 90)));
        assert_eq!(preview_size("160 90 1\n"), None);
        assert_eq!(preview_size("0 90\n"), None);
        assert!(demo_frame(true).level() < DARK_LEVEL);
        assert!(demo_frame(false).level() >= DARK_LEVEL);
        assert_eq!(demo_frame(false).rgba().len(), 160 * 90 * 4);
    }
}
