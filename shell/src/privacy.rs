//! PipeWire capture indicators for running microphone, camera and screen streams.

use crate::audio_devices::{self, Devices, Kind};
use enzui_shell::i18n::tr;
use enzui_shell::tr;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Apps capturing a microphone (or other audio source, not a monitor).
    pub microphone: BTreeSet<String>,
    pub camera: BTreeSet<String>,
    pub screen: BTreeSet<String>,
    /// Whether a screen or window stream exists, even before its first frame:
    /// a portal creates it before the app connects and frames start flowing.
    pub screen_offered: bool,
    /// The default output's level and mute, as `wpctl` reports them;
    /// `None` until PipeWire names one.
    pub output: Option<crate::system_controls::Audio>,
    /// The default input's.
    pub input: Option<crate::system_controls::Audio>,
    /// The current device picker state when a PipeWire graph is available.
    pub audio_devices: Option<Devices>,
    /// Apps with audio playback streams, one entry per app.
    pub apps: Vec<AppAudio>,
    /// The serial of the preferred sink carrying running, unmuted playback.
    pub playback_output: Option<u64>,
}

/// One app's playback streams, which its volume slider sets together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppAudio {
    /// Groups the app's streams by their strongest available identity.
    pub key: String,
    /// The name PipeWire reports for the app.
    pub name: String,
    /// Names to try for the app's desktop entry and icon, best first.
    pub ids: Vec<String>,
    /// The PipeWire node IDs of its playback streams.
    pub nodes: Vec<u64>,
    pub percent: u8,
    pub muted: bool,
}

impl Usage {
    #[must_use]
    pub fn any(&self) -> bool {
        !(self.microphone.is_empty() && self.camera.is_empty() && self.screen.is_empty())
    }
    /// "Microphone: Firefox. Screen: OBS" for assistive technology.
    #[must_use]
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for (what, apps) in [
            (tr("shell-microphone"), &self.microphone),
            (tr("shell-camera"), &self.camera),
            (tr("shell-screen"), &self.screen),
        ] {
            if !apps.is_empty() {
                parts.push(tr!("shell-in-use-by", "arg0" => what.to_owned(), "arg1" => apps.iter().cloned().collect::<Vec<_>>().join(", ").clone()));
            }
        }
        parts.join(". ")
    }
}

type Objects = BTreeMap<u64, serde_json::Value>;

const DEFAULT_SINK: &str = "default.audio.sink";
const DEFAULT_SOURCE: &str = "default.audio.source";

/// Applies one monitoring batch from `pw-dump`.
pub fn merge(objects: &mut Objects, update: &Value) {
    for object in update.as_array().into_iter().flatten() {
        let Some(id) = object.get("id").and_then(Value::as_u64) else {
            continue;
        };
        if object.get("info").is_some_and(|info| !info.is_null()) {
            objects.insert(id, object.clone());
        } else if object["props"]["metadata.name"] == "default"
            && let Some(updates) = object["metadata"].as_array()
        {
            // pw-dump --monitor emits only changed metadata entries.
            let mut entries = objects
                .get(&id)
                .and_then(|previous| previous["metadata"].as_array())
                .cloned()
                .unwrap_or_default();
            for entry in updates.iter().filter(|entry| {
                entry["subject"].as_u64() == Some(0)
                    && matches!(entry["key"].as_str(), Some(DEFAULT_SINK | DEFAULT_SOURCE))
            }) {
                entries.retain(|old| old["key"] != entry["key"]);
                if entry["value"]["name"].is_string() {
                    entries.push(entry.clone());
                }
            }
            let mut object = object.clone();
            object["metadata"] = entries.into();
            objects.insert(id, object);
        } else {
            objects.remove(&id);
        }
    }
}

fn default_name<'a>(objects: &'a Objects, key: &str) -> Option<&'a str> {
    objects
        .values()
        .filter(|o| o["props"]["metadata.name"] == "default")
        .flat_map(|o| o["metadata"].as_array().into_iter().flatten())
        .find(|entry| entry["key"] == key)?["value"]["name"]
        .as_str()
}

/// The cube root of the default node's mean channel volume, as shown by wpctl.
fn default_level(objects: &Objects, name: Option<&str>) -> Option<crate::system_controls::Audio> {
    let name = name?;
    let node = objects.values().find(|o| {
        o["type"] == "PipeWire:Interface:Node"
            && props(o).and_then(|p| text(p, "node.name")) == Some(name)
    })?;
    node_level(node)
}

/// A node's level as wpctl shows it: the cube root of its mean channel volume.
fn node_level(node: &Value) -> Option<crate::system_controls::Audio> {
    let params = node.get("info")?.get("params")?.get("Props")?.as_array()?;
    let levels = params.iter().find(|p| p.get("channelVolumes").is_some())?;
    let volumes: Vec<f64> = levels
        .get("channelVolumes")?
        .as_array()?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    let mean = volumes.iter().sum::<f64>() / volumes.len().max(1) as f64;
    let level = mean.max(0.0).cbrt();
    (!volumes.is_empty() && level.is_finite()).then(|| crate::system_controls::Audio {
        percent: (level * 100.0).round().clamp(0.0, 100.0) as u8,
        muted: levels.get("mute").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn props(object: &serde_json::Value) -> Option<&serde_json::Map<String, serde_json::Value>> {
    object.get("info")?.get("props")?.as_object()
}

fn text<'a>(props: &'a serde_json::Map<String, serde_json::Value>, key: &str) -> Option<&'a str> {
    props
        .get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
}

/// A boolean property, which PipeWire may report as a JSON boolean or a string.
fn flag(props: &serde_json::Map<String, serde_json::Value>, key: &str) -> bool {
    match props.get(key) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => value == "true",
        _ => false,
    }
}

fn running(object: &serde_json::Value) -> bool {
    object
        .get("info")
        .and_then(|info| info.get("state"))
        .and_then(serde_json::Value::as_str)
        == Some("running")
}

fn app_name(props: &serde_json::Map<String, serde_json::Value>) -> String {
    let name = text(props, "application.name")
        .or_else(|| text(props, "application.process.binary"))
        .or_else(|| text(props, "node.name"))
        .unwrap_or_else(|| tr("shell-an-app"));
    name.chars().filter(|c| !c.is_control()).take(48).collect()
}

/// Groups the graph's audio playback streams by app.
fn app_audio(objects: &Objects) -> Vec<AppAudio> {
    let mut apps: Vec<AppAudio> = Vec::new();
    for (id, node) in objects {
        if node["type"] != "PipeWire:Interface:Node" {
            continue;
        }
        let Some(props) = props(node) else { continue };
        if text(props, "media.class") != Some("Stream/Output/Audio") {
            continue;
        }
        let Some(level) = node_level(node) else {
            continue;
        };
        // A shared host binary (a script interpreter, a runtime or an audio
        // helper) can play for several apps, so its streams also split by name.
        let identity = ["pipewire.access.portal.app_id", "application.id"]
            .into_iter()
            .find_map(|property| text(props, property).map(|value| format!("{property}:{value}")))
            .or_else(|| {
                let binary = text(props, "application.process.binary");
                let name = text(props, "application.name");
                match (binary, name) {
                    (Some(binary), Some(name)) => Some(format!(
                        "application.process.binary:{binary}|application.name:{name}"
                    )),
                    (Some(binary), None) => Some(format!("application.process.binary:{binary}")),
                    (None, Some(name)) => Some(format!("application.name:{name}")),
                    (None, None) => None,
                }
            });
        let mut ids: Vec<String> = [
            "pipewire.access.portal.app_id",
            "application.id",
            "application.icon-name",
            "application.icon_name",
            "application.process.binary",
            "application.name",
        ]
        .iter()
        .filter_map(|key| text(props, key))
        .map(|value| {
            value
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect()
        })
        .collect();
        ids.dedup();
        let name = app_name(props);
        let key = identity.unwrap_or_else(|| format!("node:{id}"));
        match apps.iter_mut().find(|app| app.key == key) {
            Some(app) => {
                app.nodes.push(*id);
                // A group reads as muted only when every stream is.
                app.muted &= level.muted;
                app.percent = app.percent.max(level.percent);
            }
            None => apps.push(AppAudio {
                key,
                name,
                ids,
                nodes: vec![*id],
                percent: level.percent,
                muted: level.muted,
            }),
        }
    }
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.key.cmp(&b.key))
    });
    apps
}

fn playback_output(
    nodes: &BTreeMap<u64, &Value>,
    links: &BTreeMap<u64, Vec<u64>>,
    default: Option<u64>,
) -> Option<u64> {
    let mut pending: Vec<_> = nodes
        .iter()
        .filter_map(|(&id, node)| {
            (running(node)
                && props(node).and_then(|props| text(props, "media.class"))
                    == Some("Stream/Output/Audio")
                && !node_level(node).is_some_and(|level| level.muted || level.percent == 0))
            .then_some(id)
        })
        .collect();
    let mut visited = BTreeSet::new();
    let mut sinks = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else { continue };
        if let Some(properties) = props(node)
            && text(properties, "media.class") == Some("Audio/Sink")
        {
            if running(node)
                && !node_level(node).is_some_and(|level| level.muted || level.percent == 0)
                && let Some(serial) = properties.get("object.serial").and_then(Value::as_u64)
            {
                sinks.insert(serial);
            }
        } else if let Some(targets) = links.get(&id) {
            pending.extend(targets);
        }
    }
    default
        .filter(|id| sinks.contains(id))
        .or_else(|| sinks.first().copied())
}

/// Whether a video source carries a screen or window. Portal backends name their streams
/// `xdph-…` or `xdpw-…`, which PipeWire keeps as the media name while naming the node after
/// the backend itself (`xdg-desktop-portal-…`); a backend creates no other video sources.
fn screen_stream(props: &serde_json::Map<String, serde_json::Value>) -> bool {
    let starts = |key, prefixes: &[&str]| {
        text(props, key).is_some_and(|name| prefixes.iter().any(|p| name.starts_with(p)))
    };
    starts("node.name", &["xdph", "xdpw", "xdg-desktop-portal"])
        || starts("media.name", &["xdph", "xdpw"])
        || starts("application.process.binary", &["xdg-desktop-portal"])
        || text(props, "media.role") == Some("Screen")
}

/// A node's unsandboxed owning client and link group. PipeWire assigns a
/// node's client itself, except on a lingering node, which keeps the client
/// its creator claimed.
fn owner<'a>(
    props: &'a serde_json::Map<String, Value>,
    unrestricted_clients: &BTreeSet<u64>,
) -> Option<(u64, &'a str)> {
    if flag(props, "object.linger") {
        return None;
    }
    props
        .get("client.id")
        .and_then(Value::as_u64)
        .filter(|client| unrestricted_clients.contains(client))
        .zip(text(props, "node.link-group"))
}

/// Which apps are capturing what, from the merged graph.
#[must_use]
pub fn usage(objects: &Objects) -> Usage {
    let output = default_name(objects, DEFAULT_SINK);
    let input = default_name(objects, DEFAULT_SOURCE);
    let audio_devices = objects
        .values()
        .any(|o| o["type"] == "PipeWire:Interface:Core")
        .then(|| audio_devices::parse_nodes(objects.values()).ok())
        .flatten()
        .map(|nodes| {
            let serial = |name, kind| {
                nodes
                    .iter()
                    .find(|device| device.kind == kind && Some(device.name.as_str()) == name)
                    .map(|device| device.serial)
            };
            Devices {
                output: serial(output, Kind::Output),
                input: serial(input, Kind::Input),
                nodes,
            }
        });
    let mut found = Usage {
        output: default_level(objects, output),
        input: default_level(objects, input),
        audio_devices,
        apps: app_audio(objects),
        ..Usage::default()
    };
    let nodes: BTreeMap<u64, &serde_json::Value> = objects
        .iter()
        .filter(|(_, o)| {
            o.get("type").and_then(serde_json::Value::as_str) == Some("PipeWire:Interface:Node")
        })
        .map(|(id, o)| (*id, o))
        .collect();
    let mut readers: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let mut active_links: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for link in objects.values().filter(|o| {
        o.get("type").and_then(serde_json::Value::as_str) == Some("PipeWire:Interface:Link")
    }) {
        let info = link.get("info");
        let field = |key: &str| {
            info.and_then(|i| i.get(key))
                .and_then(serde_json::Value::as_u64)
        };
        if let (Some(output), Some(input)) = (field("output-node-id"), field("input-node-id")) {
            readers.entry(output).or_default().push(input);
            if info.is_some_and(|info| info["state"] == "active") {
                active_links.entry(output).or_default().push(input);
            }
        }
    }
    found.playback_output = playback_output(
        &nodes,
        &active_links,
        found
            .audio_devices
            .as_ref()
            .and_then(|devices| devices.output),
    );
    // The capture side of a virtual microphone (the cleanup filter, an echo
    // canceller, a loopback source) shares its link group with the source it
    // feeds. Apps recording through that source have streams of their own.
    // Any client can name any link group, so only a source and capture stream
    // created by the same unsandboxed client count.
    let unrestricted_clients: BTreeSet<u64> = objects
        .iter()
        .filter(|(_, o)| o["type"] == "PipeWire:Interface:Client")
        .filter(|(_, o)| {
            props(o).is_some_and(|props| {
                text(props, "pipewire.access") == Some("unrestricted")
                    && text(props, "pipewire.access.effective")
                        .is_none_or(|access| access == "unrestricted")
            })
        })
        .map(|(id, _)| *id)
        .collect();
    let virtual_sources: BTreeSet<(u64, &str)> = nodes
        .values()
        .filter_map(|node| props(node))
        .filter(|props| text(props, "media.class") == Some("Audio/Source"))
        .filter_map(|props| owner(props, &unrestricted_clients))
        .collect();
    let feeds_virtual_source = |props: &serde_json::Map<String, Value>| {
        owner(props, &unrestricted_clients).is_some_and(|key| virtual_sources.contains(&key))
    };
    let reader_names = |source: u64| -> Vec<String> {
        readers
            .get(&source)
            .into_iter()
            .flatten()
            .filter_map(|id| nodes.get(id))
            .filter_map(|node| props(node))
            .map(app_name)
            .collect()
    };
    for (id, node) in &nodes {
        let Some(props) = props(node) else { continue };
        if text(props, "media.class") == Some("Video/Source") && screen_stream(props) {
            found.screen_offered = true;
        }
        if !running(node) {
            continue;
        }
        match text(props, "media.class") {
            // A recorder of what the speakers play is not the microphone.
            Some("Stream/Input/Audio")
                if !flag(props, "stream.capture.sink") && !feeds_virtual_source(props) =>
            {
                found.microphone.insert(app_name(props));
            }
            Some("Video/Source") => {
                let screen = screen_stream(props);
                let camera = text(props, "device.api")
                    .is_some_and(|api| matches!(api, "v4l2" | "libcamera"));
                let mut apps = reader_names(*id);
                if apps.is_empty() {
                    apps.push(if screen {
                        app_name(props)
                    } else {
                        tr("shell-an-app").into()
                    });
                }
                if screen {
                    found.screen.extend(apps);
                } else if camera {
                    found.camera.extend(apps);
                }
            }
            _ => {}
        }
    }
    found
}

/// Follows PipeWire for the lifetime of the session.
pub fn subscription() -> iced::Subscription<Usage> {
    iced::Subscription::run(stream)
}

fn stream() -> impl iced::futures::Stream<Item = Usage> {
    use iced::futures::SinkExt;
    iced::stream::channel(4, async |mut output| {
        loop {
            let mut command = std::process::Command::new("pw-dump");
            command.args(["--monitor", "--no-colors"]);
            // Dropping the subscription drops `observer`, which stops pw-dump
            // even while the graph is idle.
            if let Some((observer, mut latest)) = observe(command) {
                let mut last = Usage::default();
                while latest.changed().await.is_ok() {
                    let usage = latest.borrow_and_update().clone();
                    last = usage.clone();
                    if output.send(usage).await.is_err() {
                        return;
                    }
                }
                drop(observer);
                if last != Usage::default() && output.send(Usage::default()).await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    })
}

// A running `pw-dump --monitor` and the thread reading it; dropping it
// kills and reaps the child, which ends the reader.
struct Observer {
    child: std::process::Child,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Observer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

// Starts `command` and keeps only its latest distinct usage: a slow
// consumer sees the newest state, never a queue.
fn observe(
    mut command: std::process::Command,
) -> Option<(Observer, tokio::sync::watch::Receiver<Usage>)> {
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (sender, receiver) = tokio::sync::watch::channel(Usage::default());
    let reader = std::thread::spawn(move || {
        let mut objects = Objects::new();
        for update in serde_json::Deserializer::from_reader(std::io::BufReader::new(stdout))
            .into_iter::<serde_json::Value>()
        {
            let Ok(update) = update else { break };
            merge(&mut objects, &update);
            publish(&sender, usage(&objects));
            if sender.is_closed() {
                break;
            }
        }
    });
    Some((
        Observer {
            child,
            reader: Some(reader),
        },
        receiver,
    ))
}

fn publish(sender: &tokio::sync::watch::Sender<Usage>, usage: Usage) -> bool {
    sender.send_if_modified(|current| {
        let changed = *current != usage;
        if changed {
            *current = usage;
        }
        changed
    })
}

#[cfg(test)]
mod app_audio_tests {
    use super::*;

    #[test]
    fn playback_uses_nondefault_sink_until_the_stream_pauses_or_disconnects() {
        let fixture_node = |id, name, class: &str, serial, state| {
            serde_json::json!({
                "id":id,"type":"PipeWire:Interface:Node",
                "info":{"state":state,"props":{"media.class":class,"object.serial":serial,"node.name":name}}
            })
        };
        let mut objects = BTreeMap::from([
            (0, serde_json::json!({"type":"PipeWire:Interface:Core"})),
            (1, fixture_node(1, "speakers", "Audio/Sink", 10, "idle")),
            (2, fixture_node(2, "headset", "Audio/Sink", 20, "running")),
            (
                3,
                fixture_node(3, "player", "Stream/Output/Audio", 30, "running"),
            ),
            (
                4,
                serde_json::json!({"type":"PipeWire:Interface:Link","info":{
                    "state":"active","output-node-id":3,"input-node-id":2
                }}),
            ),
            (
                5,
                serde_json::json!({"props":{"metadata.name":"default"},"metadata":[
                    {"key":"default.audio.sink","value":{"name":"speakers"}}
                ]}),
            ),
        ]);
        let first = usage(&objects);
        assert_eq!(first.audio_devices.unwrap().output, Some(10));
        assert_eq!(first.playback_output, Some(20));
        objects.get_mut(&3).unwrap()["info"]["state"] = "idle".into();
        assert_eq!(usage(&objects).playback_output, None);
        objects.get_mut(&3).unwrap()["info"]["state"] = "running".into();
        objects.remove(&4);
        assert_eq!(usage(&objects).playback_output, None);
    }

    fn stream(id: u64, props: Value, volumes: &[f64], mute: bool) -> (u64, Value) {
        (
            id,
            serde_json::json!({
                "id": id,
                "type": "PipeWire:Interface:Node",
                "info": {
                    "props": props,
                    "params": {"Props": [{"channelVolumes": volumes, "mute": mute}]}
                }
            }),
        )
    }

    #[test]
    fn playback_streams_with_the_same_icon_keep_distinct_volumes() {
        let objects = [
            stream(
                40,
                serde_json::json!({"media.class": "Stream/Output/Audio", "pipewire.access.portal.app_id": "", "application.icon-name": "multimedia-player", "application.process.binary": "player-one"}),
                &[1.0],
                false,
            ),
            stream(
                41,
                serde_json::json!({"media.class": "Stream/Output/Audio", "pipewire.access.portal.app_id": "", "application.icon-name": "multimedia-player", "application.process.binary": "player-two"}),
                &[0.125],
                false,
            ),
        ]
        .into_iter()
        .collect();
        let apps = app_audio(&objects);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].nodes, [40]);
        assert_eq!(apps[1].nodes, [41]);
    }

    #[test]
    fn apps_sharing_a_host_binary_keep_distinct_volumes() {
        let objects = [
            stream(
                40,
                serde_json::json!({"media.class": "Stream/Output/Audio", "application.process.binary": "python3", "application.name": "Radio"}),
                &[1.0],
                false,
            ),
            stream(
                41,
                serde_json::json!({"media.class": "Stream/Output/Audio", "application.process.binary": "python3", "application.name": "Podcasts"}),
                &[0.125],
                false,
            ),
            stream(
                42,
                serde_json::json!({"media.class": "Stream/Output/Audio", "application.process.binary": "python3", "application.name": "Radio"}),
                &[1.0],
                false,
            ),
        ]
        .into_iter()
        .collect();
        let apps = app_audio(&objects);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Podcasts");
        assert_eq!(apps[0].nodes, [41]);
        assert_eq!(apps[1].nodes, [40, 42]);
    }

    #[test]
    fn playback_streams_group_by_app_with_their_wpctl_levels() {
        let objects: Objects = [
            stream(
                40,
                serde_json::json!({"media.class": "Stream/Output/Audio", "application.name": "Music", "pipewire.access.portal.app_id": "dev.enzui.Music"}),
                &[0.125, 0.125],
                false,
            ),
            stream(
                41,
                serde_json::json!({"media.class": "Stream/Output/Audio", "application.name": "Music", "pipewire.access.portal.app_id": "dev.enzui.Music"}),
                &[0.064],
                true,
            ),
            stream(
                42,
                serde_json::json!({"media.class": "Stream/Output/Audio", "application.name": "Browser", "application.process.binary": "enzim-browser"}),
                &[1.0],
                true,
            ),
            stream(
                43,
                serde_json::json!({"media.class": "Stream/Input/Audio", "application.name": "Recorder"}),
                &[1.0],
                false,
            ),
        ]
        .into_iter()
        .collect();
        let apps = app_audio(&objects);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Browser");
        assert_eq!(apps[0].ids, ["enzim-browser", "Browser"]);
        assert!(apps[0].muted);
        assert_eq!(apps[1].key, "pipewire.access.portal.app_id:dev.enzui.Music");
        assert_eq!(apps[1].nodes, [40, 41]);
        assert_eq!(apps[1].percent, 50);
        assert!(!apps[1].muted);
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;

    fn node(id: u64, state: &str, props: Value) -> (u64, Value) {
        (
            id,
            serde_json::json!({"id":id,"type":"PipeWire:Interface:Node","info":{"state":state,"props":props}}),
        )
    }

    #[test]
    fn a_portal_screen_stream_counts_before_its_first_frame() {
        // The properties a portal backend's stream has in a real cast.
        let cast = serde_json::json!({
            "media.class":"Video/Source","media.name":"xdph-streaming-430180",
            "node.name":"xdg-desktop-portal-enzui-remote"
        });
        for state in ["suspended", "idle", "running"] {
            let usage = usage(&BTreeMap::from([node(44, state, cast.clone())]));
            assert!(usage.screen_offered, "{state}");
            assert_eq!(usage.screen.is_empty(), state != "running", "{state}");
        }
        assert!(!usage(&BTreeMap::new()).screen_offered);
    }

    #[test]
    fn cameras_are_not_screens() {
        let camera = serde_json::json!({
            "media.class":"Video/Source","node.name":"v4l2_input.pci-0000_00_14.0","device.api":"v4l2"
        });
        let usage = usage(&BTreeMap::from([node(50, "running", camera)]));
        assert!(!usage.screen_offered);
        assert!(usage.screen.is_empty());
        assert_eq!(usage.camera.len(), 1);
    }

    #[test]
    fn a_virtual_microphone_filter_is_not_an_app_but_its_recorders_are() {
        let client = |id: u64, access: &str| {
            (
                id,
                serde_json::json!({"id":id,"type":"PipeWire:Interface:Client",
                    "info":{"props":{"pipewire.access":access}}}),
            )
        };
        let capture = |client: u64, group: &str, extra: Value| {
            let mut props = serde_json::json!({
                "media.class":"Stream/Input/Audio","node.name":"capture",
                "application.name":"Hidden","node.link-group":group,"client.id":client
            });
            props
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            props
        };
        let source = |client: u64, group: &str| {
            serde_json::json!({
                "media.class":"Audio/Source","node.name":"enzui_microphone_cleanup",
                "node.link-group":group,"client.id":client
            })
        };
        let recorder = serde_json::json!({
            "media.class":"Stream/Input/Audio","node.name":"pw-record",
            "application.name":"Recorder","client.id":50
        });
        let graph = |nodes: Vec<(u64, Value)>| {
            let mut objects = BTreeMap::from([
                client(41, "unrestricted"),
                client(50, "unrestricted"),
                client(60, "flatpak"),
            ]);
            objects.extend(nodes);
            usage(&objects).microphone
        };
        let recorder_only = BTreeSet::from(["Recorder".to_owned()]);
        let both = BTreeSet::from(["Hidden".to_owned(), "Recorder".to_owned()]);

        // The cleanup filter's nodes and a recorder reading from it.
        assert_eq!(
            graph(vec![
                node(44, "running", capture(41, "fc-7", serde_json::json!({}))),
                node(45, "running", source(41, "fc-7")),
                node(51, "running", recorder.clone()),
            ]),
            recorder_only
        );
        // An app naming the filter's link group, or another client's source.
        assert_eq!(
            graph(vec![
                node(44, "running", capture(50, "fc-7", serde_json::json!({}))),
                node(45, "running", source(41, "fc-7")),
                node(51, "running", recorder.clone()),
            ]),
            both
        );
        // A sandboxed app pairing a source of its own with its recording.
        assert_eq!(
            graph(vec![
                node(44, "running", capture(60, "own", serde_json::json!({}))),
                node(45, "running", source(60, "own")),
                node(51, "running", recorder.clone()),
            ]),
            both
        );
        // A lingering node keeps the client its creator claimed.
        assert_eq!(
            graph(vec![
                node(
                    44,
                    "running",
                    capture(41, "fc-7", serde_json::json!({"object.linger":true}))
                ),
                node(45, "running", source(41, "fc-7")),
                node(51, "running", recorder),
            ]),
            both
        );
    }
}
