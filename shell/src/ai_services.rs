//! Builds Settings rows from the D-Bus AI control interface or shared HTTP text and speech
//! preferences.

use crate::local_ai::{Inference, ModelOffer, download::Reading};
use std::path::Path;

/// The local AI services, in the order Settings lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServiceId {
    Chat,
    Writing,
    Transcription,
    Speech,
    Ocr,
    Translation,
    Detection,
    ObjectSelection,
    Labels,
    BackgroundRemoval,
    Embeddings,
}

impl ServiceId {
    pub const ALL: [Self; 11] = [
        Self::Chat,
        Self::Writing,
        Self::Transcription,
        Self::Speech,
        Self::Ocr,
        Self::Translation,
        Self::Detection,
        Self::ObjectSelection,
        Self::Labels,
        Self::BackgroundRemoval,
        Self::Embeddings,
    ];

    /// The stable name used in routes, widget ids and the control API.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Writing => "writing-tools",
            Self::Transcription => "transcription",
            Self::Speech => "text-to-speech",
            Self::Ocr => "ocr",
            Self::Translation => "translation",
            Self::Detection => "object-detection",
            Self::ObjectSelection => "object-selection",
            Self::Labels => "image-labels",
            Self::BackgroundRemoval => "background-removal",
            Self::Embeddings => "embeddings",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.key() == key)
    }

    /// The service id `org.enzimos.AI1.Control` uses. Writing Tools runs on
    /// the chat service there, and Voice Typing's own route is `dictation`.
    #[must_use]
    pub fn bus_id(self) -> &'static str {
        match self {
            Self::Chat | Self::Writing => "chat",
            Self::Transcription => "transcription",
            Self::Speech => "speech",
            Self::Ocr => "ocr",
            Self::Translation => "translation",
            Self::Detection => "vision.detect",
            Self::ObjectSelection => "image.segment",
            Self::Labels => "vision.labels",
            Self::BackgroundRemoval => "image.remove-background",
            Self::Embeddings => "embeddings",
        }
    }

    /// The Settings section that holds this service's options.
    #[must_use]
    pub fn section_route(self) -> &'static str {
        match self {
            Self::Chat => "ai/chat",
            Self::Writing => "ai/writing-tools",
            Self::Transcription => "ai/voice-typing",
            Self::Speech => "ai/text-to-speech",
            Self::Ocr => "ai/ocr",
            Self::Translation => "ai/translation",
            Self::Detection => "ai/object-detection",
            Self::ObjectSelection => "ai/object-selection",
            Self::Labels => "ai/image-labels",
            Self::BackgroundRemoval => "ai/background-removal",
            Self::Embeddings => "ai/embeddings",
        }
    }

    /// The row in the "AI services" list.
    #[must_use]
    pub fn row_route(self) -> &'static str {
        match self {
            Self::Chat => "ai/service-chat",
            Self::Writing => "ai/service-writing-tools",
            Self::Transcription => "ai/service-transcription",
            Self::Speech => "ai/service-text-to-speech",
            Self::Ocr => "ai/service-ocr",
            Self::Translation => "ai/service-translation",
            Self::Detection => "ai/service-object-detection",
            Self::ObjectSelection => "ai/service-object-selection",
            Self::Labels => "ai/service-image-labels",
            Self::BackgroundRemoval => "ai/service-background-removal",
            Self::Embeddings => "ai/service-embeddings",
        }
    }

    #[must_use]
    pub fn title_key(self) -> &'static str {
        match self {
            Self::Chat => "ai-service-chat",
            Self::Writing => "ai-service-writing",
            Self::Transcription => "ai-service-transcription",
            Self::Speech => "ai-service-speech",
            Self::Ocr => "ai-service-ocr",
            Self::Translation => "ai-service-translation",
            Self::Detection => "ai-service-detection",
            Self::ObjectSelection => "ai-service-object-selection",
            Self::Labels => "ai-service-labels",
            Self::BackgroundRemoval => "ai-service-background-removal",
            Self::Embeddings => "ai-service-embeddings",
        }
    }

    /// One plain sentence on what the service does for the user.
    #[must_use]
    pub fn summary_key(self) -> &'static str {
        match self {
            Self::Chat => "ai-service-chat-summary",
            Self::Writing => "ai-service-writing-summary",
            Self::Transcription => "ai-service-transcription-summary",
            Self::Speech => "ai-service-speech-summary",
            Self::Ocr => "ai-service-ocr-summary",
            Self::Translation => "ai-service-translation-summary",
            Self::Detection => "ai-service-detection-summary",
            Self::ObjectSelection => "ai-service-object-selection-summary",
            Self::Labels => "ai-service-labels-summary",
            Self::BackgroundRemoval => "ai-service-background-removal-summary",
            Self::Embeddings => "ai-service-embeddings-summary",
        }
    }

    #[must_use]
    pub fn icon(self) -> &'static str {
        match self {
            Self::Chat => "message-circle",
            Self::Writing => "pencil-line",
            Self::Transcription => "mic",
            Self::Speech => "volume-2",
            Self::Ocr => "scan-text",
            Self::Translation => "languages",
            Self::Detection => "scan-eye",
            Self::ObjectSelection => "scan-line",
            Self::Labels => "tag",
            Self::BackgroundRemoval => "image",
            Self::Embeddings => "waypoints",
        }
    }

    // The registry kind the HTTP API keeps this service's models under.
    fn http_kind(self) -> Option<Kind> {
        match self {
            Self::Chat | Self::Writing => Some(Kind::Text),
            Self::Transcription => Some(Kind::Speech),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Speech,
}

/// Whether a service can be used now, and if not, why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    /// A model is installed and the service answers.
    Ready,
    /// A model is downloading; the percentage once the size is known.
    Downloading(Option<u8>),
    /// A catalog model can be downloaded.
    NotInstalled,
    /// The AI service reports that this computer cannot run it.
    Unsupported,
    /// The installed AI service does not offer this service yet.
    NeedsUpdate,
    /// On-device AI is turned off.
    Off,
}

/// A model the service can use: installed, or offered by the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub title: String,
    /// The download size, as the catalog prints it (`487 MB`).
    pub size: Option<String>,
    pub description: Option<String>,
    pub installed: bool,
    pub removable: bool,
    pub accelerator_bundle: bool,
    /// The catalog offers it, but no installed runtime can run it.
    pub needs_runtime: bool,
    pub download: Option<Reading>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    pub id: ServiceId,
    pub availability: Availability,
    /// The model the service uses now.
    pub model: Option<String>,
    pub models: Vec<Model>,
    /// The runtimes the user may choose, `auto` first.
    pub runtimes: Vec<String>,
    pub runtime: String,
    /// Services whose runtime changes with this one's.
    pub runtime_shared_with: Vec<ServiceId>,
    /// A model file can be added for this service.
    pub importable: bool,
}

impl Service {
    pub fn installed(&self) -> impl Iterator<Item = &Model> {
        self.models.iter().filter(|model| model.installed)
    }
}

/// What the page needs from one read of the older HTTP services.
pub struct HttpInputs<'a> {
    pub inference: Option<&'a Inference>,
    pub enabled: bool,
    pub offers: &'a [ModelOffer],
    pub downloads: &'a [Reading],
    /// The model Writing Tools uses when one is chosen.
    pub writing_model: Option<&'a str>,
    /// The model the Assistant uses when it runs on this computer.
    pub assistant_model: Option<&'a str>,
}

/// Builds every service row from the HTTP preferences API.
#[must_use]
pub fn from_http(inputs: &HttpInputs<'_>) -> Vec<Service> {
    ServiceId::ALL
        .into_iter()
        .map(|id| http_service(id, inputs))
        .collect()
}

fn http_service(id: ServiceId, inputs: &HttpInputs<'_>) -> Service {
    let Some(kind) = id.http_kind() else {
        return Service {
            id,
            availability: if inputs.enabled {
                Availability::NeedsUpdate
            } else {
                Availability::Off
            },
            model: None,
            models: Vec::new(),
            runtimes: Vec::new(),
            runtime: String::new(),
            runtime_shared_with: Vec::new(),
            importable: false,
        };
    };
    let registered: &[String] = match (inputs.inference, kind) {
        (Some(inference), Kind::Text) => &inference.models,
        (Some(inference), Kind::Speech) => &inference.speech_models,
        (None, _) => &[],
    };
    let title = |id: &str| {
        inputs
            .offers
            .iter()
            .find(|offer| offer.id == id)
            .map(|offer| offer.title.clone())
            .or_else(|| inputs.inference?.model_titles.get(id).cloned())
            .unwrap_or_else(|| id.to_owned())
    };
    let download = |id: &str| {
        inputs
            .downloads
            .iter()
            .find(|reading| reading.model == id)
            .cloned()
    };
    let mut models: Vec<Model> = registered
        .iter()
        .map(|model| {
            let offer = inputs.offers.iter().find(|offer| offer.id == *model);
            Model {
                id: model.clone(),
                title: title(model),
                size: offer.map(|offer| offer.size.clone()),
                description: offer.map(|offer| offer.description.clone()),
                installed: true,
                removable: offer.is_some_and(|offer| offer.removable),
                accelerator_bundle: false,
                needs_runtime: false,
                download: None,
            }
        })
        .collect();
    // Streaming speech assets belong to Voice Typing's own engine.
    for offer in inputs.offers.iter().filter(|offer| {
        !offer.streaming
            && offer.speech == (kind == Kind::Speech)
            && !registered.contains(&offer.id)
    }) {
        models.push(Model {
            id: offer.id.clone(),
            title: offer.title.clone(),
            size: Some(offer.size.clone()),
            description: Some(offer.description.clone()),
            installed: false,
            removable: offer.removable,
            accelerator_bundle: false,
            needs_runtime: offer.needs_runtime,
            download: download(&offer.id),
        });
    }
    let model = inputs.inference.and_then(|inference| match id {
        ServiceId::Chat => inputs
            .assistant_model
            .filter(|model| registered.iter().any(|m| m == model))
            .or_else(|| {
                Some(inference.preferences.default_model.as_str())
                    .filter(|model| registered.iter().any(|m| m == model))
            })
            .or_else(|| registered.first().map(String::as_str))
            .map(str::to_owned),
        ServiceId::Writing => inputs
            .writing_model
            .filter(|model| registered.iter().any(|m| m == model))
            .or_else(|| {
                Some(inference.preferences.default_model.as_str())
                    .filter(|model| registered.iter().any(|m| m == model))
            })
            .or_else(|| registered.first().map(String::as_str))
            .map(str::to_owned),
        _ => inference.voice_model().map(str::to_owned),
    });
    let downloading = models
        .iter()
        .filter_map(|model| model.download.as_ref())
        .find(|reading| reading.pending());
    let availability = if !inputs.enabled {
        Availability::Off
    } else if model.is_some() {
        Availability::Ready
    } else if let Some(reading) = downloading {
        Availability::Downloading(match reading.phase {
            crate::local_ai::download::Phase::Downloading { total, .. } if total > 0 => {
                Some((reading.fraction() * 100.0).round().clamp(0.0, 100.0) as u8)
            }
            _ => None,
        })
    } else if models
        .iter()
        .any(|model| !model.installed && !model.needs_runtime)
    {
        Availability::NotInstalled
    } else if models.iter().any(|model| model.needs_runtime) {
        Availability::Unsupported
    } else {
        Availability::NotInstalled
    };
    let (runtimes, runtime, shared) = match (inputs.inference, kind) {
        (Some(inference), Kind::Text) => {
            let mut runtimes = vec!["auto".to_owned()];
            runtimes.extend(inference.installed_runtimes.iter().cloned());
            if !runtimes.contains(&inference.preferences.backend) {
                runtimes.push(inference.preferences.backend.clone());
            }
            let other = if id == ServiceId::Chat {
                ServiceId::Writing
            } else {
                ServiceId::Chat
            };
            (runtimes, inference.preferences.backend.clone(), vec![other])
        }
        // The speech worker runs on the processor only.
        (Some(_), Kind::Speech) => (vec!["cpu".to_owned()], "cpu".to_owned(), Vec::new()),
        (None, _) => (Vec::new(), String::new(), Vec::new()),
    };
    Service {
        id,
        availability,
        model,
        models,
        runtimes,
        runtime,
        runtime_shared_with: shared,
        importable: true,
    }
}

/// Builds every service row from `org.enzimos.AI1.Control`'s
/// `ListServices` and `ListModels` answers, each an array of the entries'
/// dictionaries. Unknown services, states and fields are ignored, as the
/// interface asks.
#[must_use]
pub fn from_control(services: &serde_json::Value, models: &serde_json::Value) -> Vec<Service> {
    let entries = services.as_array().map_or(&[][..], Vec::as_slice);
    let offers = models.as_array().map_or(&[][..], Vec::as_slice);
    let separate_writing = entries.iter().any(|entry| entry["id"] == "writing");
    let text = |value: &serde_json::Value, field: &str| {
        value[field].as_str().unwrap_or_default().to_owned()
    };
    let serves = |model: &serde_json::Value, bus: &str| {
        model["services"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == bus))
    };
    ServiceId::ALL
        .into_iter()
        .map(|id| {
            let bus = if id == ServiceId::Writing && separate_writing {
                "writing"
            } else if id == ServiceId::Writing && entries.iter().any(|entry| entry["id"] == "text")
            {
                "text"
            } else {
                id.bus_id()
            };
            let Some(entry) = entries.iter().find(|entry| entry["id"] == bus) else {
                return Service {
                    id,
                    availability: Availability::NeedsUpdate,
                    model: None,
                    models: Vec::new(),
                    runtimes: Vec::new(),
                    runtime: String::new(),
                    runtime_shared_with: Vec::new(),
                    importable: false,
                };
            };
            let models: Vec<Model> = offers
                .iter()
                .filter(|model| serves(model, bus))
                .map(|model| {
                    let installed = model["installed"] == true;
                    Model {
                        id: text(model, "id"),
                        title: Some(text(model, "title"))
                            .filter(|title| !title.is_empty())
                            .unwrap_or_else(|| text(model, "id")),
                        size: model["bytes"]
                            .as_u64()
                            .filter(|bytes| *bytes > 0)
                            .map(|bytes| {
                                let mib = bytes.div_ceil(1024 * 1024);
                                if mib < 1024 {
                                    format!("{mib} MB")
                                } else {
                                    format!("{} GB", gigabytes(mib))
                                }
                            }),
                        description: None,
                        installed,
                        removable: model["removable"] == true,
                        accelerator_bundle: model["accelerator_bundle"] == true,
                        needs_runtime: !installed && model["downloadable"] != true,
                        download: None,
                    }
                })
                .collect();
            let model = Some(text(entry, "model")).filter(|model| !model.is_empty());
            let availability = match entry["state"].as_str() {
                _ if entry["enabled"] == false => Availability::Off,
                Some("ready") if model.is_some() => Availability::Ready,
                Some("unavailable") => Availability::Unsupported,
                Some("disabled") => Availability::Off,
                _ => Availability::NotInstalled,
            };
            let mut runtimes = vec!["auto".to_owned()];
            runtimes.extend(
                entry["runtimes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|runtime| runtime["available"] != false)
                    .filter_map(|runtime| runtime["id"].as_str().map(str::to_owned)),
            );
            let runtime = Some(text(entry, "runtime"))
                .filter(|runtime| !runtime.is_empty())
                .unwrap_or_else(|| "auto".to_owned());
            let shared = match id {
                ServiceId::Chat if !separate_writing => vec![ServiceId::Writing],
                ServiceId::Writing if !separate_writing => vec![ServiceId::Chat],
                _ => Vec::new(),
            };
            Service {
                id,
                availability,
                model,
                models,
                runtimes,
                runtime,
                runtime_shared_with: shared,
                importable: true,
            }
        })
        .collect()
}

/// A runtime's name for people.
#[must_use]
pub fn runtime_title_key(runtime: &str) -> Option<&'static str> {
    Some(match runtime {
        "auto" => "ai-runtime-auto",
        "cpu" => "ai-runtime-cpu",
        "vulkan" => "ai-runtime-vulkan",
        "sycl" => "ai-runtime-sycl",
        "cuda" => "ai-runtime-cuda",
        "openvino-cpu" => "ai-runtime-openvino-cpu",
        "openvino-gpu" => "ai-runtime-openvino-gpu",
        "openvino-npu" => "ai-runtime-openvino-npu",
        _ => return None,
    })
}

/// Whether a runtime uses the graphics processor.
#[must_use]
pub fn runtime_uses_gpu(runtime: &str) -> bool {
    matches!(runtime, "vulkan" | "sycl" | "cuda")
}

/// A graphics adapter and the memory it reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gpu {
    pub vendor: Vendor,
    /// Dedicated graphics memory, when the driver reports it.
    pub memory_mib: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vendor {
    Amd,
    Intel,
    Nvidia,
    #[default]
    Other,
}

/// The memory this computer has for AI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hardware {
    pub memory_mib: Option<u64>,
    pub gpus: Vec<Gpu>,
}

impl Hardware {
    /// The largest dedicated graphics memory.
    #[must_use]
    pub fn gpu_memory_mib(&self) -> Option<u64> {
        self.gpus.iter().filter_map(|gpu| gpu.memory_mib).max()
    }
}

/// `MemTotal` from `/proc/meminfo`, in MiB.
#[must_use]
pub fn parse_meminfo(text: &str) -> Option<u64> {
    let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
    let mut fields = line.split_whitespace().skip(1);
    let kib: u64 = fields.next()?.parse().ok()?;
    (fields.next() == Some("kB")).then_some(kib / 1024)
}

/// Reads one DRM card's vendor and dedicated memory from sysfs.
#[must_use]
pub fn read_gpu(device: &Path) -> Option<Gpu> {
    let read = |name: &str| std::fs::read_to_string(device.join(name)).ok();
    let vendor = match read("vendor")?.trim() {
        "0x1002" => Vendor::Amd,
        "0x8086" => Vendor::Intel,
        "0x10de" => Vendor::Nvidia,
        _ => Vendor::Other,
    };
    let memory_mib = read("mem_info_vram_total")
        .and_then(|bytes| bytes.trim().parse::<u64>().ok())
        .map(|bytes| bytes / (1024 * 1024))
        .filter(|mib| *mib > 0);
    Some(Gpu { vendor, memory_mib })
}

/// The memory and graphics adapters of this computer.
#[must_use]
pub fn read_hardware() -> Hardware {
    let memory_mib = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .as_deref()
        .and_then(parse_meminfo);
    let mut gpus = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        let mut cards: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            // `card0`, not connectors such as `card0-DP-1`.
            .filter(|name| {
                name.strip_prefix("card")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .collect();
        cards.sort();
        gpus.extend(
            cards.iter().take(4).filter_map(|card| {
                read_gpu(&Path::new("/sys/class/drm").join(card).join("device"))
            }),
        );
    }
    Hardware { memory_mib, gpus }
}

/// The step the memory limit moves by.
pub const MEMORY_STEP_MIB: u32 = 256;
/// The lowest memory limit the AI service accepts.
pub const MIN_MEMORY_MIB: u32 = 1024;
/// The highest memory limit the HTTP preferences API accepts.
pub const HTTP_MAX_MEMORY_MIB: u32 = 2048;
/// The lowest memory limit the HTTP preferences API accepts.
pub const HTTP_MIN_MEMORY_MIB: u32 = 256;

/// The AI memory limit for this much memory when nobody has changed it:
/// 2.4 GB up to 8 GB, then 256 MB more per gigabyte, at most 6 GB
/// (`org.enzimos.AI1.Control`, `default_cap_mib`).
#[must_use]
pub fn default_memory_mib(ram_mib: u64) -> u32 {
    let extra = ram_mib.saturating_sub(8 * 1024) / 1024;
    u32::try_from((2400 + extra * 256).min(6144)).unwrap_or(6144)
}

/// The largest AI memory limit that leaves the rest of the system room:
/// the smaller of 60% of the memory and all of it but 3 GB, never below the
/// default (`safe_max_cap_mib`).
#[must_use]
pub fn safe_memory_max(hardware: &Hardware) -> u32 {
    let ram = hardware.memory_mib.unwrap_or(0);
    let safe = (ram * 60 / 100).min(ram.saturating_sub(3072));
    let safe = u32::try_from(safe).unwrap_or(u32::MAX) / MEMORY_STEP_MIB * MEMORY_STEP_MIB;
    safe.max(default_memory_mib(ram))
}

/// The graphics memory models may use: 85% of the largest dedicated
/// graphics memory (`gpu_safe_max_mib`). Integrated graphics share the
/// system memory, so they count against the memory limit instead.
#[must_use]
pub fn safe_gpu_max(hardware: &Hardware) -> Option<u32> {
    hardware
        .gpu_memory_mib()
        .map(|mib| u32::try_from(mib * 85 / 100).unwrap_or(u32::MAX))
}

/// The memory limits Settings offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRange {
    pub min: u32,
    /// What the user may choose: the safe maximum, capped at what the
    /// service accepts, and never below the current value.
    pub max: u32,
    pub safe: u32,
    /// What the installed AI service accepts.
    pub service_max: u32,
}

#[must_use]
pub fn memory_range(
    hardware: &Hardware,
    current: u32,
    service_min: u32,
    service_max: u32,
) -> MemoryRange {
    let safe = safe_memory_max(hardware);
    MemoryRange {
        min: service_min,
        max: safe.min(service_max).max(current).max(service_min),
        safe,
        service_max,
    }
}

impl MemoryRange {
    /// The limits offered: every step in range, and the current value.
    /// A step that reads the same as the current value or a limit
    /// (2,304 and 2,400 MiB are both "2.3 GB") is left out.
    #[must_use]
    pub fn choices(&self, current: u32) -> Vec<u32> {
        let steps = (self.min.div_ceil(MEMORY_STEP_MIB)..=self.max / MEMORY_STEP_MIB)
            .map(|step| step * MEMORY_STEP_MIB);
        let mut values = vec![current];
        for value in [self.min, self.max].into_iter().chain(steps) {
            let label = gigabytes(value.into());
            if !values.iter().any(|v| gigabytes((*v).into()) == label) {
                values.push(value);
            }
        }
        values.sort_unstable();
        values
    }
}

/// A memory size in gigabytes with one decimal, as the page shows it.
#[must_use]
pub fn gigabytes(mib: u64) -> String {
    let tenths = (mib * 10 + 512) / 1024;
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// The idle unload delays Settings offers, in seconds.
pub const IDLE_CHOICES: [u32; 6] = [5, 10, 30, 60, 300, 900];

/// Benchmark results are kept per model and runtime.
pub type BenchmarkKey = (String, String);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_ai::{InferencePreferences, download::Phase};
    use std::collections::BTreeMap;

    fn inference(models: &[&str], speech: &[&str], runtimes: &[&str], backend: &str) -> Inference {
        Inference {
            revision: "0".repeat(64),
            persistent: true,
            preferences: InferencePreferences {
                cpu_threads: None,
                memory_mib: 1900,
                idle_seconds: 60,
                context: None,
                backend: backend.to_owned(),
                default_model: models.first().copied().unwrap_or_default().to_owned(),
                gpu_device: None,
                processing_unit: None,
            },
            models: models.iter().map(|m| (*m).to_owned()).collect(),
            default_context: None,
            default_limits: None,
            speech_models: speech.iter().map(|m| (*m).to_owned()).collect(),
            model_titles: BTreeMap::from([("lfm3".to_owned(), "LFM3 2B".to_owned())]),
            speech_default: None,
            loaded_model: None,
            backend: None,
            jobs: 0,
            failure: None,
            peak_rss_mib: None,
            installed_runtimes: runtimes.iter().map(|r| (*r).to_owned()).collect(),
            gpus: Vec::new(),
            processing_units: Vec::new(),
            acceleration_hardware: Default::default(),
        }
    }

    fn offer(id: &str, speech: bool, added: bool) -> ModelOffer {
        ModelOffer {
            id: id.to_owned(),
            title: id.to_uppercase(),
            size: "487 MB".to_owned(),
            description: "A model".to_owned(),
            speech,
            streaming: false,
            needs_runtime: false,
            added,
            default: false,
            removable: added,
        }
    }

    fn service(services: &[Service], id: ServiceId) -> &Service {
        services.iter().find(|s| s.id == id).unwrap()
    }

    #[test]
    fn http_lists_every_service_in_order() {
        let services = from_http(&HttpInputs {
            inference: None,
            enabled: true,
            offers: &[],
            downloads: &[],
            writing_model: None,
            assistant_model: None,
        });
        assert_eq!(
            services.iter().map(|s| s.id).collect::<Vec<_>>(),
            ServiceId::ALL
        );
        for id in [
            ServiceId::Speech,
            ServiceId::Ocr,
            ServiceId::Translation,
            ServiceId::Detection,
            ServiceId::BackgroundRemoval,
            ServiceId::Embeddings,
        ] {
            assert_eq!(
                service(&services, id).availability,
                Availability::NeedsUpdate
            );
            assert!(!service(&services, id).importable);
        }
    }

    #[test]
    fn http_text_services_share_the_runtime_and_pick_their_models() {
        let inference = inference(
            &["lfm3", "qwen"],
            &["whisper-base"],
            &["cpu", "vulkan"],
            "vulkan",
        );
        let offers = [offer("lfm3", false, true), offer("gemma", false, false)];
        let services = from_http(&HttpInputs {
            inference: Some(&inference),
            enabled: true,
            offers: &offers,
            downloads: &[],
            writing_model: Some("qwen"),
            assistant_model: Some("missing"),
        });
        let chat = service(&services, ServiceId::Chat);
        assert_eq!(chat.availability, Availability::Ready);
        assert_eq!(chat.model.as_deref(), Some("lfm3"));
        assert_eq!(chat.runtimes, ["auto", "cpu", "vulkan"]);
        assert_eq!(chat.runtime, "vulkan");
        assert_eq!(chat.runtime_shared_with, [ServiceId::Writing]);
        assert_eq!(
            chat.models
                .iter()
                .map(|m| (m.id.as_str(), m.installed))
                .collect::<Vec<_>>(),
            [("lfm3", true), ("qwen", true), ("gemma", false)]
        );
        assert_eq!(chat.models[0].title, "LFM3");
        assert!(chat.models[0].removable);
        let writing = service(&services, ServiceId::Writing);
        assert_eq!(writing.model.as_deref(), Some("qwen"));
        let transcription = service(&services, ServiceId::Transcription);
        assert_eq!(transcription.model.as_deref(), Some("whisper-base"));
        assert_eq!(transcription.runtimes, ["cpu"]);
    }

    #[test]
    fn http_reports_downloads_and_missing_models() {
        let inference = inference(&[], &[], &["cpu"], "auto");
        let offers = [
            offer("whisper-small", true, false),
            offer("gemma", false, false),
        ];
        let downloads = [Reading {
            model: "whisper-small".to_owned(),
            phase: Phase::Downloading {
                done: 25,
                total: 100,
            },
            worker: 1,
            start: 0,
        }];
        let services = from_http(&HttpInputs {
            inference: Some(&inference),
            enabled: true,
            offers: &offers,
            downloads: &downloads,
            writing_model: None,
            assistant_model: None,
        });
        assert_eq!(
            service(&services, ServiceId::Transcription).availability,
            Availability::Downloading(Some(25))
        );
        assert_eq!(
            service(&services, ServiceId::Chat).availability,
            Availability::NotInstalled
        );
        let off = from_http(&HttpInputs {
            inference: Some(&inference),
            enabled: false,
            offers: &offers,
            downloads: &downloads,
            writing_model: None,
            assistant_model: None,
        });
        assert!(off.iter().all(|s| s.availability == Availability::Off));
    }

    #[test]
    fn http_marks_models_no_runtime_can_run() {
        let inference = inference(&[], &[], &["cpu"], "auto");
        let mut gpu_only = offer("big", false, false);
        gpu_only.needs_runtime = true;
        let services = from_http(&HttpInputs {
            inference: Some(&inference),
            enabled: true,
            offers: &[gpu_only],
            downloads: &[],
            writing_model: None,
            assistant_model: None,
        });
        assert_eq!(
            service(&services, ServiceId::Chat).availability,
            Availability::Unsupported
        );
    }

    #[test]
    fn meminfo_total_in_mib() {
        let text = "MemTotal:       16303428 kB\nMemFree:         1000 kB\n";
        assert_eq!(parse_meminfo(text), Some(15921));
        assert_eq!(parse_meminfo("MemFree: 1 kB\n"), None);
        assert_eq!(parse_meminfo("MemTotal: 12 MB\n"), None);
    }

    #[test]
    fn gpu_memory_from_sysfs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("vendor"), "0x1002\n").unwrap();
        std::fs::write(dir.path().join("mem_info_vram_total"), "8573157376\n").unwrap();
        assert_eq!(
            read_gpu(dir.path()),
            Some(Gpu {
                vendor: Vendor::Amd,
                memory_mib: Some(8176)
            })
        );
        std::fs::write(dir.path().join("vendor"), "0x8086\n").unwrap();
        std::fs::remove_file(dir.path().join("mem_info_vram_total")).unwrap();
        assert_eq!(
            read_gpu(dir.path()),
            Some(Gpu {
                vendor: Vendor::Intel,
                memory_mib: None
            })
        );
    }

    #[test]
    fn safe_maximum_leaves_the_system_room() {
        let laptop = Hardware {
            memory_mib: Some(7_800),
            gpus: vec![Gpu {
                vendor: Vendor::Intel,
                memory_mib: None,
            }],
        };
        assert_eq!(default_memory_mib(7_800), 2400);
        assert_eq!(safe_memory_max(&laptop), 4608);
        assert_eq!(safe_gpu_max(&laptop), None);
        let desktop = Hardware {
            memory_mib: Some(32_000),
            gpus: vec![Gpu {
                vendor: Vendor::Amd,
                memory_mib: Some(8_192),
            }],
        };
        assert_eq!(default_memory_mib(32_000), 6144);
        assert_eq!(safe_memory_max(&desktop), 19_200 / 256 * 256);
        assert_eq!(safe_gpu_max(&desktop), Some(6963));
        let sixteen = Hardware {
            memory_mib: Some(15_921),
            gpus: Vec::new(),
        };
        assert_eq!(default_memory_mib(15_921), 2400 + 7 * 256);
        assert_eq!(safe_memory_max(&sixteen), 9552 / 256 * 256);
        assert_eq!(safe_memory_max(&Hardware::default()), 2400);
    }

    #[test]
    fn memory_choices_stop_at_what_the_service_accepts() {
        let desktop = Hardware {
            memory_mib: Some(32_000),
            gpus: Vec::new(),
        };
        let range = memory_range(&desktop, 1900, HTTP_MIN_MEMORY_MIB, HTTP_MAX_MEMORY_MIB);
        assert_eq!(range.max, 2048);
        assert!(range.safe > range.max);
        assert_eq!(
            range.choices(1900),
            [256, 512, 768, 1024, 1280, 1536, 1792, 1900, 2048]
        );
        let range = memory_range(&desktop, 2400, MIN_MEMORY_MIB, 19_200);
        assert_eq!(range.max, 19_200 / 256 * 256);
        assert_eq!(range.choices(2400).first(), Some(&1024));
        assert!(range.choices(2400).contains(&2400));
        // Both values round to the same visible label.
        let labels: Vec<_> = range
            .choices(2400)
            .iter()
            .map(|mib| gigabytes((*mib).into()))
            .collect();
        assert!(!range.choices(2400).contains(&2304), "{labels:?}");
        let mut unique = labels.clone();
        unique.dedup();
        assert_eq!(unique, labels);
        let range = memory_range(&desktop, 2048, 256, 1024);
        assert_eq!(range.max, 2048);
    }

    #[test]
    fn control_lists_every_service_and_its_models() {
        let services = serde_json::json!([
            {"id": "chat", "state": "ready", "enabled": true, "model": "lfm3",
             "runtime": "vulkan", "runtimes": [
                {"id": "cpu", "available": true, "qualified": true},
                {"id": "vulkan", "available": true, "qualified": false},
                {"id": "cuda", "available": false}]},
            {"id": "image.segment", "state": "installable", "enabled": true},
            {"id": "ocr", "state": "installable", "enabled": true, "model": "",
             "runtime": "cpu", "runtimes": [{"id": "cpu", "available": true}]},
            {"id": "speech", "state": "ready", "enabled": false, "model": "kokoro"},
            {"id": "translation", "state": "unavailable", "enabled": true, "model": ""},
            {"id": "vision.labels", "state": "ready", "enabled": true, "model": "x"},
            {"id": "future", "state": "ready"}
        ]);
        let models = serde_json::json!([
            {"id": "lfm3", "title": "LFM3 2B", "services": ["chat"], "installed": true,
             "removable": false, "bytes": 1_610_612_736u64},
            {"id": "mobilesam-vit-t", "title": "MobileSAM", "services": ["image.segment"],
             "bytes": 44_471_466, "installed": false, "downloadable": true},
            {"id": "paddle", "title": "PaddleOCR", "services": ["ocr"], "installed": false,
             "bytes": 12_845_564, "downloadable": true, "removable": true},
            {"id": "big", "services": ["ocr"], "installed": false, "downloadable": false},
            {"id": "mobilenet", "title": "MobileNetV4", "services": ["vision.labels"],
             "installed": false, "bytes": 38_900_000, "downloadable": true, "removable": true}
        ]);
        let all = from_control(&services, &models);
        assert_eq!(all.iter().map(|s| s.id).collect::<Vec<_>>(), ServiceId::ALL);
        let chat = service(&all, ServiceId::Chat);
        assert_eq!(chat.availability, Availability::Ready);
        assert_eq!(chat.model.as_deref(), Some("lfm3"));
        assert_eq!(chat.runtimes, ["auto", "cpu", "vulkan"]);
        assert_eq!(chat.runtime, "vulkan");
        assert_eq!(chat.models[0].title, "LFM3 2B");
        assert_eq!(chat.models[0].size.as_deref(), Some("1.5 GB"));
        assert_eq!(
            service(&all, ServiceId::Writing).model.as_deref(),
            Some("lfm3")
        );
        let mut with_writing = services;
        with_writing
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "id": "text", "state": "disabled", "enabled": false, "model": "lfm3",
            }));
        let with_writing = from_control(&with_writing, &models);
        assert_eq!(
            service(&with_writing, ServiceId::Chat).availability,
            Availability::Ready
        );
        let writing = service(&with_writing, ServiceId::Writing);
        assert_eq!(writing.availability, Availability::Off);
        assert_eq!(writing.runtime_shared_with, [ServiceId::Chat]);
        let selection = service(&all, ServiceId::ObjectSelection);
        assert_eq!(selection.availability, Availability::NotInstalled);
        assert_eq!(selection.models[0].id, "mobilesam-vit-t");
        assert_eq!(selection.models[0].size.as_deref(), Some("43 MB"));
        assert!(!selection.models[0].needs_runtime);
        assert!(
            service(&all, ServiceId::Detection)
                .models
                .iter()
                .all(|model| model.id != "mobilesam-vit-t")
        );
        let ocr = service(&all, ServiceId::Ocr);
        assert_eq!(ocr.availability, Availability::NotInstalled);
        assert_eq!(ocr.models[0].size.as_deref(), Some("13 MB"));
        assert_eq!(
            ocr.models
                .iter()
                .map(|m| (m.id.as_str(), m.needs_runtime))
                .collect::<Vec<_>>(),
            [("paddle", false), ("big", true)]
        );
        assert_eq!(
            service(&all, ServiceId::Speech).availability,
            Availability::Off
        );
        assert_eq!(
            service(&all, ServiceId::Translation).availability,
            Availability::Unsupported
        );
        // Labels are not the detection service; an absent id needs an update.
        assert_eq!(
            service(&all, ServiceId::Detection).availability,
            Availability::NeedsUpdate
        );
        let labels = service(&all, ServiceId::Labels);
        assert_eq!(labels.availability, Availability::Ready);
        assert_eq!(
            labels
                .models
                .iter()
                .map(|m| (m.id.as_str(), m.installed, m.needs_runtime))
                .collect::<Vec<_>>(),
            [("mobilenet", false, false)]
        );
        assert!(!service(&all, ServiceId::Embeddings).importable);
    }

    #[test]
    fn sizes_read_as_gigabytes() {
        assert_eq!(gigabytes(1900), "1.9");
        assert_eq!(gigabytes(2048), "2.0");
        assert_eq!(gigabytes(15_921), "15.5");
    }

    #[test]
    fn service_keys_round_trip() {
        for id in ServiceId::ALL {
            assert_eq!(ServiceId::from_key(id.key()), Some(id));
        }
        assert_eq!(ServiceId::Detection.bus_id(), "vision.detect");
        assert_eq!(ServiceId::Labels.bus_id(), "vision.labels");
        assert_eq!(ServiceId::Transcription.section_route(), "ai/voice-typing");
        for id in ServiceId::ALL {
            assert!(
                crate::settings_catalog::find(id.row_route()).is_some(),
                "{id:?}"
            );
            assert!(
                crate::settings_catalog::SECTIONS
                    .iter()
                    .any(|section| section.route == id.section_route()),
                "{id:?}"
            );
        }
    }
}
