//! Bounded wf-recorder child using capture preferences; stops on request or low disk space.
//!
//! The encoder is bound to the shell's lifetime: it receives SIGINT (and so
//! finishes its file) when the shell dies, and the next shell start ends any
//! encoder and sound mix a dead shell left behind.

use crate::{notifications::capture::SavedFile, search::catalogue::FileIdentity};
use enzimos_shell::i18n::tr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Recording stops when less than this is free where it is written.
pub const MIN_FREE_BYTES: u64 = 1 << 30;

pub struct Recording {
    // Taken by `stop`; still present on drop when the recording was never stopped.
    child: Option<std::process::Child>,
    errors: std::sync::mpsc::Receiver<String>,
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
    let (send, errors) = std::sync::mpsc::channel();
    let pipe = std::io::pipe().and_then(|(reader, writer)| {
        std::thread::Builder::new()
            .name("recorder-errors".into())
            .spawn(move || {
                let _ = send.send(encoder_errors(reader));
            })?;
        Ok(writer)
    });
    command
        .args(arguments(
            target,
            preferences,
            mix.as_ref().map(|mix| mix.name.as_str()),
        ))
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(pipe.map_or_else(|_| std::process::Stdio::null(), std::process::Stdio::from));
    match spawn_bound(command) {
        Ok(child) => Ok(Recording {
            errors,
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
    // Match the RGB conversion to the encoder tags. The default conversion
    // can put limited-range samples in a stream marked full range.
    args.extend([
        "-F".into(),
        "scale=in_range=full:out_range=tv:out_color_matrix=bt709".into(),
        "-x".into(),
        "yuv420p".into(),
    ]);
    for param in [
        "color_range=tv",
        "colorspace=bt709",
        "color_primaries=bt709",
        "color_trc=iec61966-2-1",
    ] {
        args.extend(["-p".into(), param.into()]);
    }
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
    pub fn disk_low(path: &Path) -> bool {
        path.parent()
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
        let ending = finish(
            child,
            file,
            self.path.clone(),
            Duration::from_secs(5),
            &self.errors,
        );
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

// Encoder output can contain paths and titles. Only fixed diagnostic phrases may reach the journal.
fn encoder_errors(input: impl std::io::Read) -> String {
    use std::io::Read;
    const CAUSES: &[&str] = &[
        "No space left on device",
        "Permission denied",
        "Input/output error",
        "Broken pipe",
        "Cannot allocate memory",
        "Invalid argument",
        "Connection refused",
        "Connection terminated",
        "Failed to copy frame too many times",
        "Failed to copy frame",
        "Failed to create dmabuf",
        "Failed to map bo",
        "Failed to allocate frame",
        "Failed to open audio stream",
        "Failed to connect to PulseAudio",
        "Failed to read from PulseAudio stream",
        "pipewire: core error",
        "Failed to open stream",
        "avcodec_open2 failed",
        "avio_open failed",
        "Failed to write file header",
        "Failed to configure graph filter",
        "Error while feeding the filtergraph",
        "error sending a frame for encoding",
        "error during encoding",
        "Wayland connection broke",
        "protocol error",
        "failed",
        "error",
        "Failed",
        "Error",
    ];
    let mut tail = std::collections::VecDeque::new();
    let mut line = Vec::with_capacity(1024);
    for byte in std::io::BufReader::new(input)
        .bytes()
        .map_while(Result::ok)
        .chain(*b"\n")
    {
        if byte == b'\n' || byte == b'\r' {
            let text = String::from_utf8_lossy(&line);
            if let Some(&cause) = CAUSES.iter().find(|cause| text.contains(*cause))
                && tail.back() != Some(&cause)
            {
                if tail.len() == 4 {
                    tail.pop_front();
                }
                tail.push_back(cause);
            }
            line.clear();
        } else if line.len() < 1024 {
            line.push(byte);
        }
    }
    tail.make_contiguous().join(" | ")
}

fn finish(
    mut child: std::process::Child,
    file: File,
    path: PathBuf,
    patience: Duration,
    errors: &std::sync::mpsc::Receiver<String>,
) -> Ending {
    let unexpected = !matches!(child.try_wait(), Ok(None));
    if let Ok(pid) = i32::try_from(child.id())
        && let Some(pid) = rustix::process::Pid::from_raw(pid)
        && !unexpected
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
    if unexpected || !status.is_some_and(|s| s.success()) {
        let exit = status.map_or_else(|| "stop timed out".into(), |s| s.to_string());
        let tail = errors
            .recv_timeout(Duration::from_millis(100))
            .unwrap_or_default();
        let message = format!(
            "PRIORITY=4\nSYSLOG_IDENTIFIER=enzimos-shell\nMESSAGE=Screen recorder {exit} {tail}\n"
        );
        if let Ok(socket) = std::os::unix::net::UnixDatagram::unbound() {
            let _ = socket.set_nonblocking(true);
            let _ = socket.send_to(message.as_bytes(), "/run/systemd/journal/socket");
        }
    }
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
    if !playable(&path) {
        return failed();
    }
    let saved = SavedFile::new(path, identity, tr("shell-recording-could-not-be-opened"));
    if status.is_some_and(|status| status.success()) {
        Ending::Saved(saved)
    } else {
        Ending::Incomplete(saved)
    }
}

// Whether a player can open the file. An encoder that died leaves an MP4 without the
// index it writes last; Matroska and WebM play as far as they got.
fn playable(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    const MATROSKA: [u8; 4] = [0x1a, 0x45, 0xdf, 0xa3];
    const CLUSTER: [u8; 4] = [0x1f, 0x43, 0xb6, 0x75];
    let read = || -> std::io::Result<bool> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut start = Vec::new();
        file.by_ref().take(1 << 20).read_to_end(&mut start)?;
        if start.starts_with(&MATROSKA) {
            return Ok(start.windows(4).any(|bytes| bytes == CLUSTER));
        }
        let mut at = 0_u64;
        while at < length {
            let mut header = [0; 16];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut header[..8])?;
            let mut size = u64::from(u32::from_be_bytes([
                header[0], header[1], header[2], header[3],
            ]));
            if size == 1 {
                file.read_exact(&mut header[8..])?;
                size = u64::from_be_bytes(header[8..].try_into().unwrap_or_default());
            }
            let Some(end) = at
                .checked_add(size)
                .filter(|end| size >= 8 && *end <= length)
            else {
                return Ok(false);
            };
            if &header[4..8] == b"moov" {
                return Ok(true);
            }
            at = end;
        }
        Ok(false)
    };
    read().unwrap_or(false)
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

/// Isolate statvfs on remote or unavailable mounts from the event loop.
pub async fn probe_disk(probe: impl FnOnce() -> bool + Send + 'static) -> bool {
    tokio::task::spawn_blocking(probe).await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_diagnostics_keep_only_recent_causes() {
        let input = format!(
            "Permission denied\n{}\nFailed to copy frame\nFailed to copy frame\nerror during encoding: Confidential\navio_open failed: /home/private.mov\nwrite: No space left on device",
            "x".repeat(8192)
        );
        assert_eq!(
            encoder_errors(input.as_bytes()),
            "Failed to copy frame | error during encoding | avio_open failed | No space left on device"
        );
    }

    fn finish_fake_encoder(script: &str, path: PathBuf, patience: Duration) -> Ending {
        let file = File::create_new(&path).unwrap();
        let child = std::process::Command::new("sh")
            .args(["-c", script, "fake-encoder"])
            .arg(&path)
            .spawn()
            .unwrap();
        // Let the shell install its traps before it is signalled.
        std::thread::sleep(Duration::from_millis(200));
        finish(child, file, path, patience, &std::sync::mpsc::channel().1)
    }

    #[test]
    fn recording_behaviour() {
        {
            let tools = tempfile::tempdir().unwrap();
            let tool = tools.path().join("pactl");
            let script = |body: &str| {
                crate::test_files::write_executable(&tool, format!("#!/bin/sh\n{body}\n"), 0o700);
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
                    r#"trap 'printf "\0\0\0\10moov" >> "$1"; exit 0' INT; printf "\0\0\0\10ftyp" > "$1"; while :; do sleep 0.05; done"#,
                    path("clean.mp4"),
                    Duration::from_secs(3),
                ),
                Ending::Saved(_)
            ));
            assert!(matches!(
                finish_fake_encoder(
                    r#"printf "\0\0\0\10ftyp\0\0\0\10moov" > "$1"; exit 3"#,
                    path("failed.mp4"),
                    Duration::from_secs(3),
                ),
                Ending::Incomplete(_)
            ));
            let started = Instant::now();
            assert!(matches!(
                finish_fake_encoder(
                    r#"trap '' INT; printf "\0\0\0\10ftyp" > "$1"; while :; do sleep 0.05; done"#,
                    path("stuck.mp4"),
                    Duration::from_millis(400),
                ),
                Ending::Failed(_)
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
        crate::test_files::write_executable(path, format!("#!/bin/sh\n{body}\n"), 0o700);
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
}
