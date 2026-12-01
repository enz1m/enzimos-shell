use enzui_shell::ai_services::{self, Service, ServiceId};
use serde::Serialize;
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::time::Duration;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type, Value};

const PATH: &str = "/org/enzimos/AI1";
const INTERFACE: &str = "org.enzimos.AI1.Control";
const JOB: &str = "org.enzimos.AI1.Control.Job";
type Dict = HashMap<String, OwnedValue>;
type Options<'a> = HashMap<&'a str, Value<'a>>;

type Result<T> = std::result::Result<T, zbus::Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings_app) struct Snapshot {
    pub services: Vec<Service>,
    pub memory: Memory,
    pub independent_writing: bool,
    pub app_writing_service: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings_app) struct Memory {
    pub revision: String,
    pub cap: u32,
    pub minimum: u32,
    pub safe_max: u32,
    pub idle: u32,
    pub idle_min: u32,
    pub idle_max: u32,
    pub ram: u32,
    pub vram: Option<u32>,
    pub vram_max: u32,
}

fn json_value(value: &Value<'_>) -> Json {
    match value {
        Value::U8(n) => json!(n),
        Value::U16(n) => json!(n),
        Value::U32(n) => json!(n),
        Value::U64(n) => json!(n),
        Value::I64(n) => json!(n),
        Value::F64(n) => json!(n),
        Value::Bool(flag) => json!(flag),
        Value::Str(s) => json!(s.as_str()),
        Value::Array(items) => Json::Array(items.iter().map(json_value).collect()),
        Value::Value(inner) => json_value(inner),
        Value::Dict(items) => Json::Object(
            items
                .iter()
                .filter_map(|(key, value)| {
                    let Value::Str(key) = key else { return None };
                    Some((key.as_str().to_owned(), json_value(value)))
                })
                .collect(),
        ),
        _ => Json::Null,
    }
}

fn object(dict: Dict) -> Json {
    Json::Object(
        dict.into_iter()
            .map(|(key, value)| (key, json_value(&value)))
            .collect(),
    )
}

fn number(json: &Json, key: &str) -> u32 {
    json[key]
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .unwrap_or_default()
}

pub(super) fn unsupported(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::MethodError(name, ..)
        if name.as_str() == "org.enzimos.AI1.Error.Unsupported")
}

pub(super) fn cancelled(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::Failure(message) if message == "AI job cancelled")
}

pub(super) fn error_message(error: zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(_, Some(message), _) if !message.is_empty() => message,
        error => error.to_string(),
    }
}

pub(super) struct Client(zbus::Connection);

impl Client {
    pub(super) async fn connect() -> Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| zbus::Error::Failure("AI runtime directory is unavailable".into()))?;
        let socket = std::path::Path::new(&runtime).join("enzimos-ai/trusted.sock");
        let stream = tokio::net::UnixStream::connect(socket).await?;
        zbus::connection::Builder::unix_stream(stream)
            .p2p()
            .build()
            .await
            .map(Self)
    }

    async fn call<B, R>(&self, method: &str, body: &B) -> Result<R>
    where
        B: Serialize + DynamicType,
        R: for<'d> serde::Deserialize<'d> + Type,
    {
        self.0
            .call_method(None::<&str>, PATH, Some(INTERFACE), method, body)
            .await?
            .body()
            .deserialize::<R>()
    }

    pub(super) async fn snapshot() -> Option<Snapshot> {
        tokio::time::timeout(Duration::from_secs(3), async {
            let client = Self::connect().await.ok()?;
            let services: Vec<Dict> = client.call("ListServices", &()).await.ok()?;
            let models: Vec<Dict> = client.call("ListModels", &(Options::new(),)).await.ok()?;
            let memory: Dict = client.call("GetMemoryPolicy", &()).await.ok()?;
            let services = Json::Array(services.into_iter().map(object).collect());
            let independent_writing = services
                .as_array()?
                .iter()
                .any(|entry| entry["id"] == "writing");
            let app_writing_service = services
                .as_array()?
                .iter()
                .any(|entry| entry["id"] == "text");
            let memory = object(memory);
            let revision = memory["revision"].as_str()?.to_owned();
            let minimum = number(&memory, "min_cap_mib");
            let safe_max = number(&memory, "safe_max_cap_mib");
            let idle_min = number(&memory, "idle_unload_min");
            let idle_max = number(&memory, "idle_unload_max");
            if minimum == 0 || safe_max < minimum || idle_min == 0 || idle_max < idle_min {
                return None;
            }
            let vram = memory["gpus"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|gpu| gpu["unified"] == false)
                .map(|gpu| number(gpu, "vram_total_mib"))
                .filter(|mib| *mib > 0)
                .max();
            Some(Snapshot {
                services: ai_services::from_control(
                    &services,
                    &Json::Array(models.into_iter().map(object).collect()),
                ),
                memory: Memory {
                    revision,
                    cap: number(&memory, "cap_mib"),
                    minimum,
                    safe_max,
                    idle: number(&memory, "idle_unload_seconds"),
                    idle_min,
                    idle_max,
                    ram: number(&memory, "ram_total_mib"),
                    vram,
                    vram_max: number(&memory, "gpu_safe_max_mib"),
                },
                independent_writing,
                app_writing_service,
            })
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn set_memory(
        &self,
        key: &'static str,
        number: u32,
        revision: &str,
    ) -> Result<()> {
        let options = Options::from([(key, Value::from(number))]);
        self.call::<_, Dict>("SetMemoryPolicy", &(options, revision))
            .await?;
        Ok(())
    }

    pub(super) async fn select(&self, service: &str, model: &str) -> Result<()> {
        self.call("SelectModel", &(service, model)).await
    }

    pub(super) async fn set_runtime(&self, service: &str, runtime: &str) -> Result<()> {
        self.call("SetRuntime", &(service, runtime)).await
    }

    pub(super) async fn add_model(
        &self,
        service: ServiceId,
        path: &std::path::Path,
    ) -> Result<String> {
        use std::os::unix::fs::OpenOptionsExt as _;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let fd = zbus::zvariant::Fd::from(&file);
        let result: Dict = self
            .call("AddLocalModel", &(fd, service.bus_id(), Options::new()))
            .await?;
        Ok(object(result)["id"].as_str().unwrap_or_default().to_owned())
    }

    pub(super) async fn remove(&self, model: &str) -> Result<()> {
        self.call("RemoveModel", &(model,)).await
    }

    pub(super) async fn install(
        &self,
        model: &str,
        progress: &tokio::sync::watch::Sender<Option<u8>>,
    ) -> Result<()> {
        self.job(
            "InstallModel",
            &(model, Options::new()),
            Some(progress),
            None,
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn benchmark(
        &self,
        service: &str,
        runtime: &str,
        model: &str,
        cancel: &tokio::sync::Notify,
    ) -> Result<Json> {
        let options = Options::from([("model", Value::from(model))]);
        self.job(
            "Benchmark",
            &(service, runtime, options),
            None,
            Some(cancel),
        )
        .await
    }

    async fn job<B: Serialize + DynamicType>(
        &self,
        method: &str,
        body: &B,
        progress: Option<&tokio::sync::watch::Sender<Option<u8>>>,
        cancel: Option<&tokio::sync::Notify>,
    ) -> Result<Json> {
        use iced::futures::StreamExt as _;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(JOB)?
            .build();
        let mut signals = zbus::MessageStream::for_match_rule(rule, &self.0, Some(32)).await?;
        let path: OwnedObjectPath = self.call(method, body).await?;
        let cancelled = async {
            match cancel {
                Some(cancel) => cancel.notified().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(cancelled);
        let mut cancelling = false;
        loop {
            let signal = tokio::select! {
                signal = signals.next() => signal,
                () = &mut cancelled, if !cancelling => {
                    cancelling = true;
                    self.0.call_method(None::<&str>, &path, Some(JOB), "Cancel", &()).await?;
                    continue;
                }
            };
            let Some(signal) = signal else {
                return Err(zbus::Error::Failure("AI job connection closed".into()));
            };
            let signal = signal?;
            let header = signal.header();
            if !header.path().is_some_and(|p| p.as_str() == path.as_str()) {
                continue;
            }
            match header.member().map(|member| member.as_str()) {
                Some("Progress") if progress.is_some() => {
                    let (done, total): (u64, u64) = signal.body().deserialize()?;
                    if let Some(percent) = done.saturating_mul(100).checked_div(total) {
                        if let Some(progress) = progress {
                            progress.send_replace(Some(percent.min(100) as u8));
                        }
                    }
                }
                Some("Finished") => {
                    let (code, results): (u32, Dict) = signal.body().deserialize()?;
                    let result = object(results);
                    return match code {
                        0 => Ok(result),
                        1 => Err(zbus::Error::Failure("AI job cancelled".into())),
                        _ => Err(zbus::Error::Failure(
                            result["message"]
                                .as_str()
                                .unwrap_or("AI job ended without a result")
                                .into(),
                        )),
                    };
                }
                _ => {}
            }
        }
    }
}
