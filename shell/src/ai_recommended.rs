//! The suggested model for every on-device AI feature that has none yet, so
//! Welcome and Settings can fetch them all in one step.

use crate::ai_services::ServiceId;
use crate::local_ai::{self, MODELS_TOOL, ModelOffer};

/// Where a model comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `enzimos-inference-models fetch`: chat, transcription and Voice Typing.
    Catalog,
    /// `org.enzimos.AI1.Control.InstallModel`: the other services.
    Service,
}

/// One model to fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub bytes: u64,
    pub source: Source,
    /// The service it gives a model; Voice Typing's files count as
    /// transcription, which shares its Settings section.
    pub service: ServiceId,
}

/// The suggested models still missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub items: Vec<Item>,
}

/// With this many missing features or fewer, Settings leaves the per-service
/// download buttons to cover them.
pub const OFFER_ABOVE: usize = 3;

/// The id the batch's progress is recorded under.
pub const BATCH: &str = "recommended";

impl Plan {
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.items.iter().map(|item| item.bytes).sum()
    }

    /// Services that still need a model.
    #[must_use]
    pub fn features(&self) -> Vec<ServiceId> {
        let mut features: Vec<ServiceId> = Vec::new();
        for item in &self.items {
            if !features.contains(&item.service) {
                features.push(item.service);
            }
        }
        features
    }

    /// Whether Settings offers one button for all of them.
    #[must_use]
    pub fn worth_offering(&self) -> bool {
        self.features().len() > OFFER_ABOVE
    }

    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.items.iter().map(|item| item.id.clone()).collect()
    }
}

/// `487 MB` as the model tool prints it, in bytes.
fn catalog_bytes(size: &str) -> u64 {
    size.strip_suffix(" MB")
        .and_then(|mb| mb.parse::<u64>().ok())
        .map_or(0, |mb| mb * 1_000_000)
}

/// Builds the plan from the legacy catalog, the registered models
/// (`enzimos-inference-models list`) and `catalog-v2 recommended`.
/// Embeddings stay out: no feature uses them yet.
#[must_use]
pub fn plan(catalog: &[ModelOffer], registered: &str, services: &str, voice_typing: bool) -> Plan {
    let has = |kind: &str| {
        registered
            .lines()
            .any(|line| line.split('\t').nth(1) == Some(kind))
    };
    let item = |offer: &ModelOffer, service| Item {
        id: offer.id.clone(),
        title: offer.title.clone(),
        bytes: catalog_bytes(&offer.size),
        source: Source::Catalog,
        service,
    };
    let usable = |offer: &&ModelOffer| !offer.needs_runtime && !offer.added;
    let mut items = Vec::new();
    for (speech, kind, service) in [
        (false, "llm", ServiceId::Chat),
        (true, "speech", ServiceId::Transcription),
    ] {
        if has(kind)
            || catalog
                .iter()
                .any(|o| o.speech == speech && !o.streaming && o.added)
        {
            continue;
        }
        if let Some(offer) = catalog
            .iter()
            .filter(usable)
            .find(|o| o.speech == speech && !o.streaming && o.default)
        {
            items.push(item(offer, service));
        }
    }
    if voice_typing {
        // Voice Typing's default engine comes before the fallback model.
        let at = items
            .iter()
            .position(|item| item.service == ServiceId::Transcription)
            .unwrap_or(items.len());
        let streaming: Vec<Item> = local_ai::STREAMING_ASSETS
            .iter()
            .filter_map(|id| {
                catalog
                    .iter()
                    .filter(usable)
                    .find(|o| o.id == *id && o.streaming)
            })
            .map(|offer| item(offer, ServiceId::Transcription))
            .collect();
        items.splice(at..at, streaming);
    }
    for line in services.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [id, capability, bytes, "available", title] = fields[..] else {
            continue;
        };
        let Some(service) = ServiceId::ALL.into_iter().find(|service| {
            !matches!(
                service,
                ServiceId::Chat
                    | ServiceId::Writing
                    | ServiceId::Transcription
                    | ServiceId::Embeddings
            ) && service.bus_id() == capability
        }) else {
            continue;
        };
        if !crate::welcome::model_id(id)
            || title.is_empty()
            || items
                .iter()
                .any(|item: &Item| item.service == service || item.id == id)
        {
            continue;
        }
        items.push(Item {
            id: id.to_owned(),
            title: title.chars().take(128).collect(),
            bytes: bytes.parse().unwrap_or(0),
            source: Source::Service,
            service,
        });
    }
    Plan { items }
}

fn tool(args: &[&str]) -> Option<String> {
    std::process::Command::new(MODELS_TOOL)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Reads the plan, fetching the catalogs when none are cached yet; `None`
/// when the model catalog is unavailable.
#[must_use]
pub fn read() -> Option<Plan> {
    let mut catalog = local_ai::read_model_catalog();
    if catalog.is_empty() {
        let _ = local_ai::refresh_model_catalog();
        catalog = local_ai::read_model_catalog();
    }
    if catalog.is_empty() {
        return None;
    }
    Some(read_with(&catalog))
}

/// The plan for an already read model catalog.
#[must_use]
pub fn read_with(catalog: &[ModelOffer]) -> Plan {
    let registered = tool(&["list"]).unwrap_or_default();
    let services = tool(&["catalog-v2", "recommended"]).unwrap_or_default();
    let voice_typing =
        local_ai::streaming_speech_installed() && local_ai::streaming_speech_enabled();
    plan(catalog, &registered, &services, voice_typing)
}

/// `1.8 GB` or `640 MB`, in the catalog's decimal units.
#[must_use]
pub fn size(bytes: u64) -> String {
    let mb = bytes.div_ceil(1_000_000);
    if mb < 1000 {
        format!("{mb} MB")
    } else {
        let gb = crate::i18n::number(format!("{:.1}", mb as f64 / 1000.0));
        format!("{gb} GB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(id: &str, size: &str, kind: &str, added: bool, default: bool) -> ModelOffer {
        ModelOffer {
            id: id.into(),
            title: id.into(),
            size: size.into(),
            description: String::new(),
            speech: kind != "text",
            streaming: kind == "streaming",
            needs_runtime: false,
            added,
            default,
            removable: false,
        }
    }

    fn catalog(added: &[&str]) -> Vec<ModelOffer> {
        [
            ("lfm3-vl-2b", "1100 MB", "text", true),
            ("minicpm5-1b", "689 MB", "text", false),
            ("whisper-base", "60 MB", "speech", true),
            ("moonshine-base", "251 MB", "speech", false),
            ("kroko-en-streaming", "156 MB", "streaming", false),
            ("silero-vad", "1 MB", "streaming", false),
        ]
        .into_iter()
        .map(|(id, size, kind, default)| offer(id, size, kind, added.contains(&id), default))
        .collect()
    }

    const SERVICES: &str = "pp-ocrv5-mobile-en\tocr\t12678905\tavailable\tText recognition\n\
        bge-small-en-v1.5\tembeddings\t133300000\tavailable\tEmbeddings\n\
        d-fine-s-coco\tvision.detect\t41500000\tavailable\tObjects\n\
        isnet-general-use\timage.remove-background\t178600000\tinstalled\tBackground\n\
        mobilesam-vit-t\timage.segment\t44500000\tavailable\tSelection\n";

    #[test]
    fn a_fresh_account_gets_every_default_but_embeddings() {
        let plan = plan(&catalog(&[]), "", SERVICES, true);
        assert_eq!(
            plan.ids(),
            [
                "lfm3-vl-2b",
                "kroko-en-streaming",
                "silero-vad",
                "whisper-base",
                "pp-ocrv5-mobile-en",
                "d-fine-s-coco",
                "mobilesam-vit-t",
            ]
        );
        assert_eq!(plan.features().len(), 5);
        assert!(plan.worth_offering());
        assert_eq!(size(plan.bytes()), "1.4 GB");
    }

    #[test]
    fn features_with_any_model_are_left_alone() {
        let registered = "my-own\tllm\t/models/own.gguf (default)\n";
        let plan = plan(
            &catalog(&["moonshine-base", "kroko-en-streaming"]),
            registered,
            "",
            true,
        );
        assert_eq!(plan.ids(), ["silero-vad"]);
        assert!(!plan.worth_offering());
        assert!(super::plan(&catalog(&[]), "", "", false).ids().len() == 2);
    }

    #[test]
    fn a_few_missing_features_are_not_offered_together() {
        let plan = plan(&catalog(&["lfm3-vl-2b"]), "", SERVICES, false);
        assert_eq!(plan.features().len(), 4);
        assert!(plan.worth_offering());
        let plan = super::plan(
            &catalog(&["lfm3-vl-2b", "whisper-base"]),
            "",
            SERVICES,
            false,
        );
        assert_eq!(plan.features().len(), 3);
        assert!(!plan.worth_offering());
    }

    #[test]
    fn sizes_read_like_the_catalog() {
        assert_eq!(size(640_000_000), "640 MB");
        assert_eq!(size(1_811_000_000), "1.8 GB");
        assert_eq!(catalog_bytes("487 MB"), 487_000_000);
        assert_eq!(catalog_bytes("?"), 0);
    }
}
