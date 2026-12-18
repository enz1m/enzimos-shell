//! Starts the lock client and waits for compositor acknowledgement.
//! The lock client outlives the shell so shell exit cannot unlock the session.

use enzimos_shell::i18n::tr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

static STARTING: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);
static HELD: AtomicBool = AtomicBool::new(false);
// A lock client crashed, possibly in its graphics driver; later ones draw in software.
static CRASHED: AtomicBool = AtomicBool::new(false);

/// Whether this shell's lock screen holds the session.
pub fn locked() -> bool {
    LOCKED.load(Ordering::Acquire)
}

/// Whether the session is locked or a lock is starting.
pub fn locking() -> bool {
    STARTING.load(Ordering::Acquire) || locked()
}

/// The lock client next to the shell's own binaries, else on `PATH`.
pub fn command() -> Option<PathBuf> {
    let executable = |p: &PathBuf| crate::native_helper::available(p);
    std::env::var_os("ENZUI_SHELL_BIN_DIR")
        .map(|d| PathBuf::from(d).join("enzimos-lock"))
        .filter(executable)
        .or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH")?)
                .filter(|d| d.is_absolute())
                .map(|d| d.join("enzimos-lock"))
                .find(executable)
        })
}

const LOCK_DEADLINE: Duration = Duration::from_secs(15);
// At the deadline retire only a client known not to own the lock.
const STARTUP_LIMIT: Duration = LOCK_DEADLINE;

// The pending or settled outcome of the latest lock client start, shared by every caller.
type Outcome = Option<Result<(), String>>;
static ATTEMPT: Mutex<Option<watch::Receiver<Outcome>>> = Mutex::new(None);

/// Locks the session; returns once the compositor confirms it is locked.
///
/// # Errors
/// Fails when the lock screen cannot start or is not confirmed within 15 seconds.
pub async fn lock() -> Result<(), String> {
    lock_within(LOCK_DEADLINE).await
}

/// Locks the session, waiting at most `limit` for compositor confirmation.
///
/// # Errors
/// Fails if the lock cannot start or has not confirmed by the deadline.
pub async fn lock_within(limit: Duration) -> Result<(), String> {
    start_lock(limit, false).await
}

/// Locks the session for sleep, starting a new lock with an opaque first frame.
///
/// # Errors
/// Fails if the lock cannot start or has not confirmed by the deadline.
pub async fn lock_for_sleep(limit: Duration) -> Result<(), String> {
    start_lock(limit, true).await
}

/// Maximum wait for a lock before a sleep request initiated by the shell.
pub const SLEEP_LOCK_LIMIT: Duration = LOCK_DEADLINE;

async fn start_lock(limit: Duration, sleeping: bool) -> Result<(), String> {
    request_lock(Program::Native, limit, sleeping).await
}

pub(crate) fn managed() -> bool {
    std::env::var("ENZUI_MANAGED_LOCK").as_deref() == Ok("1")
}

enum Program {
    Native,
    #[cfg(test)]
    Fixture(PathBuf),
}

#[cfg(test)]
async fn lock_with(program: PathBuf, limit: Duration, sleeping: bool) -> Result<(), String> {
    request_lock(Program::Fixture(program), limit, sleeping).await
}

async fn request_lock(program: Program, limit: Duration, sleeping: bool) -> Result<(), String> {
    let mut outcome = {
        let mut attempt = ATTEMPT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if STARTING.load(Ordering::Acquire)
            && attempt.as_ref().is_some_and(|rx| rx.borrow().is_some())
        {
            return Err(tr("shell-the-lock-screen-is-still-starting").into());
        }
        if HELD.load(Ordering::Acquire) && locked() {
            return Ok(());
        }
        // Join a client that is still starting rather than racing a second one.
        match attempt
            .as_ref()
            .filter(|outcome| outcome.borrow().is_none())
        {
            Some(pending) => pending.clone(),
            None => {
                let (sender, receiver) = watch::channel(None);
                STARTING.store(true, Ordering::Release);
                tokio::spawn(acquire(program, sender, sleeping));
                *attempt = Some(receiver.clone());
                receiver
            }
        }
    };
    match tokio::time::timeout(limit, outcome.wait_for(Option::is_some)).await {
        Ok(Ok(settled)) => settled
            .clone()
            .unwrap_or_else(|| Err(tr("shell-the-lock-screen-could-not-start").into())),
        Ok(Err(_)) => Err(tr("shell-the-lock-screen-could-not-start").into()),
        Err(_) => Err(tr("shell-the-lock-screen-is-still-starting").into()),
    }
}

type Lines = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;

fn launch(program: &Program, sleeping: bool) -> Result<(tokio::process::Child, Lines), String> {
    // Resolve again on each attempt so a repaired installation can take over.
    let path = match program {
        Program::Native => {
            command().ok_or_else(|| tr("shell-the-enzui-lock-screen-is-not-installed"))?
        }
        #[cfg(test)]
        Program::Fixture(path) => path.clone(),
    };
    let mut command = tokio::process::Command::new(path);
    command.env(crate::native_helper::CHILD_ROLE, "lock");
    if CRASHED.load(Ordering::Acquire) {
        command.env("ENZUI_LOCK_SOFTWARE", "1");
    }
    if sleeping {
        command.env("ENZUI_LOCK_FOR_SLEEP", "1");
    }
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        // Its own process group: signals meant for the shell do not unlock.
        .process_group(0)
        .spawn()
        .map_err(|_| "Could not start the lock screen")?;
    let stdout = child
        .stdout
        .take()
        .ok_or("Could not start the lock screen")?;
    Ok((child, BufReader::new(stdout).lines()))
}

fn note_crash(status: std::process::ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    let crashed = status.signal().is_some_and(|signal| {
        [
            libc::SIGSEGV,
            libc::SIGABRT,
            libc::SIGBUS,
            libc::SIGILL,
            libc::SIGFPE,
            libc::SIGTRAP,
        ]
        .contains(&signal)
    });
    if crashed {
        CRASHED.store(true, Ordering::Release);
    }
    crashed
}

async fn backoff(failures: &mut u32) {
    let delay = Duration::from_millis(500 << (*failures).min(5));
    *failures = failures.saturating_add(1);
    tokio::time::sleep(delay).await;
}

// The compositor secures input synchronously when armed, before the first
// private frame is presented. Never reserve a sleep transition for a normal lock.
async fn arm_cover() {
    // When control IPC is unavailable, still try the native Wayland client.
    // Retry the cover on a failed launch or a confirmed open seat.
    if let Ok(compositor) = crate::compositor::Compositor::from_environment()
        && crate::power_policy::confirm_lock_cover(&compositor).await
        && !LOCKED.swap(true, Ordering::AcqRel)
    {
        locked_hint(true).await;
    }
}

async fn acquire(program: Program, outcome: watch::Sender<Outcome>, sleeping: bool) {
    let managed = managed();
    let mut failures = 0u32;
    // Own recovery before probing the filesystem. Even a missing first
    // executable must leave a protected seat and a supervisor waiting for repair.
    let (mut child, mut lines) = loop {
        if managed {
            arm_cover().await;
        }
        match launch(&program, sleeping) {
            Ok(client) => break client,
            Err(error) if !managed => {
                outcome.send_replace(Some(Err(error)));
                STARTING.store(false, Ordering::Release);
                return;
            }
            Err(_) => backoff(&mut failures).await,
        }
    };
    let mut late_ack = false;
    'attempt: loop {
        let acknowledged = std::mem::take(&mut late_ack)
            || matches!(
                tokio::time::timeout(STARTUP_LIMIT, lines.next_line()).await,
                Ok(Ok(Some(line))) if line.trim() == "locked"
            );
        let mut authenticated = false;
        if acknowledged {
            LOCKED.store(true, Ordering::Release);
            HELD.store(true, Ordering::Release);
            STARTING.store(false, Ordering::Release);
            outcome.send_replace(Some(Ok(())));
            locked_hint(true).await;
            let since = std::time::Instant::now();
            authenticated = reap(child, lines).await;
            if since.elapsed() >= Duration::from_secs(60) {
                failures = 0;
            }
            STARTING.store(true, Ordering::Release);
            HELD.store(false, Ordering::Release);
        } else {
            // A missing startup line is not evidence that the locker failed
            // to take ownership. Never replace a live owner on that basis.
            let status = loop {
                if let Ok(Some(status)) = child.try_wait() {
                    break status;
                }
                match protection().await {
                    Protection::Open | Protection::Vacant => {
                        let _group = crate::native_helper::StartupGroup::new(child.id());
                        let _ = child.start_kill();
                        if let Ok(Ok(status)) =
                            tokio::time::timeout(Duration::from_secs(1), child.wait()).await
                        {
                            break status;
                        }
                    }
                    Protection::Occupied => {
                        // An acquired locker may still complete authentication.
                        if let Ok(Ok(Some(line))) =
                            tokio::time::timeout(Duration::from_secs(1), lines.next_line()).await
                        {
                            if line.trim() == "locked" {
                                late_ack = true;
                                continue 'attempt;
                            }
                            authenticated |= matches!(line.trim(), "authenticated" | "unlocked");
                        }
                    }
                    Protection::Unknown => {}
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            };
            // Stdout can close before the kernel makes the crash status available.
            note_crash(status);
        }
        // Recheck even after a normal exit. The compositor retains the
        // opaque lock independently of the client's lifetime.
        loop {
            let state = protection().await;
            if state == Protection::Open {
                if authenticated {
                    LOCKED.store(false, Ordering::Release);
                    locked_hint(false).await;
                    STARTING.store(false, Ordering::Release);
                    return;
                }
                if managed {
                    arm_cover().await;
                } else if !locked() && (failures != 0 || !CRASHED.load(Ordering::Acquire)) {
                    outcome.send_replace(Some(Err(
                        tr("shell-the-lock-screen-could-not-start").into()
                    )));
                    STARTING.store(false, Ordering::Release);
                    return;
                }
            }
            if matches!(state, Protection::Occupied | Protection::Unknown) {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            backoff(&mut failures).await;
            if let Ok(next) = launch(&program, sleeping) {
                (child, lines) = next;
                break;
            }
        }
    }
}

// Publishes LockedHint only after compositor acknowledgement, clearing it only after
// authenticated unlock.
async fn locked_hint(locked: bool) {
    let Ok(id) = std::env::var("XDG_SESSION_ID") else {
        return;
    };
    let set = async {
        let system = zbus::Connection::system().await.ok()?;
        let manager = zbus::Proxy::new(
            &system,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .await
        .ok()?;
        let path: zbus::zvariant::OwnedObjectPath =
            manager.call("GetSession", &(id.as_str(),)).await.ok()?;
        let session = zbus::Proxy::new(
            &system,
            "org.freedesktop.login1",
            path,
            "org.freedesktop.login1.Session",
        )
        .await
        .ok()?;
        session
            .call::<_, _, ()>("SetLockedHint", &(locked,))
            .await
            .ok()
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), set).await;
}

async fn reap(mut child: tokio::process::Child, mut lines: Lines) -> bool {
    let mut unlocked = false;
    // A descendant can outlive the locker and keep its write end open.
    // Wait for the process and bound the final drain of the protocol pipe.
    loop {
        tokio::select! {
            biased;
            status = child.wait() => {
                if let Ok(status) = status {
                    note_crash(status);
                }
                let _ = tokio::time::timeout(Duration::from_millis(250), async {
                    while let Ok(Some(line)) = lines.next_line().await {
                        unlocked |= matches!(line.trim(), "authenticated" | "unlocked");
                    }
                }).await;
                break;
            }
            line = lines.next_line() => match line {
                Ok(Some(line)) => unlocked |= matches!(line.trim(), "authenticated" | "unlocked"),
                _ => {
                    if let Ok(status) = child.wait().await {
                        note_crash(status);
                    }
                    break;
                }
            }
        }
    }
    crate::power_policy::check_cover_recovery();
    unlocked
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Protection {
    Open,
    Vacant,
    Occupied,
    Unknown,
}

async fn protection() -> Protection {
    if !managed() {
        return Protection::Open;
    }
    let Ok(compositor) = crate::compositor::Compositor::from_environment() else {
        return Protection::Unknown;
    };
    managed_protection(&compositor).await
}

async fn managed_protection(compositor: &crate::compositor::Compositor) -> Protection {
    async fn query(c: &crate::compositor::Compositor, args: &[&str]) -> Option<String> {
        c.request_within(args, Duration::from_secs(1))
            .await
            .ok()
            .map(|s| s.trim().to_owned())
    }
    match query(compositor, &["locked"]).await.as_deref() {
        Some("false") => return Protection::Open,
        Some("true") => {}
        _ => return Protection::Unknown,
    }
    // Only the compositor can distinguish a vacant opaque cover from
    // a live lock surface. "needed" also excludes sleep preparation.
    match query(compositor, &["enzuisleepcover", "arm"])
        .await
        .as_deref()
    {
        Some("ready" | "pending" | "failed") => {}
        _ => return Protection::Unknown,
    }
    match query(compositor, &["enzuisleepcover", "recovery"])
        .await
        .as_deref()
    {
        Some("needed") => Protection::Vacant,
        Some("idle") => Protection::Occupied,
        _ => Protection::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lock_succeeds_only_after_one_client_confirms() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        // A client that crashes while starting is replaced by one drawing in software.
        let crashing = directory.path().join("enzui-lock-crashing");
        std::fs::write(
            &crashing,
            r#"#!/bin/sh
if [ "$ENZUI_LOCK_SOFTWARE" = 1 ]; then
    : > "$0.retry"
    echo rejected
else
    kill -SEGV $$
fi
"#,
        )
        .unwrap();
        std::fs::set_permissions(&crashing, std::fs::Permissions::from_mode(0o700)).unwrap();
        let retry = crashing.with_extension("retry");
        assert!(lock_with(crashing, LOCK_DEADLINE, false).await.is_err());
        assert!(retry.exists());
        assert!(CRASHED.load(Ordering::Acquire));
        assert!(!locked());

        let bad = directory.path().join("bad");
        let pidfile = directory.path().join("pid");
        std::fs::write(
            &bad,
            format!(
                "#!/bin/sh\necho $$ > '{}'\necho invalid\nexec sleep 60\n",
                pidfile.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o700)).unwrap();
        for _ in 0..3 {
            assert!(lock_with(bad.clone(), LOCK_DEADLINE, false).await.is_err());
            let pid = std::fs::read_to_string(&pidfile).unwrap();
            assert!(!PathBuf::from(format!("/proc/{}", pid.trim())).exists());
        }
        let starts = directory.path().join("starts");
        let program = directory.path().join("enzimos-lock");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho \"$ENZUI_LOCK_FOR_SLEEP\" >> '{}'\nsleep 0.5\necho locked\nexec sleep 5\n",
                starts.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let expired = lock_with(program.clone(), Duration::from_millis(50), true).await;
        assert!(expired.is_err() && !locked());
        let first = tokio::spawn(lock_with(program.clone(), LOCK_DEADLINE, false));
        lock_with(program.clone(), LOCK_DEADLINE, false)
            .await
            .unwrap();
        assert!(locked() && HELD.load(Ordering::Acquire));
        first.await.unwrap().unwrap();
        lock_with(program, LOCK_DEADLINE, true).await.unwrap();
        assert_eq!(std::fs::read_to_string(&starts).unwrap(), "1\n");
    }
}

#[cfg(test)]
#[tokio::test]
async fn managed_recovery_keeps_one_attempt_until_takeover() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(program) = std::env::var_os("ENZUI_RECOVERY_FIXTURE") {
        let path = PathBuf::from(program);
        let dir = path.parent().unwrap();
        if std::env::var_os("ENZUI_START_MISSING").is_some() {
            let saved = dir.join("saved");
            std::fs::rename(&path, &saved).unwrap();
            assert!(
                lock_with(path.clone(), Duration::from_millis(250), false)
                    .await
                    .is_err()
            );
            assert!(dir.join("cover").exists() && locked() && locking());
            std::fs::rename(saved, &path).unwrap();
        }
        let (one, two) = tokio::join!(
            lock_with(path.clone(), LOCK_DEADLINE, false),
            lock_with(path.clone(), LOCK_DEADLINE, false)
        );
        assert!(
            !dir.join("exposed").exists(),
            "locker launched on an open seat"
        );
        one.unwrap();
        two.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("calls")).unwrap(), "xxx");
        let pid = std::fs::read_to_string(dir.join("stalled")).unwrap();
        assert!(!PathBuf::from(format!("/proc/{}", pid.trim())).exists());
        assert!(locked());
        std::fs::write(dir.join("release"), "").unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while locking() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let script = |name, body| {
        let path = dir.path().join(name);
        std::fs::write(
            &path,
            format!("#!/bin/sh\ncd \"$(dirname \"$0\")\" || exit 1\n{body}"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };
    let control = script(
        "control",
        r#"
case "$3 $4" in
  'locked ') if [ -e cover ] && [ ! -e unlocked ]; then echo true; else echo false; fi;;
  'enzuisleepcover arm') touch cover; echo ready;;
  'enzuisleepcover recovery') if [ -e owner ]; then echo idle; else echo needed; fi;;
esac"#,
    );
    let locker = script(
        "locker",
        r#"
[ -e cover ] || { touch exposed; exit 1; }
printf x >>calls
case $(cat calls) in
 x) exit 1;;
 xx) echo $$ >stalled; echo invalid; exec sleep 60;;
 xxx) touch owner; echo locked; while [ ! -e release ]; do sleep .05; done; touch unlocked; echo authenticated;;
 *) exit 2;;
esac"#,
    );
    let mut test = std::process::Command::new("/proc/self/exe");
    test.env("ENZUI_RECOVERY_FIXTURE", locker)
        .env("ENZUI_HYPR_CONTROL_BIN", control)
        .env("HYPRLAND_INSTANCE_SIGNATURE", "lock-fixture")
        .env("ENZUI_MANAGED_LOCK", "1")
        .env_remove("XDG_SESSION_ID")
        .arg("managed_recovery_keeps_one_attempt_until_takeover");
    assert!(test.status().unwrap().success());
    for name in ["calls", "cover", "unlocked", "release", "owner", "stalled"] {
        std::fs::remove_file(dir.path().join(name)).unwrap();
    }
    assert!(
        test.env("ENZUI_START_MISSING", "1")
            .status()
            .unwrap()
            .success()
    );
}
