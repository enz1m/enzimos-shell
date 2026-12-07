//! Bounded wf-recorder child using capture preferences; stops on request or low disk space.
//!
//! The encoder is bound to the shell's lifetime: it receives SIGINT (and so
//! finishes its file) when the shell dies, and the next shell start ends any
//! encoder and sound mix a dead shell left behind.

use crate::{notifications::capture::SavedFile, search::catalogue::FileIdentity};
use enzui_shell::i18n::tr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Recording stops when less than this is free where it is written.
pub const MIN_FREE_BYTES: u64 = 1 << 30;

pub struct Recording {
    // Taken by `stop`; still present on drop when the recording was never stopped.
    child: Option<std::process::Child>,
    file: Option<File>,
    record: Option<PathBuf>,
    pub path: PathBuf,
    pub started: Instant,
    // Dropped after the encoder, which records from it.
    mix: Option<Mix>,
}

// Mix sinks are named `{MIX}-{pid}-{start}` after the shell that owns them, so
// a later shell can tell a dead owner's modules from a live one's and never
// touches modules other software loaded. Older shells used `MIX` alone.
const MIX: &str = "enzui-recording-mix";

/// A process, identified by PID and kernel start time so a reused PID never matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Process {
    pid: u32,
    start: u64,
}

impl Process {
    fn current() -> Option<Self> {
        Self::read(std::process::id())
    }

    fn read(pid: u32) -> Option<Self> {
        let (_, start) = stat(pid)?;
        Some(Self { pid, start })
    }

    fn alive(self) -> bool {
        stat(self.pid).is_some_and(|(_, start)| start == self.start)
    }
}

// The command name and start time from `/proc/PID/stat`.
fn stat(pid: u32) -> Option<(String, u64)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let comm = text.get(open + 1..close)?.to_owned();
    // Field 22 (starttime) is the 20th field after the command name.
    let start = text
        .get(close + 1..)?
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    Some((comm, start))
}

fn mix_name(owner: Process) -> String {
    format!("{MIX}-{}-{}", owner.pid, owner.start)
}

// The owner of a sink named by `mix_name`; `Some(None)` for an older shell's
// unowned mix, `None` for any other name.
fn mix_owner(name: &str) -> Option<Option<Process>> {
    let rest = name.strip_prefix(MIX)?;
    if rest.is_empty() {
        return Some(None);
    }
    let (pid, start) = rest.strip_prefix('-')?.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(pid) || !digits(start) {
        return None;
    }
    Some(Some(Process {
        pid: pid.parse().ok()?,
        start: start.parse().ok()?,
    }))
}

// The recording-mix sink a `pactl list short modules` line loads or feeds, if any.
fn module_mix(line: &str) -> Option<(&str, Option<Process>)> {
    let mut fields = line.split('\t');
    let (id, module, arguments) = (fields.next()?, fields.next()?, fields.next()?);
    let key = match module {
        "module-null-sink" => "sink_name=",
        "module-loopback" => "sink=",
        _ => return None,
    };
    let owner = arguments
        .split_whitespace()
        .find_map(|token| mix_owner(token.strip_prefix(key)?))?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some((id, owner))
}

// How long one `pactl` call may take: a stuck sound server must not hold
// the recording's start or end.
const PACTL: Duration = Duration::from_secs(2);

fn pactl(tool: &Path, args: &[&str]) -> Option<String> {
    use std::io::Read;
    let mut child = std::process::Command::new(tool)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + PACTL;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut output = String::new();
                child
                    .stdout
                    .take()?
                    .take(65536)
                    .read_to_string(&mut output)
                    .ok()?;
                return status.success().then(|| output.trim().to_owned());
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// A recording that started on a worker thread, handed to the shell once.
#[derive(Clone)]
pub struct Started(std::sync::Arc<std::sync::Mutex<Option<Recording>>>);

impl Started {
    #[must_use]
    pub fn take(&self) -> Option<Recording> {
        self.0.lock().ok()?.take()
    }
}

impl std::fmt::Debug for Started {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Started")
    }
}

/// Starts recording on a blocking worker: preparing the sound mix runs
/// `pactl`, which a stuck sound server can hold for seconds.
pub async fn start_in_background(
    tools: crate::system_controls::SystemControls,
    target: Target,
    preferences: crate::capture::Preferences,
) -> Result<Started, String> {
    tokio::task::spawn_blocking(move || {
        start(&tools, &target, &preferences)
            .map(|recording| Started(std::sync::Arc::new(std::sync::Mutex::new(Some(recording)))))
    })
    .await
    .unwrap_or_else(|_| Err(tr("shell-recording-could-not-start").into()))
}

// Per-recording PipeWire audio mix, unloaded on drop; stale shell-owned mixes are cleared
// before reuse.
struct Mix {
    tool: PathBuf,
    name: String,
    modules: Vec<String>,
}

// Unloads the recording-mix modules whose owner `stale` accepts.
fn unload_stale_mixes(tool: &Path, stale: impl Fn(Option<Process>) -> bool) {
    for line in pactl(tool, &["list", "short", "modules"])
        .unwrap_or_default()
        .lines()
    {
        if let Some((id, owner)) = module_mix(line)
            && stale(owner)
        {
            let _ = pactl(tool, &["unload-module", id]);
        }
    }
}

impl Mix {
    fn create(tools: &crate::system_controls::SystemControls) -> Result<Self, String> {
        let tool = tools
            .tool("pactl")
            .ok_or_else(|| tr("shell-recording-desktop-sound-and-the-microphone-needs-pactl"))?;
        let run = |args: &[&str]| pactl(&tool, args);
        let owner = Process::current()
            .ok_or_else(|| tr("shell-the-sound-could-not-be-prepared-for-recording"))?;
        let name = mix_name(owner);
        // This shell's own leftovers go too: it records one mix at a time.
        unload_stale_mixes(&tool, |mix| {
            mix.is_none_or(|mix| mix == owner || !mix.alive())
        });
        // Named before the sink exists, so it can never be its own source.
        let sink = run(&["get-default-sink"])
            .filter(|name| !name.is_empty() && mix_owner(name).is_none())
            .ok_or_else(|| tr("shell-there-is-no-sound-output-to-record"))?;
        let source = run(&["get-default-source"])
            .filter(|name| !name.is_empty())
            .ok_or_else(|| tr("shell-there-is-no-microphone-to-record"))?;
        let mut mix = Self {
            tool: tool.clone(),
            name: name.clone(),
            modules: Vec::new(),
        };
        for args in [
            vec![
                "load-module".to_owned(),
                "module-null-sink".into(),
                format!("sink_name={name}"),
                "sink_properties=device.description='Screen recording'".into(),
            ],
            vec![
                "load-module".into(),
                "module-loopback".into(),
                format!("source={sink}.monitor"),
                format!("sink={name}"),
                "latency_msec=40".into(),
            ],
            vec![
                "load-module".into(),
                "module-loopback".into(),
                format!("source={source}"),
                format!("sink={name}"),
                "latency_msec=40".into(),
            ],
        ] {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let id = run(&args)
                .filter(|id| id.chars().all(|c| c.is_ascii_digit()) && !id.is_empty())
                .ok_or_else(|| tr("shell-the-sound-could-not-be-prepared-for-recording"))?;
            mix.modules.push(id);
        }
        Ok(mix)
    }
}

impl Drop for Mix {
    fn drop(&mut self) {
        for id in self.modules.iter().rev() {
            let _ = pactl(&self.tool, &["unload-module", id]);
        }
    }
}

impl std::fmt::Debug for Recording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recording")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// Where recordings go: the preview's capture folder, else Videos/Screencasts.
#[must_use]
pub fn directory() -> Option<PathBuf> {
    std::env::var_os("ENZUI_SCREENSHOT_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Videos/Screencasts"))
        })
}

#[must_use]
pub fn available(tools: &crate::system_controls::SystemControls) -> bool {
    tools.tool("wf-recorder").is_some()
}

/// What is recorded: a whole output, or an area of the desktop in global
/// logical coordinates (`x,y WxH`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Output(String),
    Area(String),
}

/// Starts recording `target` as `preferences` ask; blocks while the sound
/// mix is prepared (see [`start_in_background`]).
pub fn start(
    tools: &crate::system_controls::SystemControls,
    target: &Target,
    preferences: &crate::capture::Preferences,
) -> Result<Recording, String> {
    let text = match target {
        Target::Output(output) => output,
        Target::Area(geometry) => geometry,
    };
    if text.is_empty()
        || text.len() > 180
        || text.starts_with("ENZREMOTE-")
        || text.chars().any(char::is_control)
    {
        return Err(tr("shell-invalid-recording-output").into());
    }
    if let Target::Area(geometry) = target
        && !geometry
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | ' ' | 'x' | '-'))
    {
        return Err(tr("shell-invalid-recording-area").into());
    }
    let tool = tools
        .tool("wf-recorder")
        .ok_or_else(|| tr("shell-screen-recording-needs-wf-recorder"))?;
    let folder = preferences
        .recording_dir()
        .ok_or_else(|| tr("shell-no-folder-for-recordings"))?;
    std::fs::create_dir_all(&folder)
        .map_err(|_| tr("shell-cannot-create-the-recordings-folder"))?;
    if free_bytes(&folder).is_some_and(|free| free < MIN_FREE_BYTES) {
        return Err(tr("shell-not-enough-free-disk-space-to-record").into());
    }
    let mix = if preferences.audio == crate::capture::Audio::DesktopAndMicrophone {
        Some(Mix::create(tools)?)
    } else {
        None
    };
    let (path, file) =
        crate::capture::new_file(&folder, "Screencast", preferences.container.extension())?;
    if let Err(error) = crate::compositor::announce_capture(&tool) {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    let mut command = bound_command(tools.tool("setpriv").as_deref(), &tool);
    command
        .args(arguments(
            target,
            preferences,
            mix.as_ref().map(|mix| mix.name.as_str()),
        ))
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    match spawn_bound(command) {
        Ok(child) => Ok(Recording {
            record: remember(&child),
            child: Some(child),
            file: Some(file),
            path,
            started: Instant::now(),
            mix,
        }),
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            Err(tr("shell-recording-could-not-start").into())
        }
    }
}

// `setpriv` sets the parent-death signal before it runs the encoder, so the
// encoder gets SIGINT and finishes its file when the shell dies.
fn bound_command(setpriv: Option<&Path>, tool: &Path) -> std::process::Command {
    match setpriv {
        Some(setpriv) => {
            let mut command = std::process::Command::new(setpriv);
            command.args(["--pdeathsig", "INT", "--"]).arg(tool);
            command
        }
        None => std::process::Command::new(tool),
    }
}

type Spawn = (
    std::process::Command,
    std::sync::mpsc::Sender<std::io::Result<std::process::Child>>,
);

// The parent-death signal may follow the thread that forked the child, so encoders
// start from one thread that lives as long as the shell, never a pool worker.
fn spawn_bound(command: std::process::Command) -> std::io::Result<std::process::Child> {
    static SPAWNER: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Spawn>>> =
        std::sync::OnceLock::new();
    let spawner = SPAWNER.get_or_init(|| {
        let (sender, requests) = std::sync::mpsc::channel::<Spawn>();
        let _ = std::thread::Builder::new()
            .name("recorder-spawner".into())
            .spawn(move || {
                for (mut command, reply) in requests {
                    let _ = reply.send(command.spawn());
                }
            });
        std::sync::Mutex::new(sender)
    });
    let (reply, result) = std::sync::mpsc::channel();
    spawner
        .lock()
        .map_err(|_| std::io::Error::other("recorder spawner is unavailable"))?
        .send((command, reply))
        .map_err(|_| std::io::Error::other("recorder spawner is unavailable"))?;
    result
        .recv()
        .map_err(|_| std::io::Error::other("recorder spawner is unavailable"))?
}

// Running encoders, one file per shell named `{pid}-{start}` and holding the
// encoder's `{pid} {start}`, so the next shell can end one a dead shell left.
fn records() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|runtime| runtime.join("enzui-recorders"))
}

fn remember(child: &std::process::Child) -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let directory = records()?;
    let owner = Process::current()?;
    let encoder = Process::read(child.id())?;
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&directory);
    let path = directory.join(format!("{}-{}", owner.pid, owner.start));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(&path)
        .ok()?;
    std::io::Write::write_all(
        &mut file,
        format!("{} {}\n", encoder.pid, encoder.start).as_bytes(),
    )
    .ok()?;
    Some(path)
}

/// How long an encoder left by a dead shell may take to finish its file.
const ORPHAN_PATIENCE: Duration = Duration::from_secs(5);

/// Ends the encoders and sound mixes that shells which have since died left
/// running. Blocks for up to a few seconds per leftover; run off the UI thread.
pub fn recover_orphans(tools: &crate::system_controls::SystemControls) {
    if let Some(directory) = records() {
        end_orphan_encoders(&directory, ORPHAN_PATIENCE);
    }
    if let Some(tool) = tools.tool("pactl") {
        unload_stale_mixes(&tool, |owner| owner.is_none_or(|owner| !owner.alive()));
    }
}

fn end_orphan_encoders(directory: &Path, patience: Duration) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(owner) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.split_once('-'))
            .and_then(|(pid, start)| {
                Some(Process {
                    pid: pid.parse().ok()?,
                    start: start.parse().ok()?,
                })
            })
        else {
            continue;
        };
        if owner.alive() {
            continue;
        }
        let encoder = std::fs::read_to_string(&path).ok().and_then(|text| {
            let (pid, start) = text.trim().split_once(' ')?;
            Some(Process {
                pid: pid.parse().ok()?,
                start: start.parse().ok()?,
            })
        });
        if let Some(encoder) = encoder {
            end_encoder(encoder, patience);
        }
        let _ = std::fs::remove_file(&path);
    }
}

// Asks a leftover encoder to finish, then kills it if it has not exited in time.
fn end_encoder(encoder: Process, patience: Duration) {
    let still_ours = || {
        stat(encoder.pid).is_some_and(|(comm, start)| {
            start == encoder.start && matches!(comm.as_str(), "wf-recorder" | "setpriv")
        })
    };
    let Some(pid) = i32::try_from(encoder.pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return;
    };
    if !still_ours() {
        return;
    }
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
    let deadline = Instant::now() + patience;
    while still_ours() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if still_ours() {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
}

fn arguments(
    target: &Target,
    preferences: &crate::capture::Preferences,
    mix: Option<&str>,
) -> Vec<String> {
    use crate::capture::{Audio, Codec, Container};
    let mut args: Vec<String> = vec!["-y".into()];
    match target {
        Target::Output(output) => args.extend(["-o".into(), output.clone()]),
        Target::Area(geometry) => args.extend(["-g".into(), geometry.clone()]),
    }
    let codec = preferences.codec;
    args.extend([
        "-c".into(),
        codec.encoder().into(),
        "-p".into(),
        format!("crf={}", codec.crf(preferences.quality)),
    ]);
    let speed: &[&str] = match codec {
        Codec::H264 | Codec::Hevc => &["preset=veryfast"],
        Codec::Vp9 => &["b=0", "deadline=realtime", "cpu-used=8", "row-mt=1"],
        Codec::Av1 => &["preset=10"],
    };
    for param in speed {
        args.extend(["-p".into(), (*param).into()]);
    }
    args.extend(["-r".into(), preferences.framerate.to_string()]);
    let device = match preferences.audio {
        Audio::None => None,
        Audio::Desktop => Some("--audio=@DEFAULT_MONITOR@".to_owned()),
        Audio::Microphone => Some("--audio=@DEFAULT_SOURCE@".to_owned()),
        Audio::DesktopAndMicrophone => Some(format!("--audio={}.monitor", mix.unwrap_or(MIX))),
    };
    if let Some(device) = device {
        let audio_codec = if preferences.container == Container::Webm {
            "libopus"
        } else {
            "aac"
        };
        args.extend([device, "-C".into(), audio_codec.into()]);
    }
    args.push("-f".into());
    args
}

impl Recording {
    /// Whether the encoder is still running.
    pub fn running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }
    /// Whether the disk it writes to is nearly full.
    #[must_use]
    pub fn disk_low(&self) -> bool {
        self.path
            .parent()
            .and_then(free_bytes)
            .is_some_and(|free| free < MIN_FREE_BYTES)
    }
    /// Asks the encoder to finish the file and waits for it (blocking, a
    /// few seconds at most).
    #[must_use]
    pub fn stop(mut self) -> Ending {
        self.end()
            .unwrap_or_else(|| Ending::Failed(tr("shell-the-recording-could-not-be-saved").into()))
    }

    fn end(&mut self) -> Option<Ending> {
        let (child, file) = (self.child.take()?, self.file.take()?);
        let ending = finish(child, file, self.path.clone(), Duration::from_secs(5));
        if let Some(record) = self.record.take() {
            let _ = std::fs::remove_file(record);
        }
        drop(self.mix.take());
        Some(ending)
    }
}

// A recording dropped without `stop` (one that started after the shell stopped
// waiting for it, or the shell exiting) still finishes its file, within bounds.
impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

/// How a recording ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    Saved(SavedFile),
    /// The encoder failed or had to be killed; the file is kept, but its end
    /// may be missing.
    Incomplete(SavedFile),
    Failed(String),
}

fn finish(mut child: std::process::Child, file: File, path: PathBuf, patience: Duration) -> Ending {
    if let Ok(pid) = i32::try_from(child.id())
        && let Some(pid) = rustix::process::Pid::from_raw(pid)
        && matches!(child.try_wait(), Ok(None))
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
    }
    let deadline = Instant::now() + patience;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let failed = || Ending::Failed(tr("shell-the-recording-could-not-be-saved").into());
    let Ok(metadata) = file.metadata() else {
        return failed();
    };
    let identity = FileIdentity::from_metadata(&metadata);
    // The encoder opens by name, so verify that it still names the reserved file.
    if !std::fs::symlink_metadata(&path)
        .is_ok_and(|named| named.is_file() && FileIdentity::from_metadata(&named) == identity)
    {
        return failed();
    }
    if metadata.len() == 0 {
        let _ = std::fs::remove_file(&path);
        return failed();
    }
    let saved = SavedFile::new(path, identity, tr("shell-recording-could-not-be-opened"));
    if status.is_some_and(|status| status.success()) {
        Ending::Saved(saved)
    } else {
        Ending::Incomplete(saved)
    }
}

fn free_bytes(path: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(path).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// "1:05" for the bar.
#[must_use]
pub fn elapsed_text(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish_fake_encoder(script: &str, path: PathBuf, patience: Duration) -> Ending {
        let file = File::create_new(&path).unwrap();
        let child = std::process::Command::new("sh")
            .args(["-c", script, "fake-encoder"])
            .arg(&path)
            .spawn()
            .unwrap();
        // Let the shell install its traps before it is signalled.
        std::thread::sleep(Duration::from_millis(200));
        finish(child, file, path, patience)
    }

    #[test]
    fn recording_behaviour() {
        {
            use std::os::unix::fs::PermissionsExt;
            let tools = tempfile::tempdir().unwrap();
            let tool = tools.path().join("pactl");
            let script = |body: &str| {
                std::fs::write(&tool, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
            };
            script("echo alsa_output.speaker");
            assert_eq!(
                pactl(&tool, &["get-default-sink"]).as_deref(),
                Some("alsa_output.speaker")
            );
            script("exec sleep 30");
            let controls = crate::system_controls::SystemControls::fixture(tools.path());
            let started = Instant::now();
            assert!(Mix::create(&controls).is_err());
            assert!(started.elapsed() < PACTL * 3);
        }
        {
            let directory = tempfile::tempdir().unwrap();
            let path = |name: &str| directory.path().join(name);
            assert!(matches!(
                finish_fake_encoder(
                    "trap 'printf done >> \"$1\"; exit 0' INT; printf data > \"$1\"; while :; do sleep 0.05; done",
                    path("clean.mp4"),
                    Duration::from_secs(3),
                ),
                Ending::Saved(_)
            ));
            assert!(matches!(
                finish_fake_encoder(
                    "printf partial > \"$1\"; exit 3",
                    path("failed.mp4"),
                    Duration::from_secs(3),
                ),
                Ending::Incomplete(_)
            ));
            let started = Instant::now();
            assert!(matches!(
                finish_fake_encoder(
                    "trap '' INT; printf partial > \"$1\"; while :; do sleep 0.05; done",
                    path("stuck.mp4"),
                    Duration::from_millis(400),
                ),
                Ending::Incomplete(_)
            ));
            assert!(started.elapsed() < Duration::from_secs(3));
            assert!(matches!(
                finish_fake_encoder("exit 0", path("empty.mp4"), Duration::from_secs(3)),
                Ending::Failed(_)
            ));
            assert!(!path("empty.mp4").exists());
        }
    }

    fn executable(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    // A process that has exited, so its identity is no longer alive.
    fn dead_process() -> Process {
        let mut child = std::process::Command::new("sleep")
            .arg("10")
            .spawn()
            .unwrap();
        let process = Process::read(child.id()).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!process.alive());
        process
    }

    #[test]
    fn leftover_mixes_are_recognized_only_by_a_dead_owner() {
        let me = Process::current().unwrap();
        let dead = dead_process();
        assert_eq!(mix_owner(&mix_name(me)), Some(Some(me)));
        assert_eq!(mix_owner(MIX), Some(None));
        for other in [
            "enzui-recording-mixer",
            "enzui-recording-mix-1",
            "enzui-recording-mix-1-x",
            "enzui-recording-mix--1",
            "my-enzui-recording-mix",
        ] {
            assert_eq!(mix_owner(other), None, "{other}");
        }
        let tools = tempfile::tempdir().unwrap();
        let log = tools.path().join("unloaded");
        let modules = [
            format!(
                "11\tmodule-null-sink\tsink_name={} sink_properties=x",
                mix_name(dead)
            ),
            format!(
                "12\tmodule-loopback\tsource=a.monitor sink={} latency_msec=40",
                mix_name(dead)
            ),
            format!("13\tmodule-null-sink\tsink_name={}", mix_name(me)),
            format!("14\tmodule-loopback\tsource={MIX}.monitor sink=speaker"),
            format!("15\tmodule-null-sink\tsink_name={MIX}"),
            "16\tmodule-null-sink\tsink_name=enzui-recording-mixer".into(),
            format!("17\tmodule-echo-cancel\tsink_name={}", mix_name(dead)),
            "18\tmodule-loopback\tsource=mic sink=speaker".into(),
        ]
        .join("\n");
        executable(
            &tools.path().join("pactl"),
            &format!(
                "case \"$1\" in list) printf '%s\\n' '{}';; unload-module) echo \"$2\" >> '{}';; esac",
                modules.replace('\n', "' '"),
                log.display()
            ),
        );
        recover_orphans(&crate::system_controls::SystemControls::fixture(
            tools.path(),
        ));
        let unloaded = std::fs::read_to_string(&log).unwrap();
        assert_eq!(unloaded.lines().collect::<Vec<_>>(), ["11", "12", "15"]);
    }

    #[test]
    fn an_encoder_left_by_a_dead_shell_is_finished_then_killed() {
        let root = tempfile::tempdir().unwrap();
        let records = root.path().join("records");
        std::fs::create_dir(&records).unwrap();
        let tool = root.path().join("wf-recorder");
        let marker = root.path().join("finished");
        let start = |body: &str| {
            executable(&tool, body);
            let child = std::process::Command::new(&tool).spawn().unwrap();
            // Let the shell install its traps before it is signalled.
            std::thread::sleep(Duration::from_millis(200));
            child
        };
        let record = |owner: Process, child: &std::process::Child| {
            let encoder = Process::read(child.id()).unwrap();
            std::fs::write(
                records.join(format!("{}-{}", owner.pid, owner.start)),
                format!("{} {}\n", encoder.pid, encoder.start),
            )
            .unwrap();
        };

        let mut live_owner = start("trap 'exit 0' INT; while :; do sleep 0.05; done");
        record(Process::current().unwrap(), &live_owner);
        end_orphan_encoders(&records, Duration::from_millis(500));
        assert!(live_owner.try_wait().unwrap().is_none());
        live_owner.kill().unwrap();
        live_owner.wait().unwrap();
        std::fs::remove_dir_all(&records).unwrap();
        std::fs::create_dir(&records).unwrap();

        let mut clean = start(&format!(
            "trap 'touch {}; exit 0' INT; while :; do sleep 0.05; done",
            marker.display()
        ));
        record(dead_process(), &clean);
        end_orphan_encoders(&records, Duration::from_secs(3));
        assert!(clean.wait().unwrap().success());
        assert!(marker.exists());
        assert_eq!(std::fs::read_dir(&records).unwrap().count(), 0);

        let mut stuck = start("trap '' INT; while :; do sleep 0.05; done");
        record(dead_process(), &stuck);
        let started = Instant::now();
        end_orphan_encoders(&records, Duration::from_millis(300));
        assert!(!stuck.wait().unwrap().success());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn encoders_start_with_a_parent_death_signal() {
        let Some(setpriv) = ["/usr/bin/setpriv", "/bin/setpriv"]
            .into_iter()
            .map(Path::new)
            .find(|path| path.is_file())
        else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        let tool = root.path().join("wf-recorder");
        let marker = root.path().join("interrupted");
        executable(
            &tool,
            &format!(
                "trap 'touch {}; exit 0' INT; while :; do sleep 0.05; done",
                marker.display()
            ),
        );
        let command = bound_command(Some(setpriv), &tool);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("--pdeathsig"),
                "INT".as_ref(),
                "--".as_ref(),
                tool.as_os_str()
            ]
        );
        // A short-lived worker requests the encoder, as the blocking pool does;
        // the encoder must keep running after that worker exits.
        let mut child = std::thread::spawn(move || spawn_bound(command).unwrap())
            .join()
            .unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(child.try_wait().unwrap().is_none());
        assert!(!marker.exists());
        child.kill().unwrap();
        child.wait().unwrap();
    }

    const OWNER: &str = "ENZUI_TEST_RECORDING_OWNER";

    fn setpriv() -> Option<&'static Path> {
        ["/usr/bin/setpriv", "/bin/setpriv"]
            .into_iter()
            .map(Path::new)
            .find(|path| path.is_file())
    }

    // Stands in for the shell in `an_encoder_finishes_when_the_shell_is_killed`.
    #[test]
    #[ignore = "started by an_encoder_finishes_when_the_shell_is_killed"]
    fn recording_owner() {
        let (Some(directory), Some(setpriv)) = (std::env::var_os(OWNER), setpriv()) else {
            return;
        };
        let directory = PathBuf::from(directory);
        let mut child =
            spawn_bound(bound_command(Some(setpriv), &directory.join("wf-recorder"))).unwrap();
        std::fs::write(directory.join("encoder"), child.id().to_string()).unwrap();
        // Runs until the test kills this process.
        let _ = child.wait();
    }

    #[test]
    fn an_encoder_finishes_when_the_shell_is_killed() {
        if setpriv().is_none() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let finished = root.path().join("finished");
        executable(
            &root.path().join("wf-recorder"),
            &format!(
                "trap 'touch {}; exit 0' INT; while :; do sleep 0.05; done",
                finished.display()
            ),
        );
        let mut owner = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "recording::tests::recording_owner", "--ignored"])
            .env(OWNER, root.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now();
        while !root.path().join("encoder").exists() && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        // Let the encoder install its trap before its owner dies.
        std::thread::sleep(Duration::from_millis(300));
        assert!(root.path().join("encoder").exists());
        owner.kill().unwrap();
        owner.wait().unwrap();
        let killed = Instant::now();
        while !finished.exists() && killed.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let survived = !finished.exists();
        if survived
            && let Some(pid) = std::fs::read_to_string(root.path().join("encoder"))
                .ok()
                .and_then(|pid| pid.trim().parse().ok())
                .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
        assert!(!survived, "the encoder was not asked to finish");
    }
}
