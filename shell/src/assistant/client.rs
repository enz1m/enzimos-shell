//! One-connection-per-request harness client; a streamed turn retains its connection until
//! completion.

use enzimos_shell::agent_harness::{self, ApprovalMode};
use enzimos_shell::ai_readiness::Readiness;
use enzimos_shell::i18n::tr;
use enzimos_shell::local_ai;
use enzimos_shell::tr;
use iced::futures::SinkExt;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;

use super::{Screenshots, models::Choice};

const MAX_FRAME: usize = 1 << 20;

fn mock() -> bool {
    std::env::var_os("ENZUI_AGENT_MOCK").is_some()
}

fn socket() -> Option<PathBuf> {
    std::env::var_os("ENZUI_AGENT_SOCKET")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            if mock() {
                enzimos_shell::agent_mock::socket_path()
            } else {
                agent_harness::socket_path()
            }
        })
}

fn owns_mock() -> bool {
    mock() && std::env::var_os("ENZUI_AGENT_SOCKET").is_none()
}

// The shell runs the harness user service, unless another socket was named.
fn owns_harness() -> bool {
    !mock() && std::env::var_os("ENZUI_AGENT_SOCKET").is_none()
}

/// The created chat and the exact settings used for its first request.
pub(super) type Opened = (String, Option<String>, String, Option<String>);

/// The AI for a new chat. One that was picked stays, else it is the one in
/// Settings, and nothing is sent while the composer still shows another.
pub(super) fn settled(choice: Choice, picked: bool, settings: Choice) -> Result<Choice, String> {
    if picked {
        return Ok(choice);
    }
    if settings.provider.is_empty() {
        return Err(tr("ai-chat-choose").to_owned());
    }
    if choice.provider.is_empty() {
        return Ok(settings);
    }
    if choice.provider != settings.provider {
        return Err(tr("shell-assistant-ai-changed").to_owned());
    }
    Ok(choice)
}

/// Open a session in the first folder configured in Settings › Agents.
pub(super) async fn open(
    mode: ApprovalMode,
    screenshots: Screenshots,
    choice: Choice,
    picked: bool,
    effort: Option<String>,
) -> Result<Opened, String> {
    if owns_harness() {
        ensure_harness().await?;
    }
    let mut fields = if socket() == agent_harness::socket_path() {
        tokio::task::spawn_blocking(move || {
            let config = agent_harness::load()?.unwrap_or_else(agent_harness::starter);
            let setup = agent_harness::summary(&config);
            let workspace = setup.roots.first().cloned();
            let asked = choice.provider.is_empty();
            let choice = settled(
                choice,
                picked,
                Choice {
                    provider: setup.provider,
                    model: setup.model,
                },
            )?;
            // The composer waits by itself; a question from Search didn't pass it.
            if asked && choice.provider == "local" {
                if enzimos_shell::ai_readiness::read() != Readiness::Ready {
                    return Err(tr("shell-assistant-getting-ready").to_owned());
                }
                if local_ai::read_inference().is_ok_and(|inference| inference.models.is_empty()) {
                    return Err(tr("ai-status-no-model").to_owned());
                }
            }
            // Resolve an automatic remote model only inside the provider the
            // composer displayed, even if Settings changed before this worker ran.
            let model = if choice.model.is_empty() && choice.provider != "local" {
                agent_harness::models(&setup.gateway, &choice.provider)?
                    .into_iter()
                    .next()
                    .ok_or_else(|| tr("shell-the-gateway-lists-no-models").to_owned())?
            } else {
                choice.model
            };
            let mut body = json!({"model": model, "provider": choice.provider});
            if let Some(workspace) = workspace {
                body["workspace"] = json!(workspace);
            }
            Ok::<_, String>(body)
        })
        .await
        .map_err(|_| tr("shell-a-new-chat-could-not-be-started").to_owned())??
    } else {
        let provider = if choice.provider.is_empty() {
            "local"
        } else {
            &choice.provider
        };
        json!({"provider": provider, "model": choice.model})
    };
    fields["approval_mode"] = json!(if mode == ApprovalMode::AllowAll {
        ApprovalMode::Ask.wire()
    } else {
        mode.wire()
    });
    fields["screenshots"] = json!(screenshots.wire());
    let provider = fields["provider"].as_str().map(str::to_owned);
    let model = fields["model"].as_str().unwrap_or_default().to_owned();
    if let Some(level) = &effort {
        fields["reasoning_effort"] = json!(level);
    }
    let created = request("session.create", fields).await?;
    let id = created["session_id"]
        .as_str()
        .or_else(|| created["id"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| tr("shell-a-new-chat-could-not-be-started").to_owned())?;
    if mode == ApprovalMode::AllowAll
        && let Err(error) = set_approval_mode(&id, mode).await
    {
        let _ = request("session.close", json!({"session_id": id})).await;
        return Err(error);
    }
    Ok((id, provider, model, effort))
}

pub(super) async fn set_approval_mode(id: &str, mode: ApprovalMode) -> Result<(), String> {
    let result = request(
        "session.set_approval_mode",
        json!({
            "session_id": id,
            "approval_mode": mode.wire(),
            "confirm_full_send": mode == ApprovalMode::AllowAll,
        }),
    )
    .await?;
    if result["approval_mode"] == mode.wire() {
        Ok(())
    } else {
        Err(tr("shell-agent-approval-mode-unavailable").into())
    }
}

/// The model a session uses, as the composer names it.
fn model_label() -> String {
    if mock() {
        return tr("shell-mock-agent").into();
    }
    if socket() != agent_harness::socket_path() {
        return String::new();
    }
    agent_harness::load()
        .ok()
        .flatten()
        .map(|config| agent_harness::summary(&config).model)
        .filter(|model| !model.is_empty())
        .unwrap_or_default()
}

/// A first configuration for the harness: local provider only, with no workspace folders.
fn first_configuration() -> Result<(), String> {
    agent_harness::ensure_starter_config()
}

async fn connect() -> Result<tokio::net::UnixStream, String> {
    let path = socket().ok_or_else(|| tr("shell-no-runtime-folder"))?;
    let stream = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::net::UnixStream::connect(&path),
    )
    .await
    .map_err(|_| tr("shell-the-assistant-service-did-not-answer"))?
    .map_err(|_| tr("shell-the-assistant-service-is-not-running").to_owned())?;
    let peer = stream
        .peer_cred()
        .map_err(|_| tr("shell-the-assistant-service-could-not-be-identified"))?;
    if peer.uid() != rustix::process::getuid().as_raw() {
        return Err(tr("shell-the-assistant-service-belongs-to-another-user").into());
    }
    Ok(stream)
}

fn frame(method: &str, fields: Value) -> Vec<u8> {
    let mut body = json!({"schema_version": 1, "method": method});
    for (key, value) in fields.as_object().into_iter().flatten() {
        body[key] = value.clone();
    }
    let mut raw = serde_json::to_vec(&body).unwrap_or_default();
    raw.push(b'\n');
    raw
}

#[derive(Clone, Debug)]
pub(crate) enum TurnError {
    Disconnected(&'static str),
    Rejected(String),
    PromptTooLong,
}

impl From<&'static str> for TurnError {
    fn from(error: &'static str) -> Self {
        Self::Rejected(error.to_owned())
    }
}

impl From<String> for TurnError {
    fn from(error: String) -> Self {
        Self::Rejected(error)
    }
}

impl TurnError {
    pub(super) fn text(self) -> String {
        match self {
            Self::Rejected(error) => error,
            Self::Disconnected(error) => error.to_owned(),
            Self::PromptTooLong => tr("shell-assistant-prompt-too-long").to_owned(),
        }
    }
}

async fn line(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Value, TurnError> {
    let mut line = Vec::new();
    reader
        .take(MAX_FRAME as u64 + 1)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| TurnError::Disconnected(tr("shell-the-assistant-connection-was-lost")))?;
    if line.is_empty() {
        return Err(TurnError::Disconnected(tr(
            "shell-the-assistant-service-closed-the-connection",
        )));
    }
    if line.len() > MAX_FRAME {
        return Err(tr("shell-the-assistant-service-sent-too-much-at-once").into());
    }
    if !line.ends_with(b"\n") {
        return Err(TurnError::Disconnected(tr(
            "shell-the-assistant-connection-was-lost",
        )));
    }
    serde_json::from_slice(&line)
        .map_err(|_| tr("shell-the-assistant-service-sent-an-unknown-frame").into())
}

pub(super) async fn request(method: &'static str, fields: Value) -> Result<Value, String> {
    let mut stream = connect().await?;
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stream.write_all(&frame(method, fields)),
    )
    .await
    .map_err(|_| tr("shell-the-assistant-service-did-not-answer"))?
    .map_err(|_| tr("shell-the-assistant-service-did-not-accept-the-request"))?;
    let mut reader = tokio::io::BufReader::new(stream);
    let reply = tokio::time::timeout(std::time::Duration::from_secs(15), line(&mut reader))
        .await
        .map_err(|_| tr("shell-the-assistant-service-did-not-answer"))?
        .map_err(TurnError::text)?;
    match reply["ok"].as_bool() {
        Some(true) => Ok(reply["result"].clone()),
        _ => Err(match reply["error"].as_str() {
            Some("prompt-too-long") => TurnError::PromptTooLong.text(),
            Some(error) => agent_harness::turn_error(error).unwrap_or_else(
                || tr!("shell-the-assistant-refused", "arg0" => error.chars().take(160).collect::<String>()),
            ),
            None => tr("shell-the-assistant-refused-the-request").to_owned(),
        }),
    }
}

pub(super) async fn warmup(session: Option<String>) {
    if mock() {
        return;
    }
    let exchange = async {
        let mut stream = connect().await?;
        stream
            .write_all(&frame("model.warmup", json!({"session_id": session})))
            .await
            .map_err(|error| error.to_string())?;
        line(&mut tokio::io::BufReader::new(stream))
            .await
            .map_err(TurnError::text)
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(45), exchange).await;
}

/// What a running turn reports.
#[derive(Clone, Debug)]
pub(crate) enum TurnEvent {
    Resumed(ApprovalMode, Screenshots),
    Event(Value),
    Finished(Result<String, TurnError>),
}

/// How long a turn may stay silent. An agent program can work for hours, and waits
/// for the user's answers as long as they need.
pub(super) fn turn_limit(provider: Option<&str>) -> Duration {
    let agent = provider.is_some_and(|id| enzimos_shell::agent_accounts::name(id).is_some());
    Duration::from_secs(if agent { 7 * 24 * 60 * 60 } else { 610 })
}

pub(super) fn turn(
    method: &'static str,
    mut payload: Value,
    originals: Vec<super::attachments::Attachment>,
    limit: Duration,
    cancelled: tokio::sync::oneshot::Receiver<()>,
) -> impl iced::futures::Stream<Item = TurnEvent> {
    iced::stream::channel(
        64,
        async move |mut output: iced::futures::channel::mpsc::Sender<TurnEvent>| {
            let exchange = async {
                if method == "turn.retry" {
                    let resumed = request(
                        "session.resume",
                        json!({"session_id": payload["session_id"]}),
                    )
                    .await?;
                    let approval = ApprovalMode::read(&resumed["approval_mode"]);
                    let screenshots = Screenshots::read(&resumed["screenshots"]);
                    payload["approval_mode"] = json!(approval.wire());
                    payload["screenshots"] = json!(screenshots.wire());
                    let _ = output.send(TurnEvent::Resumed(approval, screenshots)).await;
                }
                for mut picture in originals
                    .iter()
                    .filter_map(super::attachments::Attachment::original)
                {
                    picture["session_id"] = payload["session_id"].clone();
                    // Without the original, closer looks use the reduced picture.
                    let _ = request("session.keep_picture", picture).await;
                }
                let mut stream = connect().await?;
                tokio::time::timeout(
                    Duration::from_secs(5),
                    stream.write_all(&frame(method, payload)),
                )
                .await
                .map_err(|_| tr("shell-the-assistant-service-did-not-answer"))?
                .map_err(|_| tr("shell-the-assistant-did-not-accept-the-message"))?;
                let mut reader = tokio::io::BufReader::new(stream);
                let mut frame = tokio::time::timeout(Duration::from_secs(30), line(&mut reader))
                    .await
                    .map_err(|_| tr("shell-the-assistant-service-did-not-answer"))??;
                let mut pending: Option<(Value, Instant)> = None;
                let mut last_delta = None;
                loop {
                    if let Some(event) = frame.get_mut("event").map(Value::take) {
                        let kind = match event["type"].as_str() {
                            Some("message.delta") => Some("message.delta"),
                            Some("reasoning.delta") => Some("reasoning.delta"),
                            _ => None,
                        };
                        if kind.is_some() && kind == last_delta {
                            match pending.as_mut() {
                                Some((batch, _)) => {
                                    if let Some(Value::String(text)) = batch.get_mut("text") {
                                        text.push_str(event["text"].as_str().unwrap_or_default());
                                    }
                                }
                                None => {
                                    pending =
                                        Some((event, Instant::now() + Duration::from_millis(32)));
                                }
                            }
                        } else {
                            if let Some((batch, _)) = pending.take() {
                                let _ = output.send(TurnEvent::Event(batch)).await;
                            }
                            let _ = output.send(TurnEvent::Event(event)).await;
                        }
                        last_delta = kind;
                    } else {
                        if let Some((batch, _)) = pending.take() {
                            let _ = output.send(TurnEvent::Event(batch)).await;
                        }
                        if frame["ok"] == Value::Bool(true) {
                            return Ok(frame["status"].as_str().unwrap_or("completed").to_owned());
                        }
                        let code = frame["error"].as_str().filter(|error| !error.is_empty());
                        return Err(match code {
                            Some("prompt-too-long") => TurnError::PromptTooLong,
                            Some(code) => agent_harness::turn_error(code)
                                .unwrap_or_else(|| code.to_owned())
                                .into(),
                            None => tr("shell-the-turn-failed").into(),
                        });
                    }
                    let read = async {
                        tokio::time::timeout(limit, line(&mut reader))
                            .await
                            .unwrap_or_else(|_| Err(tr("shell-assistant-provider-timeout").into()))
                    };
                    tokio::pin!(read);
                    let next = if let Some((_, deadline)) = &pending {
                        tokio::select! {
                            biased;
                            () = tokio::time::sleep_until(*deadline) => {
                                if let Some((batch, _)) = pending.take() {
                                    let _ = output.send(TurnEvent::Event(batch)).await;
                                }
                                read.await
                            }
                            result = &mut read => result,
                        }
                    } else {
                        read.await
                    };
                    if next.is_err()
                        && let Some((batch, _)) = pending.take()
                    {
                        let _ = output.send(TurnEvent::Event(batch)).await;
                    }
                    frame = next?;
                }
            };
            let result = tokio::select! {
                biased;
                _ = cancelled => Ok("cancelled".to_owned()),
                result = exchange => result,
            };
            let _ = output.send(TurnEvent::Finished(result)).await;
        },
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Service {
    /// Answering; the composer names the model.
    Ready(String),
    Failed(String),
}

// A first message may arrive before the panel's readiness subscription has run.
async fn ensure_harness() -> Result<(), String> {
    static START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = START.lock().await;
    if !agent_harness::installed() {
        return Err(tr("shell-the-assistant-service-is-not-running").to_owned());
    }
    tokio::task::spawn_blocking(first_configuration)
        .await
        .map_err(|_| tr("shell-the-assistant-service-did-not-start").to_owned())??;
    if !agent_harness::running().await {
        agent_harness::start_on_demand().await?;
    }
    // Type=simple can be active before the harness has bound its own socket.
    for _ in 0..100 {
        if connect().await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err(tr("shell-the-assistant-service-is-not-running").to_owned())
}

pub(super) fn service() -> iced::Subscription<Service> {
    iced::Subscription::run(|| {
        iced::stream::channel(
            4,
            async move |mut output: iced::futures::channel::mpsc::Sender<Service>| {
                loop {
                    let mut child = None;
                    if owns_harness()
                        && let Err(error) = ensure_harness().await
                    {
                        let _ = output.send(Service::Failed(error)).await;
                        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                        continue;
                    }
                    if owns_mock() {
                        let binary = std::env::current_exe()
                            .ok()
                            .and_then(|exe| exe.parent().map(|dir| dir.join("enzimos-agent-mock")));
                        match binary.filter(|path| enzimos_shell::native_helper::available(path)) {
                            Some(binary) => match tokio::process::Command::new(binary)
                                .env(enzimos_shell::native_helper::CHILD_ROLE, "mock")
                                .env("ENZUI_AGENT_MOCK_PARENT", "stdin")
                                .stdin(std::process::Stdio::piped())
                                .stdout(std::process::Stdio::null())
                                .kill_on_drop(true)
                                .spawn()
                            {
                                Ok(spawned) => child = Some(spawned),
                                Err(_) => {
                                    let _ = output
                                        .send(Service::Failed(
                                            "The assistant service could not start".into(),
                                        ))
                                        .await;
                                }
                            },
                            None => {
                                let _ = output
                                    .send(Service::Failed(
                                        "The assistant service is not installed".into(),
                                    ))
                                    .await;
                            }
                        }
                    }
                    let mut ready = false;
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                        for _ in 0..100 {
                            if connect().await.is_ok() {
                                ready = true;
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    })
                    .await;
                    if ready {
                        let label = tokio::task::spawn_blocking(model_label)
                            .await
                            .unwrap_or_default();
                        let _ = output.send(Service::Ready(label)).await;
                    } else {
                        let _ = output
                            .send(Service::Failed(
                                tr("shell-the-assistant-service-is-not-running").into(),
                            ))
                            .await;
                    }
                    if !ready {
                        // kill_on_drop also closes the mock's startup pipe.
                        child = None;
                    }
                    match child.as_mut() {
                        Some(child) => {
                            // `wait` would close stdin first, which ends the mock.
                            let _stdin = child.stdin.take();
                            let _ = child.wait().await;
                            let _ = output
                                .send(Service::Failed("The assistant service stopped".into()))
                                .await;
                        }
                        None => {
                            tokio::time::sleep(std::time::Duration::from_secs(if ready {
                                30
                            } else {
                                3
                            }))
                            .await;
                            continue;
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            },
        )
    })
}
