//! Revision-bound preferences and status for OS local-AI services.
//! Conflicts and lost replies require a fresh read before another mutation.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_security::secret::SecretText;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

pub mod download;
pub mod keyring;

const MAX_REPLY: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Inference,
    Gateway,
}

impl Service {
    fn directory(self) -> &'static str {
        match self {
            Self::Inference => "enzimos-inference",
            Self::Gateway => "enzimos-ai-gateway",
        }
    }
    pub fn socket(self) -> Option<PathBuf> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())?;
        Some(runtime.join(self.directory()).join("service.sock"))
    }
    fn name(self) -> &'static str {
        match self {
            Self::Inference => tr("shell-the-on-device-ai-service"),
            Self::Gateway => tr("shell-the-ai-provider-service"),
        }
    }
}

pub(crate) fn exchange(
    service: Service,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<(u16, Value), Failure> {
    exchange_at(
        &service.socket().ok_or(Failure::Unavailable)?,
        method,
        path,
        body,
    )
}

pub(crate) fn exchange_with_timeout(
    service: Service,
    method: &str,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<(u16, Value), Failure> {
    exchange_at_with_timeout(
        &service.socket().ok_or(Failure::Unavailable)?,
        method,
        path,
        body,
        timeout,
    )
}

fn exchange_at(
    socket: &std::path::Path,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<(u16, Value), Failure> {
    exchange_at_with_timeout(socket, method, path, body, Duration::from_secs(10))
}

fn exchange_at_with_timeout(
    socket: &std::path::Path,
    method: &str,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<(u16, Value), Failure> {
    let mut stream =
        crate::agent_harness::private_socket(socket).map_err(|_| Failure::Unavailable)?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let request = request_bytes(method, path, body);
    // Once a change is sent, a failure to hear back says nothing about it.
    let lost = if method == "POST" {
        Failure::ReplyLost
    } else {
        Failure::Unavailable
    };
    stream.write_all(&request).map_err(|_| lost.clone())?;
    let mut response = Vec::new();
    stream
        .take(MAX_REPLY)
        .read_to_end(&mut response)
        .map_err(|_| lost.clone())?;
    parse_response(&response).ok_or(lost)
}

fn request_bytes(method: &str, path: &str, body: Option<&Value>) -> Vec<u8> {
    let payload = body
        .map(|b| serde_json::to_vec(b).unwrap_or_default())
        .unwrap_or_default();
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n")
            .into_bytes();
    if body.is_some() {
        request.extend_from_slice(
            format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                payload.len()
            )
            .as_bytes(),
        );
    }
    request.extend_from_slice(b"\r\n");
    request.extend_from_slice(&payload);
    request
}

#[derive(Debug, Clone)]
/// Speed and sampled memory for a fixed local model workload.
pub enum Benchmark {
    Control {
        runtime: String,
        first_ms: f64,
        throughput: f64,
        unit: String,
        memory_mib: f64,
    },
    Text {
        first_ms: f64,
        tokens_per_second: f64,
        memory_mib: f64,
    },
    Speech {
        audio_seconds: f64,
        elapsed_seconds: f64,
        memory_mib: f64,
    },
}

/// Measures a local model until the connection is dropped.
///
/// # Errors
/// Returns the service refusal or an unavailable or invalid response.
pub async fn benchmark(model: String) -> Result<Benchmark, String> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let unavailable = || Failure::Unavailable.message(Service::Inference);
    let path = Service::Inference.socket().ok_or_else(unavailable)?;
    let socket = crate::agent_harness::private_socket(&path)?;
    socket.set_nonblocking(true).map_err(|_| unavailable())?;
    let mut socket = tokio::net::UnixStream::from_std(socket).map_err(|_| unavailable())?;
    let request = request_bytes(
        "POST",
        "/v1/models/benchmark",
        Some(&json!({"model": model})),
    );
    let (status, response) = tokio::time::timeout(Duration::from_secs(150), async {
        socket.write_all(&request).await.ok()?;
        let mut reply = Vec::new();
        socket.take(MAX_REPLY).read_to_end(&mut reply).await.ok()?;
        parse_response(&reply)
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(unavailable)?;
    let invalid = || Failure::Invalid.message(Service::Inference);
    if status != 200 {
        return Err(text(&response["error"], 240).unwrap_or_else(invalid));
    }
    let memory_mib = response["memory_mib"].as_f64().ok_or_else(invalid)?;
    if let Some(first_ms) = response["first_token_ms"].as_f64() {
        let tokens_per_second = response["tokens_per_second"].as_f64().ok_or_else(invalid)?;
        Ok(Benchmark::Text {
            first_ms,
            tokens_per_second,
            memory_mib,
        })
    } else {
        let audio_seconds = response["audio_seconds"].as_f64().ok_or_else(invalid)?;
        let elapsed_seconds = response["elapsed_seconds"].as_f64().ok_or_else(invalid)?;
        Ok(Benchmark::Speech {
            audio_seconds,
            elapsed_seconds,
            memory_mib,
        })
    }
}

fn parse_response(response: &[u8]) -> Option<(u16, Value)> {
    let text = std::str::from_utf8(response).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    if head.to_ascii_lowercase().contains("transfer-encoding:") {
        return None;
    }
    let status = head.split(' ').nth(1)?.parse().ok()?;
    let value = if body.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body.trim()).ok()?
    };
    Some((status, value))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Not installed, not running, or not private to this account.
    Unavailable,
    /// The service answered something Settings does not understand.
    Invalid,
    /// Running work or a newer revision: read again, review, try again.
    Conflict,
    /// The service refused the change; its message.
    Refused(String),
    /// The change was sent but no reply came: it may or may not have applied.
    ReplyLost,
    /// The service runs without saved preferences, so nothing can change.
    ReadOnly,
}

impl Failure {
    pub fn message(&self, service: Service) -> String {
        match self {
            Self::Unavailable => tr!("shell-is-not-running", "arg0" => service.name().to_owned()),
            Self::Invalid => tr!("shell-answered-in-a-form-settings-does-not-understand", "arg0" => service.name().to_owned()),
            Self::Conflict => tr("shell-something-changed-meanwhile-work-in-progress-or-another-change-the-current-v").into(),
            Self::Refused(why) => tr!("shell-refused-the-change", "arg0" => service.name().to_owned(), "arg1" => why.clone()),
            Self::ReplyLost => tr("shell-no-answer-came-after-the-change-was-sent-so-it-may-or-may-not-have-applied-t").into(),
            Self::ReadOnly => tr!("shell-was-started-without-saved-preferences-so-they-cannot-be-changed-here", "arg0" => service.name().to_owned()),
        }
    }
}

/// The inference service's preferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferencePreferences {
    /// `None`: as many as policy allows (at most 2).
    pub cpu_threads: Option<u8>,
    pub memory_mib: u32,
    pub idle_seconds: u32,
    pub context: Option<u32>,
    pub backend: String,
    pub default_model: String,
    /// The graphics device GPU runtimes use; `None` lets the runtime choose.
    pub gpu_device: Option<String>,
    pub processing_unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inference {
    pub revision: String,
    pub persistent: bool,
    pub preferences: InferencePreferences,
    /// Registered text models.
    pub models: Vec<String>,
    pub default_context: Option<u64>,
    /// The default text model's trained context, cache cost per token of
    /// context, and file size, from a service that reports them.
    pub default_limits: Option<ContextLimits>,
    /// Registered speech-to-text models, which dictation uses.
    pub speech_models: Vec<String>,
    pub model_titles: std::collections::BTreeMap<String, String>,
    /// Detected GGUF metadata and capabilities for registered text models.
    pub model_details: std::collections::BTreeMap<String, ModelDetails>,
    /// The speech model the user chose for dictation, when they chose one.
    pub speech_default: Option<String>,
    pub loaded_model: Option<String>,
    pub backend: Option<String>,
    pub jobs: u32,
    pub failure: Option<String>,
    pub peak_rss_mib: Option<u64>,
    /// Engines installed on this system, as the service names them; empty
    /// from a service that does not report them.
    pub installed_runtimes: Vec<String>,
    /// Graphics devices the GPU runtimes can use.
    pub gpus: Vec<Gpu>,
    pub processing_units: Vec<String>,
    /// Native backend readiness by detected processing unit.
    pub acceleration_hardware: std::collections::BTreeMap<String, String>,
    /// Whether OpenVINO worker and a compatible bundle are available for speed testing.
    pub calibration_available: bool,
    /// Whether background AI calibration is currently running.
    pub calibration_running: bool,
    /// Whether a manual/first-enable calibration is queued waiting for active AI work to finish.
    pub calibration_queued: bool,
    /// Whether saved calibration results no longer match current hardware/runtime/models.
    pub calibration_stale: bool,
}

/// One graphics device a GPU runtime reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gpu {
    pub runtime: String,
    pub id: String,
    pub name: String,
    pub memory_mib: u64,
}

impl Inference {
    /// The speech model dictation uses: the one the user chose, else Whisper
    /// base, else the first installed (as `enzimos-dictation` decides).
    #[must_use]
    pub fn voice_model(&self) -> Option<&str> {
        self.speech_default
            .as_deref()
            .filter(|id| self.speech_models.iter().any(|m| m == id))
            .or_else(|| {
                self.speech_models
                    .iter()
                    .find(|m| *m == "whisper-base")
                    .map(String::as_str)
            })
            .or_else(|| self.speech_models.first().map(String::as_str))
    }
}

/// Capabilities and defaults detected from a GGUF text model's metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelDetails {
    pub architecture: Option<String>,
    pub context: Option<u64>,
    pub max_context: Option<u64>,
    pub file_mib: Option<u64>,
    pub has_chat_template: Option<bool>,
    pub supports_tools: Option<bool>,
    pub supports_reasoning: Option<bool>,
}

/// What a text model allows and costs per token of context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextLimits {
    pub max_context: u64,
    pub kv_bytes_per_token: u64,
    pub file_mib: Option<u64>,
}

impl ContextLimits {
    /// Memory the context's cache takes, in MiB, rounded up.
    #[must_use]
    pub fn cache_mib(&self, tokens: u32) -> u64 {
        (u64::from(tokens) * self.kv_bytes_per_token).div_ceil(1_048_576)
    }

    /// Whether the weights and this context's cache fit in `budget_mib`.
    #[must_use]
    pub fn fits(&self, tokens: u32, budget_mib: u32) -> bool {
        self.file_mib.unwrap_or(0) + self.cache_mib(tokens) <= u64::from(budget_mib)
    }
}

/// Context lengths Settings offers, longest last.
pub const CONTEXT_CHOICES: [u32; 7] = [4096, 6144, 8192, 16_384, 32_768, 65_536, 131_072];

/// A model available from the installed model registry tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOffer {
    pub id: String,
    pub title: String,
    /// As the tool prints it, such as `487 MB`.
    pub size: String,
    pub description: String,
    pub speech: bool,
    pub streaming: bool,
    pub needs_runtime: bool,
    pub added: bool,
    pub default: bool,
    pub removable: bool,
}

/// Decodes the model registry catalog, including speech-only catalogs.
#[must_use]
pub fn parse_catalog(text: &str) -> Vec<ModelOffer> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let (row, flags) = match fields.as_slice() {
                [_, _, _, _, _, "text" | "speech" | "streaming", flags] => (&fields[..6], *flags),
                _ => (fields.as_slice(), "-"),
            };
            let streaming = row.get(5) == Some(&"streaming");
            let (id, title, size, description, state, speech) = match row {
                [id, title, size, description, state]
                | [id, title, size, description, state, "speech" | "streaming"] => {
                    (*id, *title, *size, *description, *state, true)
                }
                [id, title, size, description, state, "text"] => {
                    (*id, *title, *size, *description, *state, false)
                }
                _ => return None,
            };
            let clean = |s: &str| {
                (!s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
                    .then(|| s.to_owned())
            };
            Some(ModelOffer {
                id: clean(id)?,
                title: clean(title)?,
                size: clean(size)?,
                description: clean(description)?,
                speech,
                streaming,
                default: flags.split(',').any(|flag| flag == "default"),
                removable: flags.split(',').any(|flag| flag == "removable"),
                needs_runtime: state == "requires-runtime",
                added: match state {
                    "added" => true,
                    "available" | "requires-runtime" => false,
                    _ => return None,
                },
            })
        })
        .take(16)
        .collect()
}

pub const MODELS_TOOL: &str = "/usr/bin/enzimos-inference-models";

pub fn refresh_model_catalog() -> Result<(), String> {
    let output = std::process::Command::new(MODELS_TOOL)
        .arg("refresh-catalog")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        eprintln!(
            "model catalog: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Err(tr("shell-model-catalog-network").to_owned())
    }
}

pub fn read_model_catalog() -> Vec<ModelOffer> {
    std::process::Command::new(MODELS_TOOL)
        .arg("catalog")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map_or_else(Vec::new, |output| {
            parse_catalog(&String::from_utf8_lossy(&output.stdout))
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    /// Can be the default: enabled and able to chat.
    pub selectable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gateway {
    pub revision: String,
    pub persistent: bool,
    pub default_provider: String,
    pub providers: Vec<Provider>,
}

fn text(value: &Value, max: usize) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

fn snapshot(value: &Value) -> Option<(String, bool, &serde_json::Map<String, Value>)> {
    if value["schema_version"] != json!(1) {
        return None;
    }
    let revision = value["revision"]
        .as_str()
        .filter(|r| r.len() == 64 && r.bytes().all(|b| b.is_ascii_hexdigit()))?
        .to_owned();
    Some((
        revision,
        value["persistent"].as_bool()?,
        value["preferences"].as_object()?,
    ))
}

pub fn parse_inference(preferences: &Value, status: &Value, models: &Value) -> Option<Inference> {
    let (revision, persistent, p) = snapshot(preferences)?;
    let number = |key: &str| p.get(key)?.as_u64().and_then(|n| u32::try_from(n).ok());
    let cpu_threads = match p.get("cpu_threads")? {
        Value::Null => None,
        value => Some(value.as_u64().filter(|n| (1..=2).contains(n))? as u8),
    };
    Some(Inference {
        revision,
        persistent,
        preferences: InferencePreferences {
            cpu_threads,
            memory_mib: number("memory_mib")?,
            idle_seconds: number("idle_seconds")?,
            context: match p.get("context")? {
                Value::Null => None,
                _ => Some(number("context")?),
            },
            backend: text(p.get("backend")?, 64)?,
            default_model: match p.get("default_model")? {
                Value::Null => String::new(),
                value => text(value, 128)?,
            },
            gpu_device: p.get("gpu_device").and_then(|value| text(value, 32)),
            processing_unit: p.get("processing_unit").and_then(|value| text(value, 8)),
        },
        models: models["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["kind"].as_str().unwrap_or("llm") == "llm")
            .filter_map(|m| text(&m["id"], 128))
            .take(64)
            .collect(),
        default_context: models["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|model| model["id"] == p["default_model"])
            .and_then(|model| model["context"].as_u64()),
        default_limits: models["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|model| model["id"] == p["default_model"])
            .and_then(|model| {
                Some(ContextLimits {
                    max_context: model["max_context"].as_u64()?,
                    kv_bytes_per_token: model["kv_bytes_per_token"].as_u64()?,
                    file_mib: model["file_mib"].as_u64(),
                })
            }),
        speech_models: models["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["kind"] == "speech")
            .filter_map(|m| text(&m["id"], 128))
            .take(16)
            .collect(),
        model_titles: models["data"]
            .as_array()
            .into_iter()
            .flatten()
            .take(80)
            .filter_map(|m| Some((text(&m["id"], 128)?, text(&m["title"], 128)?)))
            .collect(),
        model_details: models["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["kind"].as_str().unwrap_or("llm") == "llm")
            .take(64)
            .filter_map(|m| {
                let id = text(&m["id"], 128)?;
                Some((
                    id,
                    ModelDetails {
                        architecture: text(&m["architecture"], 64),
                        context: m["context"].as_u64(),
                        max_context: m["max_context"].as_u64(),
                        file_mib: m["file_mib"].as_u64(),
                        has_chat_template: m["has_chat_template"].as_bool(),
                        supports_tools: m["supports_tools"].as_bool(),
                        supports_reasoning: m["supports_reasoning"].as_bool(),
                    },
                ))
            })
            .collect(),
        speech_default: models["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["kind"] == "speech" && m["default"] == json!(true))
            .and_then(|m| text(&m["id"], 128)),
        loaded_model: text(&status["loaded_model"], 128),
        backend: text(&status["backend"], 64),
        jobs: status["jobs"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        failure: status["failure"]
            .as_str()
            .map(|f| f.chars().take(300).collect()),
        peak_rss_mib: status["peak_worker_rss_mib"].as_u64().filter(|n| *n > 0),
        installed_runtimes: status["installed_runtimes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| RUNTIMES.contains(id))
            .take(4)
            .map(str::to_owned)
            .collect(),
        processing_units: status["processing_units"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| matches!(*id, "auto" | "cpu" | "gpu" | "npu"))
            .take(4)
            .map(str::to_owned)
            .collect(),
        acceleration_hardware: status["acceleration_hardware"]
            .as_array()
            .into_iter()
            .flatten()
            .take(3)
            .filter_map(|row| Some((text(&row["unit"], 8)?, text(&row["state"], 24)?)))
            .collect(),
        calibration_available: status["calibration_available"].as_bool().unwrap_or(false),
        calibration_running: status["calibration"].is_object(),
        calibration_queued: status["calibration_queued"].as_bool().unwrap_or(false),
        calibration_stale: status["calibration_stale"].as_bool().unwrap_or(false),
        gpus: status["gpus"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|gpu| {
                Some(Gpu {
                    runtime: text(&gpu["runtime"], 16)?,
                    id: text(&gpu["id"], 32)?,
                    name: text(&gpu["name"], 128)?,
                    memory_mib: gpu["memory_mib"].as_u64().unwrap_or(0),
                })
            })
            .take(8)
            .collect(),
    })
}

const RUNTIMES: [&str; 4] = ["cpu", "vulkan", "sycl", "cuda"];

pub fn parse_gateway(preferences: &Value, providers: &Value) -> Option<Gateway> {
    let (revision, persistent, p) = snapshot(preferences)?;
    Some(Gateway {
        revision,
        persistent,
        default_provider: text(p.get("default_provider")?, 64)?,
        providers: providers["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let kind = text(&row["kind"], 32)?;
                let enabled = row["enabled"].as_bool().unwrap_or(kind == "local");
                let chat = kind == "local"
                    || row["capabilities"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|c| c == "chat"));
                Some(Provider {
                    id: text(&row["id"], 64)?,
                    selectable: enabled && (chat || kind == "chatgpt-login"),
                    kind,
                    enabled,
                })
            })
            .take(32)
            .collect(),
    })
}

/// Whether a `/status` payload reports the requested text model as resident.
pub fn status_text_model_resident(status: &Value, model: &str) -> Option<bool> {
    let loaded = status.get("loaded_model")?;
    if loaded.is_null() {
        Some(false)
    } else {
        loaded
            .as_str()
            .map(|loaded| model.is_empty() || loaded == model)
    }
}

/// Whether the inference service reports the requested text model as resident.
pub fn text_model_resident(model: &str) -> Option<bool> {
    let (200, status) = exchange_with_timeout(
        Service::Inference,
        "GET",
        "/status",
        None,
        Duration::from_millis(1000),
    )
    .ok()?
    else {
        return None;
    };
    status_text_model_resident(&status, model)
}

/// Reads one service's status and preferences.
pub fn read_inference() -> Result<Inference, Failure> {
    let get = |path: &str| match exchange(Service::Inference, "GET", path, None)? {
        (200, value) => Ok(value),
        _ => Err(Failure::Invalid),
    };
    parse_inference(
        &get("/v1/preferences")?,
        &get("/status")?,
        &get("/v1/models")?,
    )
    .ok_or(Failure::Invalid)
}

pub fn read_gateway() -> Result<Gateway, Failure> {
    let get = |path: &str| match exchange(Service::Gateway, "GET", path, None)? {
        (200, value) => Ok(value),
        _ => Err(Failure::Invalid),
    };
    parse_gateway(&get("/v1/preferences")?, &get("/v1/providers")?).ok_or(Failure::Invalid)
}

/// The changes the services accept, checked here as they check them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    CpuThreads(Option<u8>),
    MemoryMib(u32),
    IdleSeconds(u32),
    Context(Option<u32>),
    Backend(String),
    DefaultModel(String),
    DefaultProvider(String),
    GpuDevice(Option<String>),
    ProcessingUnit(String),
}

impl Change {
    pub fn service(&self) -> Service {
        if matches!(self, Self::DefaultProvider(_)) {
            Service::Gateway
        } else {
            Service::Inference
        }
    }
    /// The `preferences` patch, or why the value is out of policy.
    pub fn patch(&self) -> Result<Value, &'static str> {
        Ok(match self {
            Self::CpuThreads(None) => json!({"cpu_threads": null}),
            Self::CpuThreads(Some(n @ 1..=2)) => json!({"cpu_threads": n}),
            Self::CpuThreads(_) => {
                return Err(tr("shell-processor-threads-are-1-2-or-automatic"));
            }
            Self::MemoryMib(n @ 256..=2048) => json!({"memory_mib": n}),
            Self::MemoryMib(_) => {
                return Err(tr("shell-memory-is-between-256-and-2048-mb"));
            }
            Self::IdleSeconds(n @ 1..=3600) => json!({"idle_seconds": n}),
            Self::IdleSeconds(_) => {
                return Err(tr("shell-unloading-waits-between-1-second-and-1-hour"));
            }
            Self::Context(None) => json!({"context": null}),
            Self::Context(Some(n @ 4096..=131_072)) => json!({"context": n}),
            Self::Context(_) => {
                return Err(tr("shell-context-is-between-4096-and-131072-tokens"));
            }
            Self::Backend(name) if !name.is_empty() && name.len() <= 64 => json!({"backend": name}),
            Self::DefaultModel(name) if !name.is_empty() && name.len() <= 128 => {
                json!({"default_model": name})
            }
            Self::DefaultProvider(name) if !name.is_empty() && name.len() <= 64 => {
                json!({"default_provider": name})
            }
            Self::ProcessingUnit(unit)
                if matches!(unit.as_str(), "auto" | "cpu" | "gpu" | "npu") =>
            {
                json!({"processing_unit": unit})
            }
            Self::GpuDevice(None) => json!({"gpu_device": null}),
            Self::GpuDevice(Some(id))
                if (1..=32).contains(&id.len())
                    && id.bytes().all(|b| b.is_ascii_alphanumeric()) =>
            {
                json!({"gpu_device": id})
            }
            _ => {
                return Err(tr("shell-choose-one-of-the-offered-values"));
            }
        })
    }
}

/// Applies one change against `revision`; `Ok` carries the new revision.
pub fn apply(change: &Change, revision: &str, persistent: bool) -> Result<String, Failure> {
    let socket = change.service().socket().ok_or(Failure::Unavailable)?;
    apply_at(&socket, change, revision, persistent)
}

/// Requests a manual processing-unit speed test from `enzimos-inference`.
pub fn request_calibration() -> Result<(), Failure> {
    let socket = Service::Inference.socket().ok_or(Failure::Unavailable)?;
    match exchange_at(&socket, "POST", "/v1/calibration/run", Some(&json!({})))? {
        (200 | 202, _) => Ok(()),
        (409, _) => Err(Failure::Conflict),
        (_, value) => Err(Failure::Refused(value["error"].as_str().map_or_else(
            || tr("shell-it-gave-no-reason").to_owned(),
            |e| e.chars().take(200).collect(),
        ))),
    }
}

fn apply_at(
    socket: &std::path::Path,
    change: &Change,
    revision: &str,
    persistent: bool,
) -> Result<String, Failure> {
    if !persistent {
        return Err(Failure::ReadOnly);
    }
    let patch = change.patch().map_err(|why| Failure::Refused(why.into()))?;
    let body = json!({"schema_version": 1, "revision": revision, "preferences": patch});
    match exchange_at(socket, "POST", "/v1/preferences", Some(&body))? {
        (200, value) => snapshot(&value)
            .map(|(revision, ..)| revision)
            .ok_or(Failure::ReplyLost),
        (409, _) => Err(Failure::Conflict),
        (_, value) => Err(Failure::Refused(value["error"].as_str().map_or_else(
            || tr("shell-it-gave-no-reason").to_owned(),
            |e| e.chars().take(200).collect(),
        ))),
    }
}

fn disabled_path() -> Option<PathBuf> {
    crate::welcome::record_path()?
        .parent()
        .map(|config| config.join("local-ai-disabled"))
}

pub fn enabled() -> bool {
    disabled_path().is_none_or(|path| !path.exists())
}

/// Whether the person turned on-device AI on. It is allowed before anyone chose.
pub fn chosen() -> bool {
    enabled()
        && disabled_path().is_some_and(|path| path.with_file_name("local-ai-enabled").exists())
}

/// Whether the person turned dictation on.
pub fn dictation_chosen() -> bool {
    dictation_enabled()
        && (chosen()
            || disabled_path()
                .is_some_and(|path| path.with_file_name("dictation-enabled").exists()))
}

/// Whether dictation is allowed, and either chosen or ready to use.
pub fn dictation_on() -> bool {
    dictation_enabled() && (dictation_chosen() || streaming_speech_ready())
}

pub(crate) fn set_marker(path: &std::path::Path, present: bool) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if !present {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    } else {
        if let Some(config) = path.parent() {
            std::fs::create_dir_all(config)?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map(|_| ())
    }
}

/// Whether the streaming speech package is installed.
pub fn streaming_speech_installed() -> bool {
    std::path::Path::new("/usr/lib/systemd/user/enzimos-streaming-speech.service").is_file()
}

fn streaming_speech_marker() -> Option<PathBuf> {
    disabled_path().map(|path| path.with_file_name("dictation-use-inference"))
}

pub const STREAMING_ASSETS: [&str; 2] = ["kroko-en-streaming", "silero-vad"];

/// Whether both required streaming assets are available on this system.
pub fn streaming_speech_ready() -> bool {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .map(|data| data.join("enzimos/streaming-speech"));
    let shipped = [
        PathBuf::from("/var/lib/enzimos-streaming-speech"),
        PathBuf::from("/usr/lib/enzimos-inference/streaming-speech"),
    ];
    STREAMING_ASSETS
        .iter()
        .zip([
            &["encoder.onnx", "decoder.onnx", "joiner.onnx", "tokens.txt"][..],
            &["silero_vad.onnx"][..],
        ])
        .all(|(id, files)| {
            let has_files =
                |dir: &std::path::Path| files.iter().all(|file| dir.join(file).is_file());
            data.as_ref().is_some_and(|data| has_files(&data.join(id)))
                || shipped.iter().any(|dir| has_files(dir))
        })
}

/// Queues the missing Voice Typing files from the verified model catalog.
///
/// # Errors
/// A required offer is unavailable or Settings cannot queue the downloads.
pub fn download_streaming_speech() -> Result<(), String> {
    if streaming_speech_ready() {
        return Ok(());
    }
    let missing = streaming_speech_missing()?;
    crate::welcome::queue_models_with_default(&crate::welcome::settings_program(), &missing, false)
}

/// The Voice Typing files the verified model catalog has yet to add.
///
/// # Errors
/// A required offer is unavailable.
pub fn streaming_speech_missing() -> Result<Vec<String>, String> {
    let mut catalog = read_model_catalog();
    if !STREAMING_ASSETS
        .iter()
        .all(|id| catalog.iter().any(|offer| &offer.id == id))
    {
        refresh_model_catalog()?;
        catalog = read_model_catalog();
    }
    let ids = STREAMING_ASSETS
        .iter()
        .filter_map(|id| {
            catalog
                .iter()
                .find(|offer| &offer.id == id && offer.streaming && !offer.needs_runtime)
        })
        .collect::<Vec<_>>();
    if ids.len() != STREAMING_ASSETS.len() {
        return Err(tr("shell-model-catalog-network").into());
    }
    Ok(ids
        .into_iter()
        .filter(|offer| !offer.added)
        .map(|offer| offer.id.clone())
        .collect())
}

/// The switch dictation has beside on-device AI. Without a choice of its own,
/// it follows on-device AI.
fn dictation_enabled_in(config: &std::path::Path) -> bool {
    !config.join("dictation-disabled").exists()
        && (config.join("dictation-enabled").exists() || !config.join("local-ai-disabled").exists())
}

/// Whether dictation is on: with on-device AI, or in English on its own.
pub fn dictation_enabled() -> bool {
    disabled_path()
        .as_deref()
        .and_then(std::path::Path::parent)
        .is_none_or(dictation_enabled_in)
}

/// Turns dictation on or off, whatever on-device AI is set to. Turning it on
/// first queues its files when there is no speech model it could use.
///
/// # Errors
/// The download cannot be queued, or the choice cannot be saved.
pub fn set_dictation_enabled(enabled: bool) -> Result<(), String> {
    if enabled
        && !(self::enabled() && read_inference().is_ok_and(|it| !it.speech_models.is_empty()))
    {
        download_streaming_speech()?;
    }
    switch_dictation(enabled)
}

/// Turns dictation on or off without fetching anything.
///
/// # Errors
/// The choice cannot be saved, or its services cannot be started or stopped.
pub fn switch_dictation(enabled: bool) -> Result<(), String> {
    let local_ai =
        disabled_path().ok_or_else(|| tr("shell-model-configuration-unavailable").to_owned())?;
    set_dictation_markers(&local_ai, enabled)?;
    // On-device AI still uses the speech service.
    let all = enabled || !self::enabled();
    let units = &DICTATION_UNITS[..if all { 2 } else { 1 }];
    if control_units(units.iter().copied(), enabled) {
        Ok(())
    } else {
        Err(tr("shell-model-service-change-failed").into())
    }
}

fn set_dictation_markers(local_ai: &std::path::Path, enabled: bool) -> Result<(), String> {
    for (name, present) in [
        ("dictation-enabled", enabled),
        ("dictation-disabled", !enabled),
    ] {
        set_marker(&local_ai.with_file_name(name), present).map_err(|error| error.to_string())?;
    }
    Ok(())
}

const DICTATION_UNITS: [&str; 2] = [
    "enzimos-dictation.service",
    "enzimos-streaming-speech.service",
];

/// Starts or stops the installed ones of `units`.
fn control_units<'a>(units: impl Iterator<Item = &'a str>, start: bool) -> bool {
    let units = units
        .filter(|unit| {
            std::path::Path::new("/usr/lib/systemd/user")
                .join(unit)
                .is_file()
        })
        .collect::<Vec<_>>();
    units.is_empty()
        || std::process::Command::new("/usr/bin/systemctl")
            .args(["--user", "--no-block", if start { "start" } else { "stop" }])
            .args(units)
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|output| output.status.success())
}

/// Whether Voice Typing prefers the installed streaming speech service.
pub fn streaming_speech_enabled() -> bool {
    streaming_speech_marker().is_none_or(|path| !path.exists())
}

/// Set the speech backend preference for subsequent dictation takes.
pub fn set_streaming_speech_enabled(enabled: bool) -> Result<(), String> {
    let path = streaming_speech_marker()
        .ok_or_else(|| tr("shell-model-configuration-unavailable").to_owned())?;
    set_marker(&path, !enabled).map_err(|error| error.to_string())
}

/// The services on-device AI starts, or stops. `dictation` keeps its own running.
fn local_ai_units(enabled: bool, dictation: bool) -> impl Iterator<Item = &'static str> {
    [
        "enzimos-ai-broker.socket",
        "enzimos-ai-setup.service",
        "enzimos-inference.service",
    ]
    .into_iter()
    .chain(
        DICTATION_UNITS
            .into_iter()
            .filter(move |_| enabled || !dictation),
    )
    .chain(enabled.then_some("enzimos-ai-gateway.service"))
    .chain((!enabled).then_some("enzimos-ai-broker.service"))
}

#[test]
fn dictation_keeps_its_own_choice_when_on_device_ai_changes() {
    let dir = tempfile::tempdir().unwrap();
    let local_ai = dir.path().join("local-ai-disabled");
    let stopped = |config: &std::path::Path| {
        local_ai_units(false, dictation_enabled_in(config))
            .any(|unit| DICTATION_UNITS.contains(&unit))
    };
    // An account that turned on-device AI off and never chose dictation.
    set_marker(&local_ai, true).unwrap();
    assert!(!dictation_enabled_in(dir.path()) && stopped(dir.path()));
    set_dictation_markers(&local_ai, true).unwrap();
    assert!(dictation_enabled_in(dir.path()) && !stopped(dir.path()));
    set_marker(&local_ai, false).unwrap();
    set_dictation_markers(&local_ai, false).unwrap();
    assert!(!dictation_enabled_in(dir.path()));
}

#[test]
fn ensure_gateway_files_writes_starter_providers_and_opt_in_marker() {
    let dir = tempfile::tempdir().unwrap();
    let enabled =
        ensure_gateway_files_at(dir.path(), "/run/user/1000/enzimos-inference/service.sock")
            .unwrap();
    assert!(enabled);
    assert!(dir.path().join("local-ai-enabled").is_file());
    let raw = std::fs::read_to_string(dir.path().join("ai-providers.json")).unwrap();
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed["default_provider"], "local");
    assert_eq!(
        parsed["providers"]["local"]["socket"],
        "/run/user/1000/enzimos-inference/service.sock"
    );

    // Existing ai-providers.json is preserved and local-ai-disabled skips opt-in.
    let custom = json!({"default_provider": "custom", "providers": {"custom": {"kind": "openai"}}});
    std::fs::write(
        dir.path().join("ai-providers.json"),
        serde_json::to_vec(&custom).unwrap(),
    )
    .unwrap();
    std::fs::remove_file(dir.path().join("local-ai-enabled")).unwrap();
    std::fs::write(dir.path().join("local-ai-disabled"), b"").unwrap();
    let enabled =
        ensure_gateway_files_at(dir.path(), "/run/user/1000/enzimos-inference/service.sock")
            .unwrap();
    assert!(!enabled);
    assert!(!dir.path().join("local-ai-enabled").exists());
    let preserved: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("ai-providers.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(preserved["default_provider"], "custom");
}

#[test]
fn concurrent_ensure_gateway_files_never_fails_or_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let path = path.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                ensure_gateway_files_at(&path, &format!("/run/user/1000/sock-{i}"))
            })
        })
        .collect();
    for handle in handles {
        assert_eq!(handle.join().unwrap(), Ok(true));
    }
    let parsed: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("ai-providers.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(parsed["default_provider"], "local");
    assert!(dir.path().join("local-ai-enabled").is_file());

    // Racing against an existing custom provider config never clobbers it.
    let custom = json!({"default_provider": "custom", "providers": {"custom": {"kind": "openai"}}});
    write_private(
        &dir.path().join("ai-providers.json"),
        &serde_json::to_vec(&custom).unwrap(),
    )
    .unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let path = path.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                ensure_gateway_files_at(&path, "/run/user/1000/enzimos-inference/service.sock")
            })
        })
        .collect();
    for handle in handles {
        assert_eq!(handle.join().unwrap(), Ok(true));
    }
    let preserved: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("ai-providers.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(preserved["default_provider"], "custom");
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    let path =
        disabled_path().ok_or_else(|| tr("shell-model-configuration-unavailable").to_owned())?;
    let opt_in = path.with_file_name("local-ai-enabled");
    let was_enabled = !path.exists();
    let had_opted_in = opt_in.exists();
    set_marker(&path, !enabled).map_err(|error| error.to_string())?;
    if enabled {
        if let Err(error) = set_marker(&opt_in, true) {
            let _ = set_marker(&path, !was_enabled);
            return Err(error.to_string());
        }
        if let Some(providers) = providers_path()
            && let Ok(text) = serde_json::to_vec_pretty(&starter_providers())
        {
            let _ = write_private_if_missing(&providers, &text);
        }
    }

    if !control_units(local_ai_units(enabled, dictation_enabled()), enabled) {
        let _ = set_marker(&path, !was_enabled);
        if enabled && !had_opted_in {
            let _ = set_marker(&opt_in, false);
        }
        return Err(tr("shell-model-service-change-failed").into());
    }

    let session = crate::welcome::Session::from_environment();
    let unit = crate::ai_components::HARDWARE_SETUP_UNIT;
    if enabled
        && session.installed
        && !session.remote
        && std::path::Path::new("/usr/lib/systemd/system")
            .join(unit)
            .is_file()
    {
        match std::process::Command::new("/usr/bin/systemctl")
            .args(["--system", "--no-block", "--no-ask-password", "start", unit])
            .output()
        {
            Ok(output) if output.status.success() => {}
            Ok(output) => eprintln!(
                "Could not queue AI hardware setup: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            Err(error) => eprintln!("Could not queue AI hardware setup: {error}"),
        }
    }
    Ok(())
}

/// The gateway's provider configuration: `~/.config/enzimos/ai-providers.json`.
#[must_use]
fn providers_path_from(
    xdg_config_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    let config = xdg_config_home
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|home| home.join(".config"))
        })?;
    Some(config.join("enzimos/ai-providers.json"))
}

pub fn providers_path() -> Option<PathBuf> {
    providers_path_from(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn starter_providers_for(socket: &str) -> Value {
    json!({"default_provider": "local", "providers": {"local": {"kind": "local", "socket": socket}}})
}

fn ensure_gateway_files_at(config_dir: &std::path::Path, socket: &str) -> Result<bool, String> {
    let providers = config_dir.join("ai-providers.json");
    let text = serde_json::to_vec_pretty(&starter_providers_for(socket))
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())?;
    write_private_if_missing(&providers, &text)?;
    let local_enabled = !config_dir.join("local-ai-disabled").exists();
    if local_enabled {
        let opt_in = config_dir.join("local-ai-enabled");
        set_marker(&opt_in, true).map_err(|error| error.to_string())?;
    }
    Ok(local_enabled)
}

/// Ensures the AI gateway configuration and user units are ready for Assistant
/// and local model requests.
pub fn ensure_gateway_ready() -> Result<(), String> {
    let providers =
        providers_path().ok_or_else(|| tr("shell-model-configuration-unavailable").to_owned())?;
    let config_dir = providers
        .parent()
        .ok_or_else(|| tr("shell-model-configuration-unavailable").to_owned())?;
    let socket = Service::Inference
        .socket()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let local_enabled = ensure_gateway_files_at(config_dir, &socket)?;
    if local_enabled {
        let local_units: Vec<_> = [
            "enzimos-ai-broker.socket",
            "enzimos-ai-setup.service",
            "enzimos-inference.service",
        ]
        .into_iter()
        .filter(|unit| {
            std::path::Path::new("/usr/lib/systemd/user")
                .join(unit)
                .is_file()
        })
        .collect();
        if !local_units.is_empty() {
            let _ = std::process::Command::new("/usr/bin/systemctl")
                .args(["--user", "--no-block", "start"])
                .args(&local_units)
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    let gateway_unit = "enzimos-ai-gateway.service";
    if std::path::Path::new("/usr/lib/systemd/user")
        .join(gateway_unit)
        .is_file()
    {
        let output = std::process::Command::new("/usr/bin/systemctl")
            .args(["--user", "start", gateway_unit])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|_| tr("shell-systemctl-is-unavailable").to_owned())?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(if detail.is_empty() {
                tr("shell-the-ai-gateway-is-not-running").to_owned()
            } else {
                format!("{}: {detail}", tr("shell-the-ai-gateway-is-not-running"))
            });
        }
        let active = std::process::Command::new("/usr/bin/systemctl")
            .args(["--user", "is-active", "--quiet", gateway_unit])
            .stdin(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !active {
            return Err(tr("shell-the-ai-gateway-is-not-running").to_owned());
        }
    }
    Ok(())
}

/// The gateway's configuration as written: the on-device runtime only.
#[must_use]
pub fn starter_providers() -> Value {
    let socket = Service::Inference
        .socket()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    json!({"default_provider": "local", "providers": {"local": {"kind": "local", "socket": socket}}})
}

/// An online provider the user adds; the key stays in a private file the
/// gateway reads, never in the configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct Online {
    pub name: String,
    pub base_url: String,
    pub key: Option<SecretText>,
}

impl std::fmt::Debug for Online {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Online")
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("key", &self.key.is_some())
            .finish()
    }
}

/// Well-known OpenAI-compatible endpoints: (name, base URL).
pub const PRESETS: [(&str, &str); 3] = [
    ("openrouter", "https://openrouter.ai/api/v1"),
    ("openai", "https://api.openai.com/v1"),
    ("groq", "https://api.groq.com/openai/v1"),
];

/// Provider names: 1 to 32 of `a-z`, `0-9` and `-`, starting with a letter.
#[must_use]
pub fn provider_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// An endpoint the gateway accepts: HTTPS, or HTTP on this computer.
#[must_use]
pub fn endpoint(url: &str) -> bool {
    let rest = url.strip_prefix("https://").or_else(|| {
        url.strip_prefix("http://").filter(|r| {
            ["127.0.0.1", "localhost", "[::1]"]
                .iter()
                .any(|h| r.starts_with(h))
        })
    });
    rest.is_some_and(|r| {
        !r.is_empty() && !r.contains(['?', '#', '@', ' ']) && url.is_ascii() && url.len() <= 512
    })
}

/// A change to the gateway's providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderEdit {
    AddOnline(Online),
    /// The ChatGPT sign-in provider, named `chatgpt`.
    AddChatGpt,
    Remove(String),
}

/// What a provider edit does to the keys kept for providers.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyChange {
    /// Save this key in the keyring for the named provider.
    Store(String, SecretText),
    /// Remove the provider's key from the keyring, and a key file an earlier
    /// version wrote for it.
    Forget(String, Option<PathBuf>),
}

/// Applies one edit to a provider configuration; returns what to change
/// in the keyring.
pub fn edit_providers(
    config: &mut Value,
    edit: &ProviderEdit,
) -> Result<Option<KeyChange>, String> {
    if !config["providers"].is_object() {
        config["providers"] = json!({});
    }
    match edit {
        ProviderEdit::AddOnline(online) => {
            if crate::agent_accounts::name(&online.name).is_some() {
                return Err(tr("ai-account-name-taken").into());
            }
            if !provider_name(&online.name) || online.name == "local" {
                return Err(
                    tr("shell-provider-names-are-lowercase-letters-digits-and-hyphens").into(),
                );
            }
            if !endpoint(&online.base_url) {
                return Err(tr("shell-the-address-must-start-with-https").into());
            }
            let key = online
                .key
                .as_ref()
                .map(|key| key.expose_secret().trim())
                .filter(|k| !k.is_empty());
            if key.is_some_and(|k| k.len() > 4096 || !k.bytes().all(|c| (33..=126).contains(&c))) {
                return Err(tr("shell-the-key-is-not-valid").into());
            }
            let replaced = config["providers"][&online.name]["credential_file"]
                .as_str()
                .map(PathBuf::from);
            let mut provider = json!({"kind": "openai-compatible", "enabled": true,
                "base_url": online.base_url.trim_end_matches('/'), "capabilities": ["chat"]});
            if key.is_some() {
                provider["credential_keyring"] = json!(true);
            }
            config["providers"][&online.name] = provider;
            Ok(Some(match key {
                Some(key) => KeyChange::Store(online.name.clone(), SecretText::new(key.to_owned())),
                None => KeyChange::Forget(online.name.clone(), replaced),
            }))
        }
        ProviderEdit::AddChatGpt => {
            config["providers"]["chatgpt"] = json!({"kind": "chatgpt-login", "enabled": true});
            Ok(None)
        }
        ProviderEdit::Remove(name) => {
            if name == "local" {
                return Err(tr("shell-the-on-device-provider-stays").into());
            }
            let removed = config["providers"]
                .as_object_mut()
                .and_then(|providers| providers.remove(name))
                .ok_or_else(|| {
                    tr("shell-that-provider-is-not-approved-in-this-configuration").to_owned()
                })?;
            if config["default_provider"] == json!(name) {
                config["default_provider"] = json!("local");
            }
            Ok(Some(KeyChange::Forget(
                name.clone(),
                removed["credential_file"].as_str().map(PathBuf::from),
            )))
        }
    }
}

fn stage_private(path: &std::path::Path, data: &[u8]) -> Result<tempfile::NamedTempFile, String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let parent = path
        .parent()
        .ok_or_else(|| tr("shell-no-configuration-folder").to_owned())?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|_| tr("shell-the-configuration-folder-cannot-be-created").to_owned())?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
        .map_err(|_| tr("shell-the-configuration-folder-cannot-be-made-private").to_owned())?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())?;
    temporary
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())?;
    temporary
        .write_all(data)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())?;
    Ok(temporary)
}

fn write_private(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    stage_private(path, data)?
        .persist(path)
        .map(drop)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())
}

fn write_private_if_missing(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    match stage_private(path, data)?.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(tr("shell-the-configuration-cannot-be-written").to_owned()),
    }
}

/// Applies `edit` to the gateway's configuration file (written first when
/// missing), keeps the agent harness's provider list in step, and restarts
/// the gateway so it reads the change.
pub fn change_providers(edit: &ProviderEdit) -> Result<(), String> {
    let path = providers_path().ok_or_else(|| tr("shell-no-home-folder").to_owned())?;
    let mut config = match std::fs::read(&path) {
        Ok(raw) => serde_json::from_slice::<Value>(&raw)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| tr("shell-the-assistant-configuration-is-not-valid-json").to_owned())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => starter_providers(),
        Err(_) => return Err(tr("shell-the-configuration-cannot-be-written").into()),
    };
    let keys = edit_providers(&mut config, edit)?;
    // The key is saved before the configuration names it, so the gateway
    // never sees a provider whose key is missing.
    let block_on =
        |work: std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + '_>>| {
            match tokio::runtime::Handle::try_current() {
                Ok(runtime) => runtime.block_on(work),
                Err(_) => tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| tr("ai-keyring-unavailable").to_owned())?
                    .block_on(work),
            }
        };
    match &keys {
        Some(KeyChange::Store(name, key)) => {
            block_on(Box::pin(keyring::store(name, key.expose_secret())))?;
        }
        Some(KeyChange::Forget(name, file)) => {
            block_on(Box::pin(keyring::forget(name)))?;
            // Only a key file inside the credentials folder Settings wrote.
            if let Some(file) = file
                .as_ref()
                .filter(|file| file.parent() == Some(path.with_file_name("credentials").as_path()))
            {
                let _ = std::fs::remove_file(file);
            }
        }
        None => {}
    }
    let text = serde_json::to_vec_pretty(&config)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())?;
    write_private(&path, &text)?;
    if let Ok(Some(mut harness)) = crate::agent_harness::load() {
        let previous = harness.clone();
        let names = config["providers"].as_object().into_iter().flatten();
        if crate::agent_harness::follow_gateway(&mut harness, names.map(|(name, _)| name.clone())) {
            crate::agent_harness::save(&harness, Some(&previous))?;
            user_service_action("try-restart", "enzimos-agent-harness.service");
        }
    }
    user_service_action("restart", "enzimos-ai-gateway.service");
    Ok(())
}

fn user_service_action(action: &str, unit: &str) {
    let _ = std::process::Command::new("systemctl")
        .args(["--user", action, unit])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// The ChatGPT account as the gateway reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatGpt {
    pub signed_in: bool,
    pub email: Option<String>,
    pub waiting: bool,
    pub authorize_url: Option<String>,
    pub error: Option<String>,
}

fn authorize_url(value: &Value) -> Option<String> {
    text(&value["authorize_url"], MAX_REPLY as usize)
        .filter(|url| url.starts_with("https://") || url.starts_with("http://127.0.0.1"))
}

pub fn chatgpt() -> Result<ChatGpt, Failure> {
    match exchange(Service::Gateway, "GET", "/v1/accounts/chatgpt", None)? {
        (200, value) => Ok(ChatGpt {
            signed_in: value["signed_in"] == json!(true),
            email: text(&value["email"], 254),
            waiting: value["waiting"] == json!(true),
            authorize_url: authorize_url(&value),
            error: text(&value["error"], 300),
        }),
        _ => Err(Failure::Invalid),
    }
}

/// Starts a ChatGPT sign-in; returns the page to open in the browser.
pub fn chatgpt_sign_in() -> Result<String, Failure> {
    match exchange(
        Service::Gateway,
        "POST",
        "/v1/accounts/chatgpt/login",
        Some(&json!({"provider": "chatgpt"})),
    )? {
        (200, value) => authorize_url(&value).ok_or(Failure::Invalid),
        (_, value) => Err(Failure::Refused(
            value["error"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
        )),
    }
}

pub fn chatgpt_sign_out() -> Result<(), Failure> {
    match exchange(
        Service::Gateway,
        "POST",
        "/v1/accounts/chatgpt/logout",
        Some(&json!({"provider": "chatgpt"})),
    )? {
        (200, _) => Ok(()),
        (_, value) => Err(Failure::Refused(
            value["error"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn online(name: &str, key: Option<&str>) -> ProviderEdit {
        ProviderEdit::AddOnline(Online {
            name: name.to_owned(),
            base_url: "https://openrouter.ai/api/v1/".to_owned(),
            key: key.map(|key| SecretText::new(key.to_owned())),
        })
    }

    #[test]
    fn provider_keys_go_to_the_keyring_never_the_configuration() {
        let mut config = starter_providers();
        let change = edit_providers(&mut config, &online("openrouter", Some(" sk-or-1 "))).unwrap();
        assert_eq!(
            change,
            Some(KeyChange::Store(
                "openrouter".into(),
                SecretText::new("sk-or-1".into())
            ))
        );
        let provider = &config["providers"]["openrouter"];
        assert_eq!(provider["credential_keyring"], json!(true));
        assert_eq!(provider["base_url"], json!("https://openrouter.ai/api/v1"));
        assert!(provider.get("credential_file").is_none());
        assert!(!config.to_string().contains("sk-or-1"));
    }

    #[test]
    fn removing_or_replacing_a_provider_forgets_its_key() {
        let mut config = starter_providers();
        config["providers"]["old"] = json!({"kind": "openai-compatible", "enabled": true,
            "base_url": "https://api.example.com/v1",
            "credential_file": "/home/u/.config/enzimos/credentials/old.key"});
        config["default_provider"] = json!("old");
        assert_eq!(
            edit_providers(&mut config, &online("old", None)).unwrap(),
            Some(KeyChange::Forget(
                "old".into(),
                Some(PathBuf::from("/home/u/.config/enzimos/credentials/old.key"))
            ))
        );
        assert!(
            config["providers"]["old"]
                .get("credential_keyring")
                .is_none()
        );
        assert_eq!(
            edit_providers(&mut config, &ProviderEdit::Remove("old".into())).unwrap(),
            Some(KeyChange::Forget("old".into(), None))
        );
        assert_eq!(config["default_provider"], json!("local"));
        assert!(edit_providers(&mut config, &ProviderEdit::Remove("local".into())).is_err());
        assert!(edit_providers(&mut config, &online("bad", Some("two words"))).is_err());
        assert!(edit_providers(&mut config, &online("Bad Name", None)).is_err());
    }
}
