//! Hands-free voice mode. The Shell is the body: it owns the consented
//! desktop control lease, keyboard and pointer input, window operations,
//! screen frames and the pill. A per-user agent process is the brain: it
//! listens, observes and plans, and asks the Shell for each action over a
//! private socket pair. Off until turned on; Stop, the control indicator and
//! Super+Esc end it.
use super::{
    Compositor,
    broker::{self, Cancel, Slot, VoiceCommand},
    report,
};
use crate::search::{Target, catalogue};
use serde_json::{Value, json};
use std::{
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    rc::Rc,
    sync::OnceLock,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::{mpsc, oneshot, watch},
};

pub(super) const SESSION: &str = "handsfree";
/// Requests and replies are single JSON lines; frames travel as file paths.
const LINE: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Off,
    Starting,
    Listening,
    Heard,
    Working,
    Done,
    Held,
    Confirm,
}

impl Phase {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "starting" => Self::Starting,
            "listening" => Self::Listening,
            "heard" => Self::Heard,
            "working" => Self::Working,
            "done" => Self::Done,
            "held" => Self::Held,
            "confirm" => Self::Confirm,
            _ => return None,
        })
    }
}

/// What the hands-free pill shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    /// The main line: current step, question or state.
    pub text: String,
    /// The secondary line: consequence or what to do next.
    pub detail: String,
    /// The user's request for the current task.
    pub request: String,
    /// Live transcription while listening.
    pub partial: String,
    pub step: u16,
    pub steps_total: u16,
    pub plan_next: Vec<String>,
    /// An utterance just taken as a correction to the running task.
    pub steer: String,
    /// The verb on the confirm button, such as Send or Delete.
    pub confirm_verb: String,
    /// Whether hands-free is still on in the held state.
    pub recoverable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    On,
    Off,
    Toggle,
    Confirm(bool),
    /// Text handed to the agent as if it had been heard (diagnostics and benchmarks).
    Say(String),
}

static CONTROL: OnceLock<mpsc::UnboundedSender<Control>> = OnceLock::new();
static STATUS: OnceLock<watch::Sender<Status>> = OnceLock::new();

fn status() -> &'static watch::Sender<Status> {
    STATUS.get_or_init(|| watch::channel(Status::default()).0)
}

/// Pill updates, starting with the current state.
#[must_use]
pub fn subscribe() -> watch::Receiver<Status> {
    status().subscribe()
}

/// Turns hands-free mode on or off, or answers its confirmation.
pub fn send(control: Control) {
    if let Some(sender) = CONTROL.get() {
        let _ = sender.send(control);
    }
}

fn show(phase: Phase, text: impl Into<String>, detail: impl Into<String>) {
    status().send_replace(Status {
        phase,
        text: text.into(),
        detail: detail.into(),
        ..Status::default()
    });
}

pub(super) fn spawn(compositor: Compositor, root: Rc<PathBuf>, slot: Slot) {
    let (sender, receiver) = mpsc::unbounded_channel();
    if CONTROL.set(sender).is_err() {
        return;
    }
    tokio::task::spawn_local(shortcut(compositor.clone()));
    tokio::task::spawn_local(control_socket(compositor.clone()));
    tokio::task::spawn_local(run(compositor, root, slot, receiver));
}

/// Keeps Super+Shift+H bound to the toggle; a configuration reload drops it.
async fn shortcut(compositor: Compositor) {
    const BIND: &str = "if enzui_handsfree_bound == nil then hl.bind(\"SUPER + SHIFT + H\", function() hl.dispatch(hl.dsp.event(\"enzui-command:handsfree-toggle\")) end); enzui_handsfree_bound = true end; return \"ok\"";
    tokio::time::sleep(Duration::from_secs(3)).await;
    loop {
        let _ = compositor.request(&["eval", BIND]).await;
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

/// Opens AI gateway connections for the agent, one per byte it sends, and passes each over `channel`.
///
/// The gateway sees the Shell as the peer of these connections, which is what lets it trust their hands-free
/// tag and apply the hands-free provider choice and consent. Ends when the agent closes its end.
fn ai_connections(channel: &std::os::unix::net::UnixStream) {
    use std::io::Read;
    let mut byte = [0u8; 1];
    while matches!((&*channel).read(&mut byte), Ok(1)) {
        let socket = runtime_path("enzimos-ai-gateway").map(|folder| folder.join("service.sock"));
        let connection = socket.and_then(|path| std::os::unix::net::UnixStream::connect(path).ok());
        let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = rustix::net::SendAncillaryBuffer::new(&mut space);
        let fds;
        let sent = if let Some(connection) = &connection {
            fds = [std::os::fd::AsFd::as_fd(connection)];
            control.push(rustix::net::SendAncillaryMessage::ScmRights(&fds));
            rustix::net::sendmsg(channel, &[std::io::IoSlice::new(b"c")], &mut control, rustix::net::SendFlags::empty())
        } else {
            // No gateway: answer without a connection so the agent can say so.
            rustix::net::sendmsg(channel, &[std::io::IoSlice::new(b"n")], &mut control, rustix::net::SendFlags::empty())
        };
        if sent.is_err() {
            return;
        }
    }
}

fn runtime_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|runtime| runtime.join(name))
}

/// `$XDG_RUNTIME_DIR/enzui-handsfree.sock`: one line of on, off, toggle,
/// yes, no, status or `say TEXT` from a process of this user; replies with
/// the status.
async fn control_socket(compositor: Compositor) {
    let Some(path) = runtime_path("enzui-handsfree.sock") else {
        return;
    };
    let uid = rustix::process::getuid().as_raw();
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        use std::os::unix::fs::FileTypeExt;
        if !meta.file_type().is_socket()
            || meta.uid() != uid
            || UnixStream::connect(&path).await.is_ok()
        {
            return;
        }
        let _ = std::fs::remove_file(&path);
    }
    let Ok(listener) = tokio::net::UnixListener::bind(&path) else {
        return;
    };
    let _ = std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        if stream.peer_cred().ok().map(|c| c.uid()) != Some(uid) {
            continue;
        }
        let compositor = compositor.clone();
        tokio::task::spawn_local(async move {
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            if tokio::time::timeout(
                Duration::from_secs(2),
                (&mut stream).take(2048).read_line(&mut line),
            )
            .await
            .is_err()
            {
                return;
            }
            let line = line.trim();
            if line == "windows" {
                // Read-only window list for diagnostics and benchmark checks.
                let clients = compositor.request(&["-j", "clients"]).await.unwrap_or_default();
                let clients: Value = serde_json::from_str(&clients).unwrap_or(Value::Null);
                let summary: Vec<Value> = clients
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .filter(|c| c["mapped"] != false)
                    .map(|c| json!({"class": c["class"], "title": c["title"], "at": c["at"], "size": c["size"],
                                    "floating": c["floating"], "fullscreen": c["fullscreen"],
                                    "focus_history": c["focusHistoryID"], "workspace": c["workspace"]["id"]}))
                    .collect();
                let _ = stream
                    .get_mut()
                    .write_all(format!("{}\n", json!(summary)).as_bytes())
                    .await;
                return;
            }
            match line {
                "on" => send(Control::On),
                "off" => send(Control::Off),
                "toggle" => send(Control::Toggle),
                "yes" => send(Control::Confirm(true)),
                "no" => send(Control::Confirm(false)),
                _ => {
                    if let Some(text) = line.strip_prefix("say ").map(str::trim)
                        && !text.is_empty()
                        && !text.chars().any(char::is_control)
                    {
                        send(Control::Say(text.to_owned()));
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            let current = status().borrow().clone();
            let reply = json!({"phase": format!("{:?}", current.phase).to_lowercase(), "text": current.text, "detail": current.detail});
            let _ = stream
                .get_mut()
                .write_all(format!("{reply}\n").as_bytes())
                .await;
        });
    }
}

/// Waits for Off; returns false when the controls are gone.
async fn wait_for_off(controls: &mut mpsc::UnboundedReceiver<Control>) -> bool {
    loop {
        match controls.recv().await {
            Some(Control::Off | Control::Toggle) => return true,
            Some(_) => {}
            None => return false,
        }
    }
}

async fn hold_then_off(
    controls: &mut mpsc::UnboundedReceiver<Control>,
    text: impl Into<String>,
    detail: impl Into<String>,
) {
    show(Phase::Held, text, detail);
    let _ = tokio::time::timeout(Duration::from_secs(4), wait_for_off(controls)).await;
}

fn agent_executable() -> Option<PathBuf> {
    // The packaged agent, owned by root, comes first; a per-user copy is only for development.
    let system = PathBuf::from("/usr/lib/enzimos-handsfree/agent");
    if let Ok(meta) = std::fs::metadata(&system)
        && meta.is_file()
        && meta.uid() == 0
        && meta.mode() & 0o022 == 0
        && meta.mode() & 0o100 != 0
    {
        return Some(system);
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))?;
    let path = base.join("enzimos-handsfree/agent");
    let meta = std::fs::metadata(&path).ok()?;
    // The agent receives desktop input rights, so only this user may change it.
    (meta.is_file()
        && meta.uid() == rustix::process::getuid().as_raw()
        && meta.mode() & 0o022 == 0
        && meta.mode() & 0o100 != 0)
        .then_some(path)
}

async fn run(
    compositor: Compositor,
    root: Rc<PathBuf>,
    slot: Slot,
    mut controls: mpsc::UnboundedReceiver<Control>,
) {
    loop {
        show(Phase::Off, "", "");
        loop {
            match controls.recv().await {
                Some(Control::On | Control::Toggle) => break,
                Some(_) => {}
                None => return,
            }
        }
        if !crate::handsfree_config::load().enabled {
            hold_then_off(
                &mut controls,
                "Hands-free is off",
                "Turn it on in Settings › Hands-free",
            )
            .await;
            continue;
        }
        let Some(executable) = agent_executable() else {
            hold_then_off(
                &mut controls,
                "Hands-free isn't installed",
                "The hands-free agent is missing",
            )
            .await;
            continue;
        };
        let (ours, theirs) = match std::os::unix::net::UnixStream::pair() {
            Ok(pair) => pair,
            Err(_) => continue,
        };
        let socket = std::os::fd::OwnedFd::from(theirs);
        let Ok(output) = socket.try_clone() else {
            continue;
        };
        // A second pair carries AI gateway connections, opened by the Shell for the agent (see `ai_connections`).
        let Ok((ai_ours, ai_theirs)) = std::os::unix::net::UnixStream::pair() else {
            continue;
        };
        if rustix::io::fcntl_setfd(&ai_theirs, rustix::io::FdFlags::empty()).is_err() {
            continue;
        }
        let child = tokio::process::Command::new(&executable)
            .stdin(std::process::Stdio::from(socket))
            .stdout(std::process::Stdio::from(output))
            .stderr(std::process::Stdio::inherit())
            .env("ENZIMOS_HANDSFREE_AI_FD", std::os::fd::AsRawFd::as_raw_fd(&ai_theirs).to_string())
            .kill_on_drop(true)
            .spawn();
        drop(ai_theirs);
        std::thread::spawn(move || ai_connections(&ai_ours));
        let (Ok(mut child), Ok(ours)) = (child, UnixStream::from_std({
            let _ = ours.set_nonblocking(true);
            ours
        })) else {
            hold_then_off(&mut controls, "Hands-free couldn't start", "").await;
            continue;
        };
        show(Phase::Starting, "Starting hands-free", "");
        let mut session = Session {
            compositor: compositor.clone(),
            root: Rc::clone(&root),
            slot: Rc::clone(&slot),
            lease: None,
            frames: 0,
        };
        let ending = session.serve(ours, &mut controls, &mut child).await;
        if let Some((_, cancel)) = session.lease.take() {
            cancel.revoke();
        }
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        if let Some(reason) = ending {
            hold_then_off(&mut controls, reason, "Hands-free is off").await;
        }
    }
}

struct Session {
    compositor: Compositor,
    root: Rc<PathBuf>,
    slot: Slot,
    lease: Option<(mpsc::Sender<VoiceCommand>, Cancel)>,
    frames: u64,
}

impl Session {
    /// Serves the agent until Off, the agent exits or the lease is revoked;
    /// returns why when it ended on its own.
    async fn serve(
        &mut self,
        socket: UnixStream,
        controls: &mut mpsc::UnboundedReceiver<Control>,
        child: &mut tokio::process::Child,
    ) -> Option<String> {
        let (read, mut write) = socket.into_split();
        let (requests, mut incoming) = mpsc::channel::<Vec<u8>>(4);
        let reader = tokio::task::spawn_local(async move {
            let mut lines = BufReader::new(read);
            loop {
                let mut line = Vec::new();
                match (&mut lines).take(LINE).read_until(b'\n', &mut line).await {
                    Ok(n) if n > 0 && line.ends_with(b"\n") => {
                        if requests.send(line).await.is_err() {
                            return;
                        }
                    }
                    _ => return,
                }
            }
        });
        let _reader = AbortOnDrop(reader);
        loop {
            tokio::select! {
                biased;
                control = controls.recv() => match control {
                    Some(Control::Off | Control::Toggle) | None => {
                        let _ = write_line(&mut write, &json!({"event":"stop"})).await;
                        let _ = tokio::time::timeout(Duration::from_millis(800), child.wait()).await;
                        return None;
                    }
                    Some(Control::Confirm(yes)) => {
                        let _ = write_line(&mut write, &json!({"event":"confirm","yes":yes})).await;
                    }
                    Some(Control::Say(text)) => {
                        let _ = write_line(&mut write, &json!({"event":"say","text":text})).await;
                    }
                    Some(Control::On) => {}
                },
                () = revoked(self.lease.as_ref().map(|(_, cancel)| cancel.clone())) => {
                    self.lease = None;
                    let _ = write_line(&mut write, &json!({"event":"lease_ended"})).await;
                    let _ = tokio::time::timeout(Duration::from_millis(800), child.wait()).await;
                    return Some("Desktop control was turned off".into());
                }
                _ = child.wait() => return Some("Hands-free stopped".into()),
                line = incoming.recv() => {
                    let Some(line) = line else {
                        return Some("Hands-free stopped".into());
                    };
                    let Ok(request) = serde_json::from_slice::<Value>(&line) else {
                        return Some("Hands-free sent an invalid request".into());
                    };
                    // A slow request (the consent prompt) still yields to Stop.
                    let (stop, stopped) = oneshot::channel::<()>();
                    let handled = self.handle(&request, stopped);
                    tokio::pin!(handled);
                    let mut stop = Some(stop);
                    let reply = loop {
                        tokio::select! {
                            biased;
                            control = controls.recv() => match control {
                                Some(Control::Off | Control::Toggle) | None => {
                                    if let Some(stop) = stop.take() { let _ = stop.send(()); }
                                    let _ = (&mut handled).await;
                                    let _ = write_line(&mut write, &json!({"event":"stop"})).await;
                                    return None;
                                }
                                Some(Control::Confirm(yes)) => {
                                    let _ = write_line(&mut write, &json!({"event":"confirm","yes":yes})).await;
                                }
                                Some(Control::Say(text)) => {
                                    let _ = write_line(&mut write, &json!({"event":"say","text":text})).await;
                                }
                                Some(Control::On) => {}
                            },
                            reply = &mut handled => break reply,
                        }
                    };
                    let mut reply = match reply {
                        Ok(value) => json!({"ok": true, "result": value}),
                        Err(error) => json!({"ok": false, "error": error}),
                    };
                    reply["id"] = request["id"].clone();
                    if write_line(&mut write, &reply).await.is_err() {
                        return Some("Hands-free stopped".into());
                    }
                }
            }
        }
    }

    async fn handle(&mut self, request: &Value, stop: oneshot::Receiver<()>) -> Result<Value, String> {
        let text = |key: &str| request[key].as_str().unwrap_or_default().to_owned();
        match request["op"].as_str().unwrap_or_default() {
            "status" => {
                let phase = Phase::parse(&text("phase")).ok_or("unknown phase")?;
                let bounded = |value: String, limit: usize| {
                    value.chars().filter(|c| !c.is_control()).take(limit).collect::<String>()
                };
                let number = |key: &str| request[key].as_u64().map_or(0, |n| n.min(999) as u16);
                status().send_replace(Status {
                    phase,
                    text: bounded(text("text"), 160),
                    detail: bounded(text("detail"), 200),
                    request: bounded(text("request"), 200),
                    partial: bounded(text("partial"), 200),
                    step: number("step"),
                    steps_total: number("steps_total"),
                    plan_next: request["plan_next"]
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .take(2)
                                .map(|item| bounded(item.to_owned(), 40))
                                .collect()
                        })
                        .unwrap_or_default(),
                    steer: bounded(text("steer"), 120),
                    confirm_verb: bounded(text("confirm_verb"), 16),
                    recoverable: request["recoverable"].as_bool().unwrap_or(true),
                });
                Ok(Value::Null)
            }
            "lease" => {
                if self.lease.as_ref().is_some_and(|(_, cancel)| cancel.allowed()) {
                    return Ok(json!({"active": true}));
                }
                show(
                    Phase::Starting,
                    "Allow desktop control to start hands-free",
                    "Hands-free types, clicks and scrolls only after you allow it",
                );
                let stopped = async {
                    let _ = stop.await;
                };
                match broker::voice_lease(&self.compositor, &self.slot, stopped).await {
                    Ok(lease) => {
                        self.lease = Some(lease);
                        Ok(json!({"active": true}))
                    }
                    Err(failure) => {
                        report(failure);
                        Err("Desktop control wasn't allowed".into())
                    }
                }
            }
            "input" => {
                let tool = match request["tool"].as_str().unwrap_or_default() {
                    "computer_move" => "computer_move",
                    "computer_click" => "computer_click",
                    "computer_double_click" => "computer_double_click",
                    "computer_right_click" => "computer_right_click",
                    "computer_drag" => "computer_drag",
                    "computer_scroll" => "computer_scroll",
                    "computer_key" => "computer_key",
                    "computer_type" => "computer_type",
                    _ => return Err("unknown input".into()),
                };
                if matches!(tool, "computer_key" | "computer_type") {
                    self.check_keyboard_target().await?;
                }
                self.input(tool, request["arguments"].clone()).await.map(|()| Value::Null)
            }
            "windows" => self.windows().await,
            "window" => self.window(request).await.map(|()| Value::Null),
            "pill" => self.place_pill(request).await.map(|()| Value::Null),
            "apps" => Ok(json!(installed_apps(&self.root).await.into_iter().map(|(title, _)| title).collect::<Vec<_>>())),
            "open" => self.open(&text("app")).await.map(|()| Value::Null),
            "capture" => self.capture(request).await,
            _ => Err("unknown request".into()),
        }
    }

    async fn input(&self, tool: &'static str, arguments: Value) -> Result<(), String> {
        let Some((commands, cancel)) = &self.lease else {
            return Err("Desktop control isn't active".into());
        };
        if !cancel.allowed() {
            return Err("Desktop control was turned off".into());
        }
        let (reply, answer) = oneshot::channel();
        commands
            .send(VoiceCommand {
                tool,
                arguments,
                reply,
            })
            .await
            .map_err(|_| "Desktop control ended")?;
        match tokio::time::timeout(Duration::from_secs(5), answer).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err("The input was refused (bounds or keyboard layout)".into()),
            _ => Err("Desktop control ended".into()),
        }
    }

    /// Keys and text never go to a terminal, where they could run commands.
    async fn check_keyboard_target(&self) -> Result<(), String> {
        let active = self.compositor.request(&["-j", "activewindow"]).await?;
        let active: Value = serde_json::from_str(&active).map_err(|_| "No window is focused")?;
        let class = active["class"].as_str().unwrap_or_default().to_lowercase();
        if class.is_empty() {
            return Err("No app window is focused".into());
        }
        if ["terminal", "foot", "kitty", "alacritty", "konsole", "xterm", "console"]
            .iter()
            .any(|name| class.contains(name))
        {
            return Err("Hands-free doesn't type into terminals".into());
        }
        Ok(())
    }

    async fn windows(&self) -> Result<Value, String> {
        let shell = u64::from(std::process::id());
        let clients: Value = serde_json::from_str(&self.compositor.request(&["-j", "clients"]).await?)
            .map_err(|_| "invalid window list")?;
        let monitors: Value = serde_json::from_str(&self.compositor.request(&["-j", "monitors"]).await?)
            .map_err(|_| "invalid monitor list")?;
        let active: Value = serde_json::from_str(&self.compositor.request(&["-j", "activewindow"]).await?)
            .unwrap_or(Value::Null);
        let windows: Vec<Value> = clients
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter(|client| client["pid"].as_u64() != Some(shell) && client["mapped"] != false && client["hidden"] != true)
            .take(64)
            .map(|client| {
                json!({
                    "address": client["address"], "pid": client["pid"], "class": client["class"],
                    "title": client["title"], "at": client["at"], "size": client["size"],
                    "workspace": client["workspace"]["id"], "floating": client["floating"],
                    "fullscreen": client["fullscreen"], "stable_id": client["stableId"],
                    "focus_history": client["focusHistoryID"],
                    "focused": client["address"] == active["address"],
                })
            })
            .collect();
        let monitors: Vec<Value> = monitors
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|monitor| {
                json!({
                    "name": monitor["name"], "x": monitor["x"], "y": monitor["y"],
                    "width": monitor["width"], "height": monitor["height"], "scale": monitor["scale"],
                    "transform": monitor["transform"], "focused": monitor["focused"],
                    "workspace": monitor["activeWorkspace"]["id"],
                })
            })
            .collect();
        // The agent paints its own status pill out of the frames it reads.
        let own: Vec<Value> = clients
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter(|client| client["pid"].as_u64() == Some(shell) && client["class"] == "dev.enzui.HandsFree")
            .filter(|client| client["mapped"] != false && client["hidden"] != true)
            .map(|client| json!({"at": client["at"], "size": client["size"]}))
            .collect();
        Ok(json!({"windows": windows, "monitors": monitors, "own": own}))
    }

    /// Focus, move, resize, maximize, fullscreen, float or close one app window.
    async fn window(&self, request: &Value) -> Result<(), String> {
        let address = request["address"].as_str().unwrap_or_default();
        if !address.starts_with("0x") || address.len() > 24 || !address[2..].chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid window".into());
        }
        let shell = std::process::id();
        let number = |key: &str| request[key].as_i64().filter(|value| (-20_000..=20_000).contains(value));
        let action = match request["action"].as_str().unwrap_or_default() {
            "focus" => "hl.dispatch(hl.dsp.focus({window=w}));hl.dispatch(hl.dsp.window.alter_zorder({window=w,mode=\"top\"}))".to_owned(),
            "close" => "hl.dispatch(hl.dsp.focus({window=w}));hl.dispatch(hl.dsp.window.close())".to_owned(),
            "fullscreen" => "hl.dispatch(hl.dsp.focus({window=w}));hl.dispatch(hl.dsp.window.fullscreen())".to_owned(),
            "maximize" => "hl.dispatch(hl.dsp.focus({window=w}));hl.dispatch(hl.dsp.window.fullscreen({mode=\"maximized\"}))".to_owned(),
            "float" => "hl.dispatch(hl.dsp.focus({window=w}));hl.dispatch(hl.dsp.window.float({action=\"toggle\"}))".to_owned(),
            "move" => {
                let (x, y) = number("x").zip(number("y")).ok_or("move needs x and y")?;
                format!("hl.dispatch(hl.dsp.window.move({{window=w,x={x},y={y}}}))")
            }
            "resize" => {
                let (x, y) = number("width").zip(number("height")).ok_or("resize needs width and height")?;
                if x < 120 || y < 80 {
                    return Err("too small".into());
                }
                format!("hl.dispatch(hl.dsp.window.resize({{window=w,x={x},y={y}}}))")
            }
            _ => return Err("unknown window action".into()),
        };
        let lua = format!(
            "local found=false;for _,w in ipairs(hl.get_windows()) do if w.mapped and w.address=={} and w.pid~={shell} then {action};found=true end end;return found and \"ok\" or \"missing\"",
            serde_json::to_string(address).map_err(|_| "invalid window")?,
        );
        if self.compositor.request(&["eval", &lua]).await?.trim() == "ok" {
            Ok(())
        } else {
            Err("That window is gone".into())
        }
    }

    /// Moves the status pill so it covers less of the window being worked in.
    async fn place_pill(&self, request: &Value) -> Result<(), String> {
        let number = |key: &str| request[key].as_i64().filter(|value| (-20_000..=20_000).contains(value));
        let (x, y) = number("x").zip(number("y")).ok_or("pill needs x and y")?;
        let lua = format!(
            "for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class==\"dev.enzui.HandsFree\" then hl.dispatch(hl.dsp.window.move({{window=w,x={x},y={y}}})) end end;return \"ok\"",
            std::process::id(),
        );
        self.compositor.request(&["eval", &lua]).await.map(|_| ())
    }

    async fn open(&self, app: &str) -> Result<(), String> {
        let wanted = app.trim().to_lowercase();
        if wanted.is_empty() || wanted.len() > 120 {
            return Err("invalid app".into());
        }
        let apps = installed_apps(&self.root).await;
        let exact: Vec<_> = apps.iter().filter(|(title, _)| title.to_lowercase() == wanted).collect();
        let found = if exact.len() == 1 {
            exact
        } else {
            apps.iter().filter(|(title, _)| title.to_lowercase().contains(&wanted)).collect()
        };
        let [(_, target)] = found.as_slice() else {
            return Err(format!("No single app is called {app}"));
        };
        self.compositor
            .execute_search_target(&self.root, target.clone())
            .await
            .map_err(|_| "The app didn't start".into())
    }

    /// One frame of an output, or of one window's own content, as JPEG in a
    /// private runtime folder, with where it came from.
    async fn capture(&mut self, request: &Value) -> Result<Value, String> {
        let tools = crate::system_controls::SystemControls::from_environment();
        let grim = tools.tool("grim").ok_or("grim is not installed")?;
        let folder = runtime_path("enzui-handsfree").ok_or("no runtime folder")?;
        std::fs::create_dir_all(&folder).map_err(|_| "no frame folder")?;
        std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .map_err(|_| "no frame folder")?;
        let scale = request["scale"].as_f64().filter(|s| (0.1..=1.0).contains(s)).unwrap_or(0.5);
        let mut arguments: Vec<String> = vec!["-t".into(), "jpeg".into(), "-q".into(), "82".into(), "-s".into(), format!("{scale}")];
        let source = if let Some(window) = request["stable_id"].as_str() {
            if window.is_empty() || window.len() > 64 || !window.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err("invalid window".into());
            }
            arguments.extend(["-T".into(), window.into()]);
            json!({"window": window})
        } else {
            let output = request["output"].as_str().unwrap_or_default().to_owned();
            let output = if output.is_empty() {
                let monitors: Value = serde_json::from_str(&self.compositor.request(&["-j", "monitors"]).await?)
                    .map_err(|_| "invalid monitor list")?;
                monitors
                    .as_array()
                    .and_then(|list| list.iter().find(|m| m["focused"] == true).or_else(|| list.first()))
                    .and_then(|m| m["name"].as_str())
                    .ok_or("no output")?
                    .to_owned()
            } else {
                output
            };
            if output.len() > 64 || output.starts_with('-') || output.starts_with("ENZREMOTE-") || output.chars().any(char::is_control) {
                return Err("invalid output".into());
            }
            arguments.extend(["-o".into(), output.clone()]);
            json!({"output": output})
        };
        self.frames += 1;
        let path = folder.join(format!("frame-{}.jpg", self.frames % 8));
        let _ = std::fs::remove_file(&path);
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| "cannot write frame")?;
        let announced = grim.clone();
        tokio::task::spawn_blocking(move || crate::compositor::announce_capture(&announced))
            .await
            .map_err(|_| "capture refused")??;
        let started = std::time::Instant::now();
        let status = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::process::Command::new(&grim)
                .args(&arguments)
                .arg("-")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::from(file))
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await
        .map_err(|_| "capture timed out")?
        .map_err(|_| "capture failed")?;
        if !status.success() {
            return Err("capture failed".into());
        }
        Ok(json!({
            "path": path, "scale": scale, "source": source,
            "captured_ms": started.elapsed().as_millis(),
            "unix_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()),
        }))
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn revoked(cancel: Option<Cancel>) {
    match cancel {
        Some(cancel) => {
            let _ = cancel.revoked().await;
        }
        None => std::future::pending().await,
    }
}

async fn write_line<W: tokio::io::AsyncWrite + Unpin>(writer: &mut W, value: &Value) -> std::io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    writer.write_all(line.as_bytes()).await
}

async fn installed_apps(root: &Path) -> Vec<(String, Target)> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut apps: Vec<(String, Target)> = catalogue::scan(&root, &catalogue::directories())
            .into_iter()
            .filter_map(|item| match item.target? {
                target @ Target::App(_) => Some((item.title, target)),
                _ => None,
            })
            .collect();
        apps.sort_by(|a, b| a.0.cmp(&b.0));
        apps.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
        apps.truncate(120);
        apps
    })
    .await
    .unwrap_or_default()
}
