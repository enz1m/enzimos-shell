use enzimos_shell::ai_services::{self, Service, ServiceId};
use serde::Serialize;
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type, Value};

const PATH: &str = "/dev/enzim/AI1";
const INTERFACE: &str = "dev.enzim.AI1.Control";
const JOB: &str = "dev.enzim.AI1.Control.Job";
type Dict = HashMap<String, OwnedValue>;
type Options<'a> = HashMap<&'a str, Value<'a>>;

type Result<T> = std::result::Result<T, zbus::Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings_app) struct Snapshot {
    pub services: Vec<Service>,
    pub memory: Memory,
    pub independent_writing: bool,
    pub app_writing_service: bool,
    /// Apps the person chose to always allow, by app.
    pub grants: Vec<AppGrant>,
}

/// An app that may always use some on-device AI services.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings_app) struct AppGrant {
    pub app_id: String,
    /// Its installed name, when it has a plain one.
    pub name: Option<String>,
    pub services: Vec<ServiceId>,
}

/// The service a broker capability id belongs to.
fn grant_service(capability: &str) -> Option<ServiceId> {
    if capability == "text" {
        return Some(ServiceId::Writing);
    }
    ServiceId::ALL
        .into_iter()
        .find(|service| *service != ServiceId::Writing && service.bus_id() == capability)
}

/// Groups `ListGrants` rows by app, keeping only allowed ones.
fn app_grants(rows: &Json) -> Vec<AppGrant> {
    let mut apps: Vec<AppGrant> = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let (Some(app_id), Some(service)) = (
            row["app_id"].as_str().filter(|id| !id.is_empty()),
            row["capability"].as_str().and_then(grant_service),
        ) else {
            continue;
        };
        if row["granted"] != true {
            continue;
        }
        match apps.iter_mut().find(|app| app.app_id == app_id) {
            Some(app) if !app.services.contains(&service) => app.services.push(service),
            Some(_) => {}
            None => apps.push(AppGrant {
                app_id: app_id.to_owned(),
                name: None,
                services: vec![service],
            }),
        }
    }
    apps.sort_by(|a, b| a.app_id.cmp(&b.app_id));
    apps
}

/// The `Name=` of an installed Flatpak's exported desktop entry.
fn flatpak_name(app_id: &str) -> Option<String> {
    let user = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".local/share"))
        })
        .map(|data| data.join("flatpak/exports/share/applications"));
    let file = format!("{app_id}.desktop");
    user.into_iter()
        .chain([std::path::PathBuf::from(
            "/var/lib/flatpak/exports/share/applications",
        )])
        .find_map(|dir| {
            use std::io::Read as _;
            let mut text = String::new();
            std::fs::File::open(dir.join(&file))
                .ok()?
                .take(64 * 1024)
                .read_to_string(&mut text)
                .ok()?;
            let mut entry = false;
            text.lines().find_map(|line| {
                let line = line.trim();
                if line.starts_with('[') {
                    entry = line == "[Desktop Entry]";
                    return None;
                }
                let name = line.strip_prefix("Name=").filter(|_| entry)?.trim();
                (!name.is_empty()
                    && name.chars().count() <= 60
                    && !name.chars().any(char::is_control))
                .then(|| name.to_owned())
            })
        })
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
        if name.as_str() == "dev.enzim.AI1.Error.Unsupported")
}

pub(super) fn cancelled(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::Failure(message) if message == "AI job cancelled")
}

const BUSY: &str = "dev.enzim.AI1.Error.Busy";

pub(in crate::settings_app) fn busy(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::MethodError(name, ..) if name.as_str() == BUSY)
}

fn install_delay(hint: &str, remaining: Duration) -> Option<Duration> {
    let ms = hint.strip_prefix("retry_after_ms=")?.parse::<u32>().ok()?;
    let delay = Duration::from_millis(u64::from(ms.max(500)));
    (delay <= remaining).then_some(delay)
}

pub(in crate::settings_app) fn error_message(error: zbus::Error) -> String {
    if busy(&error) {
        return enzimos_shell::i18n::tr("ai-service-busy").to_owned();
    }
    match error {
        zbus::Error::MethodError(_, Some(message), _) if !message.is_empty() => message,
        error => error.to_string(),
    }
}

/// The channel kept between reads while the AI page is shown.
#[derive(Clone, Default)]
pub(super) struct Channel(Arc<Mutex<Option<Client>>>);

impl Channel {
    fn kept(&self) -> std::sync::MutexGuard<'_, Option<Client>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn close(&self) {
        self.kept().take();
    }

    pub(super) async fn snapshot(&self) -> Option<Snapshot> {
        self.read(&socket().ok()?).await
    }

    async fn read(&self, socket: &Path) -> Option<Snapshot> {
        tokio::time::timeout(Duration::from_secs(3), async {
            let kept = self.kept().take();
            if let Some(client) = kept
                && let Some(snapshot) = client.snapshot().await
            {
                *self.kept() = Some(client);
                return Some(snapshot);
            }
            // The service may have restarted since the last read.
            let client = Client::open(socket).await.ok()?;
            let snapshot = client.snapshot().await?;
            *self.kept() = Some(client);
            Some(snapshot)
        })
        .await
        .ok()
        .flatten()
    }
}

fn socket() -> Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| zbus::Error::Failure("AI runtime directory is unavailable".into()))?;
    Ok(Path::new(&runtime).join("enzimos-ai/trusted.sock"))
}

pub(in crate::settings_app) struct Client(zbus::Connection);

impl Client {
    pub(in crate::settings_app) async fn connect() -> Result<Self> {
        Self::open(&socket()?).await
    }

    async fn open(socket: &Path) -> Result<Self> {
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

    async fn snapshot(&self) -> Option<Snapshot> {
        let services: Vec<Dict> = self.call("ListServices", &()).await.ok()?;
        let models: Vec<Dict> = self.call("ListModels", &(Options::new(),)).await.ok()?;
        let memory: Dict = self.call("GetMemoryPolicy", &()).await.ok()?;
        let services = Json::Array(services.into_iter().map(object).collect());
        let independent_writing = services
            .as_array()?
            .iter()
            .any(|entry| entry["id"] == "writing");
        let app_writing_service = services
            .as_array()?
            .iter()
            .any(|entry| entry["id"] == "text");
        // A broker without remembered grants answers with none.
        let grants: Vec<Dict> = self.call("ListGrants", &()).await.unwrap_or_default();
        let mut grants = app_grants(&Json::Array(grants.into_iter().map(object).collect()));
        for app in &mut grants {
            app.name = flatpak_name(&app.app_id);
        }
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
            grants,
        })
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

    /// Makes an app ask again before it uses on-device AI.
    pub(super) async fn revoke(&self, app_id: &str) -> Result<()> {
        self.call("RevokeGrant", &(app_id, "")).await
    }

    pub(super) async fn remove(&self, model: &str) -> Result<()> {
        self.call("RemoveModel", &(model,)).await
    }

    /// Installs `model`; `select` also makes it the service's model.
    pub(in crate::settings_app) async fn install(
        &self,
        model: &str,
        select: bool,
        progress: &tokio::sync::watch::Sender<Option<u8>>,
    ) -> Result<()> {
        let options = if select {
            Options::from([("select", Value::from(true))])
        } else {
            Options::new()
        };
        self.job("InstallModel", &(model, options), Some(progress), None)
            .await
            .map(|_| ())
    }

    /// The acceleration bundles the service can download for this device and
    /// has not installed: id, title and size.
    pub(in crate::settings_app) async fn acceleration_offers(
        &self,
    ) -> Result<Vec<(String, String, u64)>> {
        let models: Vec<Dict> = self.call("ListModels", &(Options::new(),)).await?;
        Ok(models
            .into_iter()
            .map(object)
            .filter(|model| {
                model["accelerator_bundle"] == true
                    && model["installed"] != true
                    && model["downloadable"] == true
            })
            .filter_map(|model| {
                let id = model["id"].as_str()?.to_owned();
                let title = model["title"].as_str().unwrap_or(&id).to_owned();
                Some((id, title, model["bytes"].as_u64().unwrap_or(0)))
            })
            .collect())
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
        // Busy before a job exists is safe to retry. Never resubmit an accepted job.
        let mut remaining = Duration::from_secs(10);
        let path: OwnedObjectPath = loop {
            let result = self.call(method, body).await;
            if method == "InstallModel"
                && let Err(zbus::Error::MethodError(name, Some(hint), _)) = &result
                && name.as_str() == BUSY
                && let Some(delay) = install_delay(hint, remaining)
            {
                remaining -= delay;
                tokio::time::sleep(delay).await;
                continue;
            }
            break result?;
        };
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
            match header.member().map(zbus::names::MemberName::as_str) {
                Some("Progress") if progress.is_some() => {
                    let (done, total): (u64, u64) = signal.body().deserialize()?;
                    if let Some(percent) = done.saturating_mul(100).checked_div(total)
                        && let Some(progress) = progress
                    {
                        progress.send_replace(Some(percent.min(100) as u8));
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Control;

    #[zbus::interface(name = "dev.enzim.AI1.Control")]
    impl Control {
        fn list_services(&self) -> Vec<Dict> {
            Vec::new()
        }
        fn list_models(&self, _options: Dict) -> Vec<Dict> {
            Vec::new()
        }
        fn get_memory_policy(&self) -> HashMap<&str, Value<'_>> {
            HashMap::from([
                ("revision", Value::from("1")),
                ("min_cap_mib", Value::from(1024u32)),
                ("safe_max_cap_mib", Value::from(4096u32)),
                ("idle_unload_min", Value::from(30u32)),
                ("idle_unload_max", Value::from(3600u32)),
            ])
        }
    }

    #[tokio::test]
    async fn reads_share_a_channel_until_the_service_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trusted.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let served = Arc::new(Mutex::new(Vec::new()));
        let accepted = Arc::clone(&served);
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let connection = zbus::connection::Builder::unix_stream(stream)
                    .server(zbus::Guid::generate())
                    .unwrap()
                    .p2p()
                    .serve_at(PATH, Control)
                    .unwrap()
                    .build()
                    .await
                    .unwrap();
                accepted.lock().unwrap().push(connection);
            }
        });
        let channel = Channel::default();
        for _ in 0..3 {
            assert!(channel.read(&path).await.is_some());
        }
        assert_eq!(served.lock().unwrap().len(), 1);

        let first = served.lock().unwrap()[0].clone();
        first.close().await.unwrap();
        assert!(channel.read(&path).await.is_some());
        assert_eq!(served.lock().unwrap().len(), 2);
        server.abort();
    }
}
