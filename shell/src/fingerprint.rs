//! Reads, enrolls, and deletes fingerprints through fprintd.
//!
//! fprintd retains the prints and uses polkit to authorize enrollment.

use enzimos_shell::i18n::tr;
use iced::futures::{SinkExt, StreamExt};
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zbus::zvariant::OwnedObjectPath;

const SERVICE: &str = "net.reactivated.Fprint";
const MANAGER: &str = "/net/reactivated/Fprint/Manager";
const MANAGER_INTERFACE: &str = "net.reactivated.Fprint.Manager";
const DEVICE: &str = "net.reactivated.Fprint.Device";
const CALL: Duration = Duration::from_secs(150);
/// An enrollment waits this long for each touch.
const TOUCH: Duration = Duration::from_secs(60);
const IO: Duration = Duration::from_secs(5);
const STARTUP_HELPER: &str = "/usr/lib/enzimos-desktop/enzimos-fingerprint-sign-in";
const POLICY_SOCKET: &str = "/run/enzimos-fingerprint/control";
const KEYRING_HELPER: &str = "/usr/lib/enzimos-native/enzimos-keyring-unlock";
const KEYRING_SETTINGS: &str = "/usr/lib/enzimos-desktop/enzimos-keyring-preference";

/// The current account's password or fingerprint lockout state.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PasswordPolicy {
    NeedsPassword,
    Ready,
    LockedOut,
}

/// Sends one request to the root policy service and returns its one-byte reply.
pub(crate) fn policy_byte(verb: u8, data: &[u8]) -> Option<u8> {
    let request = || {
        use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
        let socket = rustix::net::socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )
        .ok()?;
        rustix::net::connect(&socket, &SocketAddrUnix::new(POLICY_SOCKET).ok()?).ok()?;
        if !rustix::net::sockopt::socket_peercred(&socket)
            .ok()?
            .uid
            .is_root()
        {
            return None;
        }
        let mut stream = UnixStream::from(socket);
        stream.set_nonblocking(false).ok()?;
        let limit = Some(Duration::from_millis(
            if matches!(verb, b'Y' | b'Q' | b'D') {
                5500
            } else {
                500
            },
        ));
        stream.set_read_timeout(limit).ok()?;
        stream.set_write_timeout(limit).ok()?;
        stream.write_all(&[verb]).ok()?;
        stream.write_all(data).ok()?;
        stream.shutdown(Shutdown::Write).ok()?;
        let mut reply = [0];
        stream.read_exact(&mut reply).ok()?;
        Some(reply[0])
    };
    request()
}

pub(crate) fn policy_request(verb: u8, data: &[u8]) -> PasswordPolicy {
    match policy_byte(verb, data) {
        Some(b'1') => PasswordPolicy::Ready,
        Some(b'2') => PasswordPolicy::LockedOut,
        _ => PasswordPolicy::NeedsPassword,
    }
}

/// The account's answer about administrator prompts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Approval {
    #[default]
    Unavailable,
    Ask,
    Enabled,
    Disabled,
}

pub(crate) fn approval_supported() -> bool {
    std::fs::read_to_string("/etc/pam.d/polkit-1").is_ok_and(|policy| {
        policy
            .lines()
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .is_some_and(|line| line.ends_with("/pam_enzimos_admin.so gate"))
    }) && Path::new("/usr/lib/enzimos-desktop/pam_enzimos_admin.so").is_file()
}

/// Read the root-owned decision, including a previous refusal.
pub async fn approval() -> Approval {
    tokio::task::spawn_blocking(|| {
        if !approval_supported() {
            return Approval::Unavailable;
        }
        match policy_byte(b'Q', b"") {
            Some(b'0') => Approval::Ask,
            Some(b'1') => Approval::Enabled,
            Some(b'2') => Approval::Disabled,
            _ => Approval::Unavailable,
        }
    })
    .await
    .unwrap_or_default()
}

/// Whether the account opted in, read without asking the reader.
pub(crate) async fn approval_chosen() -> bool {
    tokio::task::spawn_blocking(|| approval_supported() && policy_byte(b'R', b"") == Some(b'1'))
        .await
        .unwrap_or(false)
}

/// Only a successful password check can enable fingerprint approval.
///
/// # Errors
/// A sentence when the password is wrong or the choice could not be saved.
pub async fn set_approval(password: Option<enzui_core::form::SecretText>) -> Result<(), String> {
    let reply = tokio::task::spawn_blocking(move || match password {
        Some(text) => policy_byte(b'Y', text.expose_secret().as_bytes()),
        None => policy_byte(b'N', b""),
    })
    .await
    .ok()
    .flatten();
    match reply {
        Some(b'1') => Ok(()),
        Some(b'2') => Err(tr("shell-that-password-is-not-correct-try-again").into()),
        _ => Err(tr("shell-fingerprint-preference-failed").into()),
    }
}

/// Whether the installed desktop can change greeter fingerprint policy.
#[must_use]
pub fn startup_supported() -> bool {
    Path::new(STARTUP_HELPER).is_file()
        && Path::new("/usr/lib/pam.d/enzimos-greeter-fingerprint").is_file()
        && Path::new(POLICY_SOCKET).exists()
        && Path::new("/usr/bin/pkexec").is_file()
}

/// Whether the greeter may offer a fingerprint attempt for this account.
#[must_use]
pub fn startup_for(uid: u32) -> bool {
    policy_request(b'G', uid.to_string().as_bytes()) == PasswordPolicy::Ready
}

/// Whether the current account has a valid fingerprint sign-in opt-in.
pub async fn startup_enabled() -> bool {
    tokio::task::spawn_blocking(|| policy_request(b'O', b"") == PasswordPolicy::Ready)
        .await
        .unwrap_or(false)
}

/// Reads the lock's password and fingerprint failure policy.
#[must_use]
pub fn password_policy() -> PasswordPolicy {
    policy_request(b'S', b"")
}

/// Records a mismatch for the current UID and returns its updated policy.
#[must_use]
pub fn record_mismatch() -> PasswordPolicy {
    policy_request(b'F', b"")
}

/// Asks the policy service to validate a password and refresh the receipt.
pub fn record_password(password: &str) {
    if !password.is_empty() && password.len() <= 1024 {
        let _ = policy_request(b'P', password.as_bytes());
    }
}

/// Request password authorization to change the current account's sign-in policy.
///
/// # Errors
/// Returns a user-facing error when authorization or saving fails.
pub async fn set_startup_enabled(enabled: bool) -> Result<(), String> {
    let mut command = tokio::process::Command::new("/usr/bin/pkexec");
    command
        .arg(STARTUP_HELPER)
        .arg(if enabled { "on" } else { "off" })
        .kill_on_drop(true);
    match tokio::time::timeout(CALL, command.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        _ => Err(tr("shell-fingerprint-preference-failed").into()),
    }
}

/// Automatic keyring unlock capability and readiness.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct KeyringStatus {
    /// A compatible TPM backend and keyring daemon are present.
    pub supported: bool,
    /// The account authorized automatic keyring unlock.
    pub enabled: bool,
    /// The account has a stored keyring credential.
    pub sealed: bool,
    /// The backend selected by the system policy.
    #[serde(default)]
    pub backend: String,
}

/// Read the current account's automatic keyring unlock state.
pub async fn keyring_status() -> KeyringStatus {
    let uid = rustix::process::getuid().as_raw();
    let mut command = tokio::process::Command::new(KEYRING_HELPER);
    command
        .args(["status", "--uid", &uid.to_string()])
        .kill_on_drop(true);
    match tokio::time::timeout(IO, command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            serde_json::from_slice(&output.stdout).unwrap_or_default()
        }
        _ => KeyringStatus::default(),
    }
}

/// Request password authorization to change automatic keyring unlock.
///
/// # Errors
/// Returns a user-facing error when authorization or saving fails.
pub async fn set_keyring_unlock_enabled(enabled: bool) -> Result<(), String> {
    let mut command = tokio::process::Command::new("/usr/bin/pkexec");
    command
        .arg(KEYRING_SETTINGS)
        .arg(if enabled { "on" } else { "off" })
        .kill_on_drop(true);
    match tokio::time::timeout(CALL, command.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        _ => Err(tr("shell-fingerprint-keyring-preference-failed").into()),
    }
}

fn lock_preference() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".config"))
        })
        .map(|path| path.join("enzimos-shell/fingerprint-lock"))
}

/// Whether enrolled prints may unlock the current session.
#[must_use]
pub fn unlock_enabled() -> bool {
    lock_preference().is_some_and(|path| match std::fs::read(path) {
        Ok(bytes) => bytes == b"on\n",
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    })
}

/// Save the lock screen preference for the current user.
///
/// # Errors
/// Returns an error when the setting cannot be saved.
pub fn set_unlock_enabled(enabled: bool) -> std::io::Result<()> {
    let path =
        lock_preference().ok_or_else(|| std::io::Error::other("no configuration directory"))?;
    let contents: &[u8] = if enabled { b"on\n" } else { b"off\n" };
    enzui_core::atomic_state::save_atomic_raw(&path, contents)
}

/// fprintd's finger names, in the order they are offered.
pub const FINGERS: [&str; 10] = [
    "right-index-finger",
    "left-index-finger",
    "right-thumb",
    "left-thumb",
    "right-middle-finger",
    "left-middle-finger",
    "right-ring-finger",
    "left-ring-finger",
    "right-little-finger",
    "left-little-finger",
];

#[must_use]
pub fn finger_label(finger: &str) -> &'static str {
    match finger {
        "right-index-finger" => tr("shell-finger-right-index"),
        "left-index-finger" => tr("shell-finger-left-index"),
        "right-thumb" => tr("shell-finger-right-thumb"),
        "left-thumb" => tr("shell-finger-left-thumb"),
        "right-middle-finger" => tr("shell-finger-right-middle"),
        "left-middle-finger" => tr("shell-finger-left-middle"),
        "right-ring-finger" => tr("shell-finger-right-ring"),
        "left-ring-finger" => tr("shell-finger-left-ring"),
        "right-little-finger" => tr("shell-finger-right-little"),
        "left-little-finger" => tr("shell-finger-left-little"),
        _ => tr("shell-finger-other"),
    }
}

/// The reader and this user's prints.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overview {
    /// A reader is connected (`None`: fprintd is not installed).
    pub reader: Option<String>,
    pub enrolled: Vec<String>,
    /// The reader is swiped rather than touched.
    pub swipe: bool,
}

/// Progress of an enrollment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Started: the reader wants this many touches.
    Started(i32),
    /// A touch was accepted.
    Stage,
    /// A touch needs repeating, with the reason.
    Retry(Retry),
    /// The finger is saved; the reader is still being released.
    Done,
    /// The reader is free again after `Done`.
    Released,
    Failed(String),
}

async fn device(system: &zbus::Connection) -> Result<Option<OwnedObjectPath>, String> {
    let manager = zbus::Proxy::new(system, SERVICE, MANAGER, MANAGER_INTERFACE)
        .await
        .map_err(|_| tr("shell-fingerprint-service-unavailable").to_owned())?;
    match tokio::time::timeout(
        Duration::from_secs(10),
        manager.call::<_, _, OwnedObjectPath>("GetDefaultDevice", &()),
    )
    .await
    {
        Err(_) => Err(tr("shell-fingerprint-service-did-not-answer").into()),
        Ok(Ok(path)) => Ok(Some(path)),
        Ok(Err(zbus::Error::MethodError(name, _, _)))
            if name.as_str().ends_with("NoSuchDevice") =>
        {
            Ok(None)
        }
        Ok(Err(zbus::Error::MethodError(name, _, _)))
            if name.as_str().contains("ServiceUnknown") =>
        {
            Err(String::new())
        }
        Ok(Err(_)) => Err(tr("shell-fingerprint-service-did-not-answer").into()),
    }
}

/// Whether any attached reader has an enrollment for the current user.
pub async fn has_enrolled() -> bool {
    let query = async {
        let system = zbus::Connection::system().await.ok()?;
        let manager = zbus::Proxy::new(&system, SERVICE, MANAGER, MANAGER_INTERFACE)
            .await
            .ok()?;
        let devices: Vec<OwnedObjectPath> = manager.call("GetDevices", &()).await.ok()?;
        let mut queries: iced::futures::stream::FuturesUnordered<_> = devices
            .into_iter()
            .map(|path| async {
                let proxy = zbus::Proxy::new(&system, SERVICE, path, DEVICE).await?;
                proxy
                    .call::<_, _, Vec<String>>("ListEnrolledFingers", &("",))
                    .await
            })
            .collect();
        while let Some(result) = queries.next().await {
            if result.is_ok_and(|prints| !prints.is_empty()) {
                return Some(());
            }
        }
        None
    };
    matches!(tokio::time::timeout(IO, query).await, Ok(Some(())))
}

fn explain(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(name, _, _) => {
            let name = name.as_str();
            if name.ends_with("PermissionDenied") || name.contains("AccessDenied") {
                tr("shell-fingerprint-not-allowed").into()
            } else if name.ends_with("AlreadyInUse") || name.ends_with("ClaimDevice") {
                tr("shell-fingerprint-reader-busy").into()
            } else if name.ends_with("PrintsNotDeleted") {
                tr("shell-fingerprint-not-deleted").into()
            } else {
                tr("shell-fingerprint-reader-failed").into()
            }
        }
        _ => tr("shell-fingerprint-reader-failed").into(),
    }
}

/// The reader and this user's enrolled fingers.
///
/// # Errors
/// A sentence when fprintd does not answer; an empty sentence when it is not installed.
pub async fn read() -> Result<Overview, String> {
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus").to_owned())?;
    let path = match device(&system).await {
        Err(error) if error.is_empty() => return Ok(Overview::default()),
        Err(error) => return Err(error),
        Ok(None) => {
            return Ok(Overview {
                reader: None,
                enrolled: Vec::new(),
                swipe: false,
            });
        }
        Ok(Some(path)) => path,
    };
    let proxy = zbus::Proxy::new(&system, SERVICE, path, DEVICE)
        .await
        .map_err(|e| explain(&e))?;
    let (name, scan): (String, String) = tokio::time::timeout(IO, async {
        tokio::join!(proxy.get_property("name"), proxy.get_property("scan-type"))
    })
    .await
    .map(|(name, scan)| (name.unwrap_or_default(), scan.unwrap_or_default()))
    .unwrap_or_default();
    let enrolled: Vec<String> = match tokio::time::timeout(
        Duration::from_secs(10),
        proxy.call("ListEnrolledFingers", &("",)),
    )
    .await
    {
        Ok(Ok(list)) => list,
        Ok(Err(zbus::Error::MethodError(n, _, _))) if n.as_str().ends_with("NoEnrolledPrints") => {
            Vec::new()
        }
        Ok(Err(error)) => return Err(explain(&error)),
        Err(_) => return Err(tr("shell-fingerprint-service-did-not-answer").into()),
    };
    let enrolled = enrolled
        .into_iter()
        .filter(|f| FINGERS.contains(&f.as_str()))
        .collect();
    Ok(Overview {
        reader: Some(if name.is_empty() {
            tr("shell-fingerprint-reader").into()
        } else {
            name
        }),
        enrolled,
        swipe: scan == "swipe",
    })
}

async fn claimed(system: &zbus::Connection) -> Result<zbus::Proxy<'static>, String> {
    let path = device(system)
        .await?
        .ok_or_else(|| tr("shell-fingerprint-no-reader").to_owned())?;
    let proxy = zbus::Proxy::new_owned(system.clone(), SERVICE, path, DEVICE)
        .await
        .map_err(|e| explain(&e))?;
    tokio::time::timeout(
        CALL,
        proxy.call_with_flags::<_, _, ()>(
            "Claim",
            zbus::proxy::MethodFlags::AllowInteractiveAuth.into(),
            &("",),
        ),
    )
    .await
    .map_err(|_| tr("shell-fingerprint-service-did-not-answer").to_owned())?
    .map_err(|e| explain(&e))?;
    Ok(proxy)
}

/// Forget one finger, or every finger with `None`.
///
/// # Errors
/// A sentence when fprintd or polkit refused.
pub async fn delete(finger: Option<&str>) -> Result<(), String> {
    if finger.is_some_and(|f| !FINGERS.contains(&f)) {
        return Err(tr("shell-fingerprint-reader-failed").into());
    }
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus").to_owned())?;
    let proxy = claimed(&system).await?;
    let flags = zbus::proxy::MethodFlags::AllowInteractiveAuth.into();
    let result = match finger {
        Some(finger) => {
            tokio::time::timeout(
                CALL,
                proxy.call_with_flags::<_, _, ()>("DeleteEnrolledFinger", flags, &(finger,)),
            )
            .await
        }
        None => {
            tokio::time::timeout(
                CALL,
                proxy.call_with_flags::<_, _, ()>("DeleteEnrolledFingers2", flags, &()),
            )
            .await
        }
    };
    let _ = tokio::time::timeout(IO, proxy.call::<_, _, ()>("Release", &())).await;
    result
        .map_err(|_| tr("shell-fingerprint-service-did-not-answer").to_owned())?
        .map(|_| ())
        .map_err(|e| explain(&e))
}

/// Why the reader asks for a scan again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    Unclear,
    TooShort,
    TooFast,
    NotCentered,
    Lift,
}

impl Retry {
    fn from_result(result: &str) -> Option<Self> {
        Some(match result.strip_prefix("enroll-")? {
            "retry-scan" => Self::Unclear,
            "swipe-too-short" => Self::TooShort,
            "too-fast" => Self::TooFast,
            "finger-not-centered" => Self::NotCentered,
            "remove-and-retry" => Self::Lift,
            _ => return None,
        })
    }

    /// Guidance for the next scan, worded for a touch or a swipe reader.
    #[must_use]
    pub fn hint(self, swipe: bool) -> &'static str {
        tr(match (self, swipe) {
            (Self::Unclear, false) => "shell-fingerprint-retry-scan",
            (Self::Unclear, true) => "shell-fingerprint-retry-swipe",
            (Self::TooShort, _) => "shell-fingerprint-swipe-too-short",
            (Self::TooFast, false) => "shell-fingerprint-too-fast",
            (Self::TooFast, true) => "shell-fingerprint-too-fast-swipe",
            (Self::NotCentered, false) => "shell-fingerprint-not-centered",
            (Self::NotCentered, true) => "shell-fingerprint-not-centered-swipe",
            (Self::Lift, false) => "shell-fingerprint-remove-and-retry",
            (Self::Lift, true) => "shell-fingerprint-remove-and-retry-swipe",
        })
    }
}

fn failure(result: &str) -> String {
    match result {
        "enroll-data-full" => tr("shell-fingerprint-reader-full").into(),
        "enroll-duplicate" => tr("shell-fingerprint-duplicate").into(),
        "enroll-disconnected" => tr("shell-fingerprint-disconnected").into(),
        _ => tr("shell-fingerprint-enroll-failed").into(),
    }
}

/// Enroll `finger`: a stream of progress ending with `Done` or `Failed`.
pub fn enroll(finger: String) -> impl iced::futures::Stream<Item = Progress> {
    iced::stream::channel(
        16,
        async move |mut output: iced::futures::channel::mpsc::Sender<Progress>| {
            let result = enroll_into(&finger, &mut output).await;
            let _ = output
                .send(match result {
                    Ok(()) => Progress::Released,
                    Err(error) => Progress::Failed(error),
                })
                .await;
        },
    )
}

async fn enroll_into(
    finger: &str,
    output: &mut iced::futures::channel::mpsc::Sender<Progress>,
) -> Result<(), String> {
    if !FINGERS.contains(&finger) {
        return Err(tr("shell-fingerprint-reader-failed").into());
    }
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus").to_owned())?;
    let proxy = claimed(&system).await?;
    let owner = proxy
        .receive_owner_changed()
        .await
        .map_err(|e| explain(&e))?;
    iced::futures::pin_mut!(owner);
    let outcome = async {
        let stages: i32 = tokio::time::timeout(IO, proxy.get_property("num-enroll-stages"))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(-1);
        let mut status = proxy
            .receive_signal("EnrollStatus")
            .await
            .map_err(|e| explain(&e))?;
        tokio::time::timeout(
            CALL,
            proxy.call_with_flags::<_, _, ()>(
                "EnrollStart",
                zbus::proxy::MethodFlags::AllowInteractiveAuth.into(),
                &(finger,),
            ),
        )
        .await
        .map_err(|_| tr("shell-fingerprint-service-did-not-answer").to_owned())?
        .map_err(|e| explain(&e))?;
        let _ = output.send(Progress::Started(stages)).await;
        loop {
            let message = tokio::select! {
                _ = owner.next() => return Err(tr("shell-fingerprint-disconnected").into()),
                message = tokio::time::timeout(TOUCH, status.next()) => {
                    match message {
                        Ok(Some(message)) => message,
                        Ok(None) => return Err(tr("shell-fingerprint-disconnected").into()),
                        Err(_) => return Err(tr("shell-fingerprint-timed-out").into()),
                    }
                }
            };
            let Ok((result, done)) = message.body().deserialize::<(String, bool)>() else {
                continue;
            };
            match result.as_str() {
                "enroll-completed" => {
                    let _ = output.send(Progress::Done).await;
                    return Ok(());
                }
                "enroll-stage-passed" => {
                    let _ = output.send(Progress::Stage).await;
                }
                other => {
                    if let Some(reason) = Retry::from_result(other) {
                        let _ = output.send(Progress::Retry(reason)).await;
                    } else if done {
                        return Err(failure(other));
                    }
                }
            }
            if done {
                return Err(failure(&result));
            }
        }
    }
    .await;
    let _ = tokio::time::timeout(IO, proxy.call::<_, _, ()>("EnrollStop", &())).await;
    let _ = tokio::time::timeout(IO, proxy.call::<_, _, ()>("Release", &())).await;
    outcome
}

/// Sample data for the Settings preview.
#[must_use]
pub fn demo() -> Overview {
    Overview {
        reader: Some("Synaptics Sensors".into()),
        enrolled: vec!["right-index-finger".into()],
        swipe: false,
    }
}

/// What a pam_fprintd message says, read from its untranslated text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scan {
    /// The reader is waiting for a finger.
    Prompt,
    Retry,
    NoMatch,
    TimedOut,
}

/// Map the C-locale messages from pam_fprintd to localized instructions.
pub fn guidance(message: &str) -> (Scan, String) {
    let swipe = message.contains("wip");
    let retry = |retry: Retry| (Scan::Retry, retry.hint(swipe).to_owned());
    match message {
        "Failed to match fingerprint" => (Scan::NoMatch, tr("shell-fingerprint-try-again").into()),
        "Verification timed out" => (
            Scan::TimedOut,
            tr("shell-fingerprint-timed-out-sign-in").into(),
        ),
        "Place your finger on the reader again" | "Swipe your finger again" => {
            retry(Retry::Unclear)
        }
        "Swipe was too short, try again" => retry(Retry::TooShort),
        "Swipe was too fast, try again" | "Finger scan was too fast, try again" => {
            retry(Retry::TooFast)
        }
        m if m.starts_with("Your finger was not centered") => retry(Retry::NotCentered),
        m if m.starts_with("Remove your finger") => retry(Retry::Lift),
        _ => (
            Scan::Prompt,
            tr(if swipe {
                "shell-fingerprint-lock-swipe"
            } else {
                "shell-fingerprint-lock-touch"
            })
            .into(),
        ),
    }
}

pub async fn claim_offer() -> bool {
    tokio::task::spawn_blocking(|| policy_byte(b'D', b""))
        .await
        .ok()
        .flatten()
        == Some(b'1')
}

pub const OFFER_ARGUMENT: &str = "--offer-fingerprint-approval";

pub(crate) async fn offer_approval() {
    // The protected authentication process cannot be inspected by the
    // notification server. Let Settings own the offer and its actions.
    if approval().await == Approval::Ask && has_enrolled().await {
        let _ = tokio::process::Command::new(crate::welcome::settings_program())
            .env_remove(crate::native_helper::CHILD_ROLE)
            .arg(OFFER_ARGUMENT)
            .stdin(std::process::Stdio::null())
            .status()
            .await;
    }
}

pub async fn post_approval_offer() -> zbus::Result<()> {
    use crate::i18n::service_label as label;
    use crate::notifications::server::{PATH, SERVICE};
    let bus = zbus::Connection::session().await?;
    let proxy = zbus::Proxy::new(&bus, SERVICE, PATH, SERVICE).await?;
    let mut signals = proxy.receive_all_signals().await?;
    if !claim_offer().await {
        return Ok(());
    }
    let id: u32 = proxy
        .call(
            "Notify",
            &(
                label("shell-settings"),
                0u32,
                "fingerprint-pattern",
                label("shell-users-and-family"),
                label("shell-fingerprint-ask-approval"),
                vec![
                    "enable",
                    label("shell-fingerprint-use-sign-in-action"),
                    "dismiss",
                    label("shell-not-now"),
                ],
                std::collections::HashMap::from([
                    ("category", zbus::zvariant::Value::from("device")),
                    ("resident", zbus::zvariant::Value::from(true)),
                ]),
                -1i32,
            ),
        )
        .await?;
    while let Some(signal) = signals.next().await {
        match signal
            .header()
            .member()
            .map(zbus::names::MemberName::as_str)
        {
            Some("ActionInvoked") => {
                if let Ok((posted, key)) = signal.body().deserialize::<(u32, String)>()
                    && posted == id
                {
                    let _: zbus::Result<()> = proxy.call("CloseNotification", &(id,)).await;
                    if key == "enable" || key == "default" {
                        let _ = tokio::process::Command::new(crate::welcome::settings_program())
                            .env_remove(crate::native_helper::CHILD_ROLE)
                            .env("ENZUI_SETTINGS_PAGE", "users/fingerprint")
                            .stdin(std::process::Stdio::null())
                            .status()
                            .await;
                    }
                    break;
                }
            }
            Some("NotificationClosed")
                if signal
                    .body()
                    .deserialize::<(u32, u32)>()
                    .is_ok_and(|(posted, _)| posted == id) =>
            {
                break;
            }
            _ => {}
        }
    }
    Ok(())
}
