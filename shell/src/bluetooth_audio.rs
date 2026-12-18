//! A Bluetooth headset's or speaker's audio profile, through its PipeWire
//! device. WirePlumber still switches to the headset profile when an app
//! records; a choice here sets the profile it starts from and restores.

use serde_json::Value;

/// The two ways a Bluetooth audio device can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Profile {
    /// A2DP (or LE Audio playback): music quality, no microphone.
    HighQuality,
    /// HFP/HSP (or LE Audio duplex): the microphone works, sound is mono
    /// and narrower.
    Headset,
}

impl Profile {
    pub const ALL: [Self; 2] = [Self::HighQuality, Self::Headset];

    pub fn label(self) -> &'static str {
        enzimos_shell::i18n::tr(match self {
            Self::HighQuality => "shell-bluetooth-profile-high-quality",
            Self::Headset => "shell-bluetooth-profile-headset",
        })
    }

    pub fn detail(self) -> &'static str {
        enzimos_shell::i18n::tr(match self {
            Self::HighQuality => "shell-bluetooth-profile-high-quality-detail",
            Self::Headset => "shell-bluetooth-profile-headset-detail",
        })
    }

    /// Which choice a PipeWire BlueZ profile name belongs to. Codec-specific
    /// variants (`a2dp-sink-aac`, `headset-head-unit-msbc`) count too.
    fn of(name: &str) -> Option<Self> {
        let family = |prefix: &str| name == prefix || name.starts_with(&format!("{prefix}-"));
        if family("a2dp-sink") || family("bap-sink") {
            Some(Self::HighQuality)
        } else if family("headset-head-unit") || family("bap-duplex") {
            Some(Self::Headset)
        } else {
            None
        }
    }
}

/// The choices one connected device offers, and the one in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profiles {
    pub available: Vec<Profile>,
    /// `None` when the device is off or in a profile Settings does not name.
    pub current: Option<Profile>,
}

/// A PipeWire BlueZ device and the profile index for each choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: u32,
    /// Upper case, colon separated, as BlueZ writes it.
    pub address: String,
    pub profiles: Profiles,
    indices: Vec<(Profile, u32)>,
}

impl Device {
    pub fn index(&self, profile: Profile) -> Option<u32> {
        self.indices
            .iter()
            .find(|(p, _)| *p == profile)
            .map(|(_, index)| *index)
    }
}

fn address(value: &str) -> Option<String> {
    let valid = value.len() == 17
        && value.bytes().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                b == b':'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    valid.then(|| value.to_ascii_uppercase())
}

/// The BlueZ devices in a `pw-dump` listing that offer a choice of profile.
pub fn parse_dump(text: &str) -> Vec<Device> {
    let Ok(Value::Array(objects)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    objects.iter().filter_map(device).take(32).collect()
}

fn device(object: &Value) -> Option<Device> {
    if object["type"] != "PipeWire:Interface:Device" {
        return None;
    }
    let info = &object["info"];
    if info["props"]["device.api"] != "bluez5" {
        return None;
    }
    let id = u32::try_from(object["id"].as_u64()?).ok().filter(|id| *id > 0)?;
    let address = address(info["props"]["api.bluez5.address"].as_str()?)?;
    let params = &info["params"];
    // For each choice the generic profile (codec chosen by PipeWire) wins
    // over a codec-specific one, then the higher priority.
    let mut best: Vec<(Profile, u32, bool, i64)> = Vec::new();
    for entry in params["EnumProfile"].as_array()?.iter().take(64) {
        let (Some(name), Some(index)) = (
            entry["name"].as_str(),
            entry["index"].as_u64().and_then(|i| u32::try_from(i).ok()),
        ) else {
            continue;
        };
        if entry["available"] == "no" {
            continue;
        }
        let Some(profile) = Profile::of(name) else {
            continue;
        };
        let generic = matches!(name, "a2dp-sink" | "headset-head-unit" | "bap-sink" | "bap-duplex");
        let priority = entry["priority"].as_i64().unwrap_or(0);
        match best.iter_mut().find(|(p, ..)| *p == profile) {
            Some(known) if (generic, priority) > (known.2, known.3) => {
                *known = (profile, index, generic, priority);
            }
            Some(_) => {}
            None => best.push((profile, index, generic, priority)),
        }
    }
    if best.len() < 2 {
        return None;
    }
    let current = params["Profile"]
        .as_array()
        .and_then(|active| active.first())
        .and_then(|active| active["name"].as_str())
        .and_then(Profile::of);
    let mut available: Vec<Profile> = best.iter().map(|(p, ..)| *p).collect();
    available.sort_by_key(|p| Profile::ALL.iter().position(|q| q == p));
    Some(Device {
        id,
        address,
        profiles: Profiles { available, current },
        indices: best.into_iter().map(|(p, index, ..)| (p, index)).collect(),
    })
}
