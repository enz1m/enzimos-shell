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
        enzui_shell::i18n::tr(match self {
            Self::HighQuality => "shell-bluetooth-profile-high-quality",
            Self::Headset => "shell-bluetooth-profile-headset",
        })
    }

    pub fn detail(self) -> &'static str {
        enzui_shell::i18n::tr(match self {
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A headset as PipeWire 1.x lists it, playing music.
    pub(crate) const HEADSET: &str = r#"[
      {"id": 31, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Audio/Sink"}}},
      {"id": 75, "type": "PipeWire:Interface:Device", "info": {
        "props": {"device.api": "bluez5", "api.bluez5.address": "ac:80:0a:11:22:33",
                  "device.name": "bluez_card.AC_80_0A_11_22_33"},
        "params": {
          "EnumProfile": [
            {"index": 0, "name": "off", "available": "yes", "priority": 0},
            {"index": 1, "name": "a2dp-sink", "available": "yes", "priority": 16},
            {"index": 2, "name": "headset-head-unit", "available": "yes", "priority": 1},
            {"index": 3, "name": "a2dp-sink-sbc", "available": "yes", "priority": 17},
            {"index": 4, "name": "a2dp-sink-aac", "available": "no", "priority": 18},
            {"index": 5, "name": "headset-head-unit-msbc", "available": "yes", "priority": 2}
          ],
          "Profile": [{"index": 2, "name": "headset-head-unit"}]
        }}},
      {"id": 80, "type": "PipeWire:Interface:Device", "info": {
        "props": {"device.api": "bluez5", "api.bluez5.address": "C8:7B:23:10:20:30"},
        "params": {"EnumProfile": [
            {"index": 0, "name": "off"},
            {"index": 1, "name": "a2dp-sink", "available": "yes"}
          ], "Profile": [{"index": 1, "name": "a2dp-sink"}]}}},
      {"id": 90, "type": "PipeWire:Interface:Device", "info": {
        "props": {"device.api": "alsa"},
        "params": {"EnumProfile": [{"index": 1, "name": "a2dp-sink"}, {"index": 2, "name": "headset-head-unit"}]}}}
    ]"#;

    #[test]
    fn a_headset_offers_both_choices_with_the_generic_profiles() {
        let devices = parse_dump(HEADSET);
        let [headset] = devices.as_slice() else {
            panic!("only the two-profile Bluetooth device is listed: {devices:?}");
        };
        assert_eq!(headset.id, 75);
        assert_eq!(headset.address, "AC:80:0A:11:22:33");
        assert_eq!(headset.profiles.available, Profile::ALL);
        assert_eq!(headset.profiles.current, Some(Profile::Headset));
        assert_eq!(headset.index(Profile::HighQuality), Some(1));
        assert_eq!(headset.index(Profile::Headset), Some(2));
    }

    #[test]
    fn codec_variants_and_le_audio_belong_to_their_choice() {
        assert_eq!(Profile::of("a2dp-sink-ldac"), Some(Profile::HighQuality));
        assert_eq!(Profile::of("headset-head-unit-cvsd"), Some(Profile::Headset));
        assert_eq!(Profile::of("bap-duplex"), Some(Profile::Headset));
        assert_eq!(Profile::of("a2dp-source"), None);
        assert_eq!(Profile::of("a2dp-sinker"), None);
        assert_eq!(Profile::of("off"), None);
        assert!(parse_dump("not json").is_empty());
    }
}
