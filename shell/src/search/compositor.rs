use super::{
    AppTarget, Category, Item, Target, WindowTarget,
    catalogue::{FileIdentity, display_text},
};
use crate::{clipboard::session, compositor::Compositor};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use std::{os::unix::fs::MetadataExt, path::Path};

#[derive(Clone, Copy, Debug)]
pub struct IslandPlacement {
    pub local_x: f32,
    pub bar_end: f32,
    pub side_gap: u16,
    pub far_gap: u16,
    pub bottom: bool,
    pub attachment: crate::reveal::Attachment,
    /// Joined to the frame's bar rather than floating by the islands.
    pub frame: bool,
    pub overview: bool,
}
impl IslandPlacement {
    fn lua(self) -> String {
        // The window keeps shadow room around the card (`reveal::margins`).
        let m = crate::reveal::margins(self.bottom, self.attachment);
        format!(
            "{{x={},bar_end={},side_gap={},far_gap={},bottom={},ml={},mt={},mr={},mb={},frame={},overview={}}}",
            self.local_x,
            self.bar_end,
            self.side_gap,
            self.far_gap,
            self.bottom,
            m.left,
            m.top,
            m.right,
            m.bottom,
            self.frame,
            self.overview
        )
    }
}
#[derive(Clone, Debug)]
pub struct SearchGeometry {
    pub body_max: iced::Size,
    pub output: String,
    pub island: Option<IslandPlacement>,
}

#[derive(Clone, Debug, Default)]
pub struct Windows {
    pub items: Vec<Item>,
    pub focused: Option<WindowTarget>,
}
pub(crate) fn local_client(value: &serde_json::Value) -> bool {
    value["monitor"]
        .as_i64()
        .is_some_and(|monitor| monitor >= 0)
        && !value["tags"].as_array().is_some_and(|tags| {
            tags.iter().any(|tag| {
                tag.as_str()
                    .is_some_and(|tag| tag.starts_with("enzremote-"))
            })
        })
}
/// One window in the switcher.
#[derive(Clone, Debug, PartialEq)]
pub struct SwitchEntry {
    pub target: WindowTarget,
    pub title: String,
    pub class: String,
    pub image: Option<std::path::PathBuf>,
    /// The compositor draws a title bar for this window; `size` includes it.
    pub title_bar: bool,
    pub size: iced::Size,
    /// The number of the window's desktop when that is not the current one.
    pub desktop: Option<u64>,
}

impl SwitchEntry {
    fn new(value: &serde_json::Value, target: WindowTarget) -> Self {
        let class = value["class"].as_str().unwrap_or("");
        let length = |value: &serde_json::Value| {
            value
                .as_f64()
                .filter(|n| (0.0..1e6).contains(n))
                .unwrap_or(0.0) as f32
        };
        let bar = length(&value["titleBar"]);
        Self {
            target,
            title: display_text(value["title"].as_str().unwrap_or(""), 256),
            class: display_text(class, 128),
            image: crate::search::catalogue::icon_for_app_id(class),
            title_bar: bar > 0.0,
            size: iced::Size::new(length(&value["size"][0]), length(&value["size"][1]) + bar),
            desktop: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SwitcherSnapshot {
    pub revision: u64,
    pub session: Option<u64>,
    pub selected: usize,
    /// Where the switcher's window was clicked, in its own coordinates.
    pub press: Option<iced::Point>,
    /// The output's logical size.
    pub room: iced::Size,
    /// Physical pixels per logical pixel on the output.
    pub scale: f32,
    pub entries: Vec<SwitchEntry>,
}

pub(crate) fn target(value: &serde_json::Value) -> Option<WindowTarget> {
    let address = value["address"].as_str()?;
    if address.len() < 3
        || address.len() > 20
        || !address.starts_with("0x")
        || !address
            .strip_prefix("0x")
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    let stable_id = value["stableId"].as_str()?;
    if stable_id.is_empty()
        || stable_id.len() > 32
        || !stable_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let pid = u32::try_from(value["pid"].as_u64()?)
        .ok()
        .filter(|pid| *pid > 1)?;
    let start = session::start(pid).ok()?;
    let sidebar = value["tags"].as_array().and_then(|tags| {
        tags.iter().find_map(|tag| {
            tag.as_str()?
                .strip_prefix("enzui-sidebar-")?
                .parse::<u32>()
                .ok()
        })
    });
    Some(WindowTarget {
        address: address.into(),
        stable_id: stable_id.into(),
        pid,
        start,
        sidebar,
    })
}
fn retained_popup_focus(value: &serde_json::Value, pid: u32, popup: &str) -> bool {
    value["pid"].as_u64() == Some(u64::from(pid))
        && value["class"]
            .as_str()
            .is_some_and(|class| class == "dev.enzim.Desktop" || class == popup)
}
fn retained_search_focus(value: &serde_json::Value, pid: u32) -> bool {
    retained_popup_focus(value, pid, "dev.enzim.QuickSearch")
}
/// A window of the window spread, in global logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct SpreadWindow {
    /// The compositor draws a title bar for this window; `at` and `size` include it.
    pub title_bar: bool,
    pub address: String,
    /// Monotonic identity assigned when the compositor creates the window.
    pub stable_id: u64,
    pub floating: bool,
    pub pid: u32,
    pub title: String,
    pub class: String,
    pub at: [f32; 2],
    pub size: [f32; 2],
}

/// The shell output's active desktop for the window spread.
#[derive(Clone, Debug, PartialEq)]
pub struct SpreadDesktop {
    /// The compositor monitor ID for the shell output.
    pub output_id: i64,
    /// The compositor output name used to place the spread.
    pub output_name: String,
    /// The output's position and size, logical.
    pub output: [f32; 4],
    /// Physical pixels per logical pixel on the output.
    pub scale: f32,
    pub desktop: i64,
    /// Bottom-most first, as they are stacked.
    pub windows: Vec<SpreadWindow>,
    /// Other regular workspaces on the same output, for horizontal Activity travel.
    pub pages: std::collections::BTreeMap<i64, Vec<SpreadWindow>>,
}

const MINIMIZED_WORKSPACE: &str = "special:enzui-dock-minimized";

fn is_minimized_workspace(value: &serde_json::Value) -> bool {
    value["workspace"]["name"].as_str() == Some(MINIMIZED_WORKSPACE)
}

// The windows a spread shows: the app windows (floating or tiled) on `desktop` of
// `monitor`, maximized, fullscreen and minimized ones included; not pinned, held by the
// sidebar or remote.
fn spread_window(
    value: &serde_json::Value,
    monitor: i64,
    desktop: i64,
    own_pid: u32,
) -> Option<(i64, SpreadWindow)> {
    let shown = local_client(value)
        && value["pid"].as_u64() != Some(u64::from(own_pid))
        && value["mapped"] != false
        && value["hidden"] != true
        && value["pinned"] != true
        && matches!(value["fullscreen"].as_i64(), Some(0..=2))
        && value["monitor"].as_i64() == Some(monitor)
        && (value["workspace"]["id"].as_i64() == Some(desktop) || is_minimized_workspace(value));
    if !shown {
        return None;
    }
    let target = target(value).filter(|t| t.sidebar.is_none())?;
    let number = |v: &serde_json::Value| {
        v.as_f64()
            .filter(|n| n.is_finite() && n.abs() < 1e6)
            .map(|n| n as f32)
    };
    let bar = number(&value["titleBar"]).unwrap_or(0.0).max(0.0);
    let at = [number(&value["at"][0])?, number(&value["at"][1])? - bar];
    let size = [number(&value["size"][0])?, number(&value["size"][1])? + bar];
    if size[0] < 1.0 || size[1] < 1.0 {
        return None;
    }
    let class = value["class"].as_str().unwrap_or("");
    Some((
        value["focusHistoryID"].as_i64().unwrap_or(i64::MAX),
        SpreadWindow {
            title_bar: bar > 0.0,
            address: target.address,
            stable_id: u64::from_str_radix(&target.stable_id, 16).ok()?,
            floating: value["floating"].as_bool().unwrap_or(true),
            pid: target.pid,
            title: display_text(value["title"].as_str().unwrap_or(""), 256),
            class: display_text(class, 128),
            at,
            size,
        },
    ))
}

impl Compositor {
    /// Windows on the overview output, bottom-most first. The first load uses the focused output.
    /// Activities keeps the oldest windows when the spread reaches its size limit.
    pub async fn spread_windows(&self, overview: bool) -> Result<SpreadDesktop, String> {
        let output = self.workspace_output().await?;
        let scale = output["scale"]
            .as_f64()
            .filter(|s| (0.5..=4.0).contains(s))
            .ok_or_else(|| tr("shell-invalid-output-scale"))?;
        let field = |key: &str| {
            output[key]
                .as_f64()
                .ok_or_else(|| tr("shell-missing-output-geometry"))
        };
        let geometry = [
            field("x")? as f32,
            field("y")? as f32,
            (field("width")? / scale).round() as f32,
            (field("height")? / scale).round() as f32,
        ];
        let monitor = output["id"]
            .as_i64()
            .ok_or_else(|| tr("shell-missing-output"))?;
        let desktop = output["activeWorkspace"]["id"]
            .as_i64()
            .ok_or_else(|| tr("shell-missing-active-desktop"))?;
        let text = self.request(&["-j", "clients"]).await?;
        if text.len() > 2 * 1024 * 1024 {
            return Err(tr("shell-window-list-is-too-large").into());
        }
        let values: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| tr("shell-invalid-window-list"))?;
        const SPREAD_LIMIT: usize = 32;
        const CLIENT_LIMIT: usize = 512;
        let clients = values
            .as_array()
            .ok_or_else(|| tr("shell-invalid-window-list"))?;
        let minimized_workspaces = if clients.iter().take(CLIENT_LIMIT).any(is_minimized_workspace) {
            self.minimized_workspaces().await
        } else {
            std::collections::HashMap::new()
        };
        let mut grouped = std::collections::BTreeMap::<i64, Vec<_>>::new();
        for value in clients.iter().take(CLIENT_LIMIT) {
            let id = if let Some(id) = value["workspace"]["id"].as_i64().filter(|id| *id > 0) {
                id
            } else if is_minimized_workspace(value) {
                value["stableId"]
                    .as_str()
                    .and_then(|stable| minimized_workspaces.get(stable).copied())
                    .filter(|id| *id > 0)
                    .unwrap_or(desktop)
            } else {
                continue;
            };
            if id > 0
                && (overview || id == desktop)
                && let Some(window) = spread_window(value, monitor, id, std::process::id())
            {
                grouped.entry(id).or_default().push(window);
            }
        }
        let mut pages: std::collections::BTreeMap<_, Vec<_>> = grouped
            .into_iter()
            .map(|(id, mut windows)| {
                if overview && windows.len() > SPREAD_LIMIT {
                    windows.sort_unstable_by_key(|(_, window)| window.stable_id);
                }
                windows.truncate(SPREAD_LIMIT);
                windows.sort_by_key(|(history, _)| std::cmp::Reverse(*history));
                (id, windows.into_iter().map(|(_, window)| window).collect())
            })
            .collect();
        let windows = pages.remove(&desktop).unwrap_or_default();
        let output_name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output"))?
            .to_owned();
        Ok(SpreadDesktop {
            output_id: monitor,
            output_name,
            output: geometry,
            scale: scale as f32,
            desktop,
            windows,
            pages,
        })
    }

    async fn minimized_workspaces(&self) -> std::collections::HashMap<String, i64> {
        let Ok(text) = self
            .request(&[
                "--batch",
                "repl local t={} for k,v in pairs(enzui_dock_minimized or {}) do if type(k)=='string' and type(v)=='number' and v>0 and v%1==0 then t[#t+1]=string.format('\"%s\":%d',k,v) end end return '{'..table.concat(t,',')..'}'",
            ])
            .await
        else {
            return std::collections::HashMap::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Whether the keyboard is still with Search. In the overview, a press on
    /// its window spread may take it; the spread handles that press itself.
    pub async fn search_focus_retained(
        &self,
        overview: bool,
        close_prompt_pids: &[u32],
    ) -> Result<bool, String> {
        let value: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "activewindow"]).await?)
                .map_err(|_| tr("shell-invalid-focused-window"))?;
        let pid = std::process::id();
        Ok(retained_search_focus(&value, pid)
            || overview
                && (retained_popup_focus(&value, pid, "dev.enzim.WindowSpread")
                    || value["pid"]
                        .as_u64()
                        .and_then(|pid| u32::try_from(pid).ok())
                        .is_some_and(|pid| close_prompt_pids.contains(&pid))))
    }

    pub async fn launcher_focus_retained(&self) -> Result<bool, String> {
        let value: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "activewindow"]).await?)
                .map_err(|_| tr("shell-invalid-focused-window"))?;
        Ok(retained_popup_focus(
            &value,
            std::process::id(),
            "dev.enzim.Launcher",
        ))
    }

    /// Returns current-desktop windows in focus order, excluding shell and sidebar-held
    /// windows.
    pub async fn switcher_windows(&self) -> Result<Vec<SwitchEntry>, String> {
        let text = self.request(&["-j", "clients"]).await?;
        if text.len() > 2 * 1024 * 1024 {
            return Err(tr("shell-window-list-is-too-large").into());
        }
        let values: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| tr("shell-invalid-window-list"))?;
        let active: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "activeworkspace"]).await?)
                .map_err(|_| tr("shell-invalid-active-desktop"))?;
        let desktop = active["id"].as_i64();
        let mut entries: Vec<(i64, SwitchEntry)> = values
            .as_array()
            .ok_or_else(|| tr("shell-invalid-window-list"))?
            .iter()
            .take(512)
            .filter(|value| {
                local_client(value) && value["pid"].as_u64() != Some(u64::from(std::process::id()))
            })
            .filter(|value| {
                value["mapped"] != false
                    && value["hidden"] != true
                    && value["workspace"]["id"].as_i64() == desktop
            })
            .filter_map(|value| {
                let target = target(value).filter(|t| t.sidebar.is_none())?;
                Some((
                    value["focusHistoryID"].as_i64().unwrap_or(i64::MAX),
                    SwitchEntry::new(value, target),
                ))
            })
            .collect();
        entries.sort_by_key(|(history, _)| *history);
        Ok(entries
            .into_iter()
            .map(|(_, entry)| entry)
            .take(64)
            .collect())
    }

    pub async fn switcher_snapshot(&self) -> Result<SwitcherSnapshot, String> {
        let clients = self.request(&["-j", "clients"]).await?;
        if clients.len() > 2 * 1024 * 1024 {
            return Err(tr("shell-window-list-is-too-large").into());
        }
        let clients: serde_json::Value =
            serde_json::from_str(&clients).map_err(|_| tr("shell-invalid-window-list"))?;
        let clients = clients
            .as_array()
            .ok_or_else(|| tr("shell-invalid-window-list"))?;
        let text = self
            .request(&["--batch", "repl return enzui_switcher_snapshot()"])
            .await?;
        if text.len() > 8192 {
            return Err(tr("shell-invalid-switcher-snapshot").into());
        }
        let state: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| tr("shell-invalid-switcher-snapshot"))?;
        let revision = state["revision"]
            .as_u64()
            .ok_or_else(|| tr("shell-invalid-switcher-revision"))?;
        let active = state["active"]
            .as_bool()
            .ok_or_else(|| tr("shell-invalid-switcher-activity"))?;
        let session = if active {
            Some(
                state["session"]
                    .as_u64()
                    .filter(|id| (1..=revision).contains(id))
                    .ok_or_else(|| tr("shell-invalid-switcher-snapshot"))?,
            )
        } else {
            None
        };
        let selected = state["selected"]
            .as_u64()
            .filter(|i| (1..=64).contains(i))
            .ok_or("Invalid switcher selection")? as usize
            - 1;
        let dimension = |axis: usize| {
            state["room"][axis]
                .as_u64()
                .and_then(|value| u16::try_from(value).ok())
                .filter(|value| *value > 0)
                .map(f32::from)
                .ok_or_else(|| tr("shell-invalid-overlay-geometry"))
        };
        let room = iced::Size::new(dimension(0)?, dimension(1)?);
        let scale = state["scale"]
            .as_f64()
            .filter(|scale| (0.1..=10.0).contains(scale))
            .ok_or_else(|| tr("shell-invalid-overlay-geometry"))? as f32;
        let press = state["press"][0]
            .as_u64()
            .zip(state["press"][1].as_u64())
            .map(|(x, y)| iced::Point::new(x as f32, y as f32));
        let ids = state["entries"]
            .as_array()
            .filter(|ids| ids.len() <= 64)
            .ok_or_else(|| tr("shell-invalid-switcher-entries"))?;
        let mut entries = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            let id = id
                .as_str()
                .ok_or_else(|| tr("shell-invalid-switcher-identity"))?;
            let value = clients
                .iter()
                .find(|value| value["stableId"].as_str() == Some(id))
                .ok_or_else(|| tr("shell-switcher-window-changed"))?;
            let target = target(value).ok_or_else(|| tr("shell-switcher-window-changed"))?;
            entries.push(SwitchEntry {
                desktop: state["desktops"][index].as_u64().filter(|number| *number > 0),
                ..SwitchEntry::new(value, target)
            });
        }
        if active && selected >= entries.len() || !active && !entries.is_empty() {
            return Err(tr("shell-invalid-switcher-selection").into());
        }
        Ok(SwitcherSnapshot {
            revision,
            session,
            selected,
            press,
            room,
            scale,
            entries,
        })
    }
    /// Sets the size the switcher's window maps at. `false` when that switcher is already
    /// closed.
    pub async fn switcher_place(&self, session: u64, size: iced::Size) -> Result<bool, String> {
        let request = format!(
            "repl return enzui_switcher_place({session},{},{})",
            size.width.ceil() as u32,
            size.height.ceil() as u32
        );
        Ok(self.request(&["--batch", &request]).await?.trim() == "ok")
    }
    pub async fn switcher_action(&self, command: crate::commands::Command) -> Result<(), String> {
        use crate::commands::Command;
        let action = match command {
            Command::SwitchNext => "enzui_switcher_step(1,false)",
            Command::SwitchPrevious => "enzui_switcher_step(-1,false)",
            Command::SwitchAppNext => "enzui_switcher_step(1,true)",
            Command::SwitchCommit => "enzui_switcher_commit()",
            Command::SwitchCancel => "enzui_switcher_cancel()",
            _ => return Err(tr("shell-invalid-switcher-action").into()),
        };
        let reply = self
            .request(&["eval", &format!("{action};return 'ok'")])
            .await?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-switcher-action-refused").into())
        }
    }
    /// Answers a click on the switcher; `None` when it hit no window.
    pub async fn switcher_pick(&self, revision: u64, index: Option<usize>) -> Result<(), String> {
        if index.is_some_and(|index| index >= 64) {
            return Err(tr("shell-invalid-switcher-selection").into());
        }
        let reply = self
            .request(&[
                "--batch",
                &format!(
                    "repl return enzui_switcher_pick({revision},{})",
                    index.map_or(0, |index| index + 1)
                ),
            ])
            .await?;
        if reply.trim() == "ok" || index.is_none() {
            Ok(())
        } else {
            Err(tr("shell-switcher-selection-changed").into())
        }
    }

    pub async fn search_windows(&self) -> Result<Windows, String> {
        let text = self.request(&["-j", "clients"]).await?;
        if text.len() > 2 * 1024 * 1024 {
            return Err(tr("shell-window-catalogue-is-too-large").into());
        }
        let values: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| tr("shell-invalid-window-catalogue"))?;
        let values = values
            .as_array()
            .ok_or_else(|| tr("shell-invalid-window-catalogue"))?;
        let active: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "activewindow"]).await?)
                .map_err(|_| tr("shell-invalid-active-window"))?;
        let monitors: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "monitors"]).await?)
                .map_err(|_| tr("shell-invalid-search-outputs"))?;
        let allowed: Vec<_> = monitors
            .as_array()
            .ok_or_else(|| tr("shell-invalid-search-outputs"))?
            .iter()
            .filter(|m| {
                m["name"]
                    .as_str()
                    .is_some_and(|name| !name.starts_with("ENZREMOTE-"))
            })
            .filter_map(|m| m["id"].as_i64())
            .collect();
        let mut numbers = std::collections::HashMap::new();
        for output in monitors.as_array().into_iter().flatten() {
            if let Some(id) = output["id"].as_i64()
                && allowed.contains(&id)
                && let Some(name) = output["name"].as_str()
                && let Ok(desktops) = self.desktop_snapshot_for(name).await
            {
                for (index, desktop) in desktops.entries.iter().enumerate() {
                    numbers.insert((id, i64::from(desktop.id)), index + 1);
                }
            }
        }
        let mut result = Windows::default();
        for value in values.iter().take(512) {
            if !allowed.contains(&value["monitor"].as_i64().unwrap_or(-1))
                || !local_client(value)
                || value["pid"].as_u64() == Some(u64::from(std::process::id()))
            {
                continue;
            }
            let Some(window) = target(value) else {
                continue;
            };
            if value["workspace"]["id"].as_i64().unwrap_or(0) < 1 && window.sidebar.is_none() {
                continue;
            }
            let title = display_text(
                value["title"]
                    .as_str()
                    .unwrap_or_else(|| tr("shell-window")),
                256,
            );
            let class = display_text(
                value["class"]
                    .as_str()
                    .unwrap_or_else(|| tr("shell-application")),
                128,
            );
            let (name, image) = crate::search::catalogue::app_identity(&class);
            let class = name.unwrap_or(class);
            if active["address"] == value["address"] && window.sidebar.is_none() {
                result.focused = Some(window.clone());
            }
            let subtitle = if window.sidebar.is_some() {
                tr!("shell-pinned-app", "arg0" => class.clone())
            } else if let Some(number) = value["monitor"]
                .as_i64()
                .zip(value["workspace"]["id"].as_i64())
                .and_then(|key| numbers.get(&key))
            {
                tr!("shell-desktop-2", "arg0" => class.clone(), "arg1" => number.to_string())
            } else {
                class.clone()
            };
            result.items.push(
                Item::new(
                    format!(
                        "window:{}:{}:{}",
                        window.pid, window.start, window.stable_id
                    ),
                    Category::Windows,
                    if title.is_empty() { class } else { title },
                    subtitle,
                    if window.sidebar.is_some() {
                        tr("shell-resume")
                    } else {
                        tr("shell-switch")
                    },
                    "app-window",
                    Some(Target::Window(window)),
                )
                .with_image(image),
            );
        }
        Ok(result)
    }
    pub async fn search_geometry(
        &self,
        metrics: crate::settings::Metrics,
        edge: crate::settings::BarEdge,
        anchor: Option<iced::Rectangle>,
    ) -> Result<SearchGeometry, String> {
        let output = self.focused_output().await?;
        let primary = self.desktop_output().await?;
        Self::search_layout(
            &output,
            metrics,
            edge,
            anchor.filter(|_| output["name"] == primary["name"]),
        )
    }
    pub async fn present_search(
        &self,
        output: &str,
        size: iced::Size,
        epoch: u64,
        live: std::sync::Arc<std::sync::atomic::AtomicBool>,
        placement: Option<IslandPlacement>,
        fade: bool,
    ) -> Result<(), String> {
        let lua = format!(
            "{}\nreturn enzui_search_present({}, {}, {}, {}, {}, {}, {})",
            concat!(
                "\n",
                include_str!("../../../config/output-size.lua"),
                "\n",
                include_str!("../../../config/search-policy.lua")
            ),
            std::process::id(),
            serde_json::to_string(output).map_err(|_| tr("shell-invalid-search-output"))?,
            size.width.round(),
            size.height.round(),
            epoch,
            placement.map_or_else(|| "nil".into(), IslandPlacement::lua),
            fade,
        );
        let mut failure = String::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        for _ in 0..60 {
            if std::time::Instant::now() >= deadline {
                break;
            }
            if !live.load(std::sync::atomic::Ordering::Acquire) {
                return Err(tr("shell-search-transition-canceled").into());
            }
            match self.request(&["eval", &lua]).await {
                Ok(response) if response.trim() == "ok" => return Ok(()),
                Ok(response) => failure = response.chars().take(256).collect(),
                Err(error) => failure = error,
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        Err(tr!("shell-quick-search-surface-did-not-become-available", "arg0" => failure.clone()))
    }
    pub async fn resize_search(
        &self,
        output: &str,
        size: iced::Size,
        epoch: u64,
        placement: Option<IslandPlacement>,
    ) -> Result<(), String> {
        let lua = format!(
            "{}\nreturn enzui_search_resize({}, {}, {}, {}, {}, {})",
            concat!(
                "\n",
                include_str!("../../../config/output-size.lua"),
                "\n",
                include_str!("../../../config/search-policy.lua")
            ),
            std::process::id(),
            serde_json::to_string(output).map_err(|_| tr("shell-invalid-search-output"))?,
            size.width.round(),
            size.height.round(),
            epoch,
            placement.map_or_else(|| "nil".into(), IslandPlacement::lua),
        );
        if self.request(&["eval", &lua]).await?.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-quick-search-could-not-resize").into())
        }
    }
    pub async fn hide_search_dim(&self, epoch: u64, fade: bool) -> Result<(), String> {
        let lua = format!(
            "{}\nreturn enzui_search_hide_dim({}, {}, {})",
            include_str!("../../../config/search-policy.lua"),
            std::process::id(),
            epoch,
            fade
        );
        self.request(&["eval", &lua]).await.map(drop)
    }
    pub async fn park_search(&self, epoch: u64) -> Result<(), String> {
        let lua = format!(
            "{}\nreturn enzui_search_park({}, {epoch})",
            concat!(
                "\n",
                include_str!("../../../config/output-size.lua"),
                "\n",
                include_str!("../../../config/search-policy.lua")
            ),
            std::process::id()
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        for _ in 0..60 {
            if std::time::Instant::now() >= deadline {
                break;
            }
            if self
                .request(&["eval", &lua])
                .await
                .is_ok_and(|response| response.trim() == "ok")
            {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        Err(tr("shell-quick-search-could-not-leave-the-desktop").into())
    }
    fn search_layout(
        output: &serde_json::Value,
        metrics: crate::settings::Metrics,
        bar: crate::settings::BarEdge,
        anchor: Option<iced::Rectangle>,
    ) -> Result<SearchGeometry, String> {
        let width = output["width"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-width"))?;
        let height = output["height"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-height"))?;
        let scale = output["scale"]
            .as_f64()
            .filter(|value| value.is_finite() && *value > 0.0)
            .ok_or_else(|| tr("shell-invalid-output-scale"))?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output-name"))?;
        if let Some(style) = metrics.islands {
            let screen = (width / scale).round() as f32;
            let anchor = anchor.unwrap_or_else(|| {
                iced::Rectangle::new(
                    iced::Point::new((screen - 1.0) / 2.0, 0.0),
                    iced::Size::new(1.0, f32::from(metrics.bar)),
                )
            });
            let (x, width, attachment) =
                crate::compositor::popup_layout(screen, metrics, 620.0, 0.0, 0.0, anchor)?;
            let bar_end = f32::from(metrics.bar_band());
            let available_height = (height / scale).round() as f32
                - bar_end
                - f32::from(style.edge_gap)
                - attachment.join(f32::from(metrics.radius));
            if width < 240.0 || !available_height.is_finite() || available_height < 160.0 {
                return Err(tr("shell-output-is-too-small-for-island-search").into());
            }
            return Ok(SearchGeometry {
                body_max: iced::Size::new(width.floor(), available_height.min(760.0).floor()),
                output: name.into(),
                island: Some(IslandPlacement {
                    local_x: x,
                    bar_end,
                    side_gap: style.side_gap,
                    far_gap: style.edge_gap,
                    bottom: bar == crate::settings::BarEdge::Bottom,
                    attachment,
                    frame: false,
                    overview: false,
                }),
            });
        }
        let r = output["reserved"]
            .as_array()
            .filter(|r| r.len() == 4)
            .ok_or_else(|| tr("shell-missing-output-work-area"))?;
        let edge = |i: usize| {
            r[i].as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .ok_or_else(|| tr("shell-invalid-output-reservation"))
        };
        let screen = (width / scale).round() as f32;
        let (left, right) = (edge(0)? as f32, edge(2)? as f32);
        let anchor = anchor.unwrap_or_else(|| {
            iced::Rectangle::new(
                iced::Point::new((screen - 1.0) / 2.0, 0.0),
                iced::Size::new(1.0, f32::from(metrics.bar)),
            )
        });
        let (x, panel_width, attachment) =
            crate::compositor::popup_layout(screen, metrics, 620.0, left, right, anchor)?;
        let radius = f32::from(metrics.radius);
        let available_height = (height / scale).round() as f32
            - f32::from(metrics.bar)
            - f32::from(metrics.frame)
            - attachment.join(radius)
            - 24.0;
        if panel_width < 240.0 || !available_height.is_finite() || available_height < 160.0 {
            return Err(tr("shell-output-is-too-small-for-quick-search").into());
        }
        Ok(SearchGeometry {
            body_max: iced::Size::new(panel_width.floor(), available_height.min(760.0).floor()),
            output: name.into(),
            island: Some(IslandPlacement {
                local_x: x,
                bar_end: f32::from(metrics.bar),
                side_gap: left.min(right) as u16,
                far_gap: metrics.frame,
                bottom: bar == crate::settings::BarEdge::Bottom,
                attachment,
                frame: true,
                overview: false,
            }),
        })
    }
    pub async fn focus_search_result(&self, window: WindowTarget) -> Result<(), String> {
        if session::start(window.pid).ok() != Some(window.start) {
            return Err(tr("shell-window-process-changed").into());
        }
        let lua = format!(
            "{}\nreturn enzui_search_focus_window({}, {}, {}, {})",
            concat!(
                "\n",
                include_str!("../../../config/output-size.lua"),
                "\n",
                include_str!("../../../config/search-policy.lua")
            ),
            serde_json::to_string(&window.address)
                .map_err(|_| tr("shell-invalid-window-address"))?,
            window.pid,
            serde_json::to_string(&window.stable_id)
                .map_err(|_| tr("shell-invalid-window-identity"))?,
            window
                .sidebar
                .map_or_else(|| "nil".into(), |id| id.to_string())
        );
        if self.request(&["eval", &lua]).await?.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-window-changed-or-is-controlled-elsewhere").into())
        }
    }
    /// Raise and focus a window of process `pid` (started at `start`), on
    /// whichever desktop it is; `false` when the process has no window.
    pub async fn focus_process_window(&self, pid: u32, start: u64) -> Result<bool, String> {
        if session::start(pid).ok() != Some(start) {
            return Ok(false);
        }
        let lua = format!(
            "{}\nlocal found\nfor _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={pid} and w.workspace and type(w.workspace.id)==\"number\" and w.workspace.id>0 then found=w break end end\nif not found then return {{ok=false}} end\npreserve_pointer(function() dispatch(hl.dsp.window.alter_zorder({{window=found,mode=\"top\"}})) dispatch(hl.dsp.focus({{window=found}})) end)\nreturn {{ok=true}}",
            concat!(
                "\n",
                include_str!("../../../config/output-size.lua"),
                "\n",
                include_str!("../../../config/search-policy.lua")
            ),
        );
        Ok(self.request(&["eval", &lua]).await?.trim() == "ok")
    }
    async fn focus_existing_app(
        &self,
        apps: &[crate::dock::App],
        app_target: &AppTarget,
    ) -> Result<bool, String> {
        let wanted = Target::App(app_target.clone());
        let mut windows = self.windows().await?;
        windows.sort_by_key(|w| w["focusHistoryID"].as_i64().unwrap_or(i64::MAX));
        for window in windows {
            if !local_client(&window) || window["mapped"] != true || window["hidden"] == true {
                continue;
            }
            if let Some(target) = target(&window)
                && crate::dock::match_app(apps, &window, &target)
                    .is_some_and(|app| app.item.target.as_ref() == Some(&wanted))
            {
                self.focus_search_result(target).await?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn focus_catalogue_app(&self, root: &Path, app: &AppTarget) -> Result<bool, String> {
        let root = root.to_owned();
        let apps = tokio::task::spawn_blocking(move || {
            super::catalogue::scan(&root, &super::catalogue::directories())
                .into_iter()
                .filter_map(crate::dock::App::from_item)
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| tr("shell-application-could-not-be-started"))?;
        self.focus_existing_app(&apps, app).await
    }

    pub async fn execute_search_target(&self, root: &Path, target: Target) -> Result<(), String> {
        self.execute_target(root, target, true).await
    }

    /// Runs one of an app's desktop-entry actions, such as opening a new window.
    pub async fn launch_desktop_action(&self, action: super::EntryAction) -> Result<(), String> {
        drop(session::Target::from_environment()?.connect()?);
        let path = &action.path;
        action.identity.verify(path)?;
        if !crate::parental::entry_allowed(path) {
            return Err(tr("shell-this-app-is-not-allowed-on-this-account").into());
        }
        if let Some(name) = super::catalogue::dbus_activatable(path)
            && activate_action(&name, &action.id).await.is_ok()
        {
            return Ok(());
        }
        let words = super::catalogue::action_command(path, &action.id)
            .ok_or_else(|| tr("shell-application-could-not-be-started"))?;
        let app = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .to_owned();
        let (program, args) = words
            .split_first()
            .ok_or_else(|| tr("shell-application-could-not-be-started"))?;
        let mut command = scoped(&app, std::ffi::OsStr::new(program));
        command.args(args);
        spawn_desktop_application(command).await
    }

    /// Requests a fresh launch, preserving activation for single-instance Shell apps.
    pub async fn launch_dock_app(&self, root: &Path, app: AppTarget) -> Result<(), String> {
        self.execute_target(root, Target::App(app), false).await
    }

    async fn execute_target(
        &self,
        root: &Path,
        target: Target,
        focus_existing: bool,
    ) -> Result<(), String> {
        if !crate::desktop_session::phone() {
            drop(session::Target::from_environment()?.connect()?);
            if let Target::App(app) = &target
                && let Some(open) = crate::phone_app::find(&app.desktop_id()).await
            {
                open.offer(self.clone(), root.to_owned(), app.clone());
                return Ok(());
            }
        }
        let mut command = tokio::process::Command::new("/usr/bin/gio");
        match target {
            Target::App(AppTarget::Prepared(id)) => {
                if !crate::catalog::APPS.iter().any(|app| app.id == id)
                    || !root.is_absolute()
                    || !crate::catalog::executable(root, &id).is_file()
                {
                    return Err(tr("shell-application-is-no-longer-installed").into());
                }
                if !crate::parental::program_allowed(&crate::catalog::executable(root, &id)) {
                    return Err(tr("shell-this-app-is-not-allowed-on-this-account").into());
                }
                if (focus_existing || id == "enzimos-settings")
                    && self
                        .focus_catalogue_app(root, &AppTarget::Prepared(id.clone()))
                        .await?
                {
                    return Ok(());
                }
                if id == "enzimos-settings" {
                    return self.launch_settings(root).await;
                }
                let launcher = root.join("scripts/launch-desktop-app");
                command = scoped(
                    crate::catalog::desktop_id(&id).unwrap_or(&id),
                    launcher.as_os_str(),
                );
                command.arg(id);
            }
            Target::App(AppTarget::Desktop { path, identity }) => {
                identity.verify(&path)?;
                if !crate::parental::entry_allowed(&path) {
                    return Err(tr("shell-this-app-is-not-allowed-on-this-account").into());
                }
                if focus_existing
                    && self
                        .focus_catalogue_app(
                            root,
                            &AppTarget::Desktop {
                                path: path.clone(),
                                identity: identity.clone(),
                            },
                        )
                        .await?
                {
                    return Ok(());
                }
                // a phone's desktop: its apps are the phone's, started by the phone (as its user,
                // with its data) through `launch-desktop-app`, and shown here by window forwarding
                if crate::desktop_session::phone()
                    && let Some(id) = path.file_name().and_then(|name| name.to_str())
                {
                    command = tokio::process::Command::new(root.join("scripts/launch-desktop-app"));
                    command.arg(id);
                } else {
                    identity.verify(&path)?;
                    if let Some(name) = super::catalogue::dbus_activatable(&path) {
                        return activate_application(&name).await;
                    }
                    let app = path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or_default()
                        .to_owned();
                    command = scoped(&app, std::ffi::OsStr::new("/usr/bin/gio"));
                    command.args(["launch", "--"]).arg(path);
                }
            }
            Target::Window(window) => return self.focus_search_result(window).await,
            Target::Settings(page) => return self.launch_settings_page(root, page).await,
            Target::SettingsSection(route) => {
                let id = crate::settings_catalog::SearchDestination::Section(route).id();
                return self.launch_settings_page(root, &id).await;
            }
            Target::File {
                path,
                identity,
                directory,
            } => {
                let file = rustix::fs::openat2(
                    rustix::fs::CWD,
                    &path,
                    rustix::fs::OFlags::PATH | rustix::fs::OFlags::CLOEXEC,
                    rustix::fs::Mode::empty(),
                    rustix::fs::ResolveFlags::NO_SYMLINKS | rustix::fs::ResolveFlags::NO_MAGICLINKS,
                )
                .map(std::fs::File::from)
                .map_err(|_| tr("shell-file-changed-or-is-no-longer-available"))?;
                let metadata = file
                    .metadata()
                    .map_err(|_| tr("shell-file-is-no-longer-available"))?;
                let actual = FileIdentity {
                    device: metadata.dev(),
                    inode: metadata.ino(),
                    size: metadata.size(),
                    modified: (metadata.mtime(), metadata.mtime_nsec()),
                };
                if identity.is_some_and(|identity| identity != actual)
                    || directory != metadata.is_dir()
                    || !(directory || metadata.is_file())
                {
                    return Err(tr(
                        "shell-file-changed-refresh-search-sources-and-choose-it-again",
                    )
                    .into());
                }
                // A file that can run is only shown.
                if !directory && metadata.mode() & 0o111 != 0 {
                    return self.show_in_files(root, &path).await;
                }
                command.args(["open", "--"]).arg(&path);
                spawn_desktop_application(command).await?;
                if !directory {
                    let _ =
                        tokio::task::spawn_blocking(move || crate::chooser_places::remember(&path))
                            .await;
                }
                return Ok(());
            }
            Target::Folder(path) => return self.open_dock_folder(root, &path).await,
            Target::Web(url) => {
                if super::web_url(&url).is_none() {
                    return Err(tr("shell-only-http-s-addresses-can-be-opened").into());
                }
                command.args(["open", "--"]).arg(url);
            }
            _ => {
                return Err(tr("shell-this-action-belongs-to-the-desktop-frontend").into());
            }
        }
        spawn_desktop_application(command).await
    }

    /// Passes local files to an installed application's desktop entry.
    pub async fn open_dock_files(
        &self,
        app: AppTarget,
        paths: &[std::path::PathBuf],
    ) -> Result<(), String> {
        drop(session::Target::from_environment()?.connect()?);
        let AppTarget::Desktop { path, identity } = app else {
            return Err(tr("shell-application-is-no-longer-installed").into());
        };
        if paths.is_empty() || paths.len() > 64 || paths.iter().any(|path| !path.is_absolute()) {
            return Err(tr("shell-invalid-dock-drop").into());
        }
        for path in paths {
            if !tokio::fs::metadata(path)
                .await
                .is_ok_and(|meta| meta.is_file() || meta.is_dir())
            {
                return Err(tr("shell-item-is-no-longer-available").into());
            }
        }
        identity.verify(&path)?;
        if !crate::parental::entry_allowed(&path) {
            return Err(tr("shell-this-app-is-not-allowed-on-this-account").into());
        }
        let app = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let mut command = scoped(app, std::ffi::OsStr::new("/usr/bin/gio"));
        command.args(["launch", "--"]).arg(path);
        command.args(paths.iter().map(|path| crate::desktop_portal::uri(path)));
        spawn_desktop_application(command).await
    }

    pub async fn open_dock_folder(&self, root: &Path, path: &Path) -> Result<(), String> {
        drop(session::Target::from_environment()?.connect()?);
        if !path.is_absolute()
            || !tokio::fs::metadata(path)
                .await
                .is_ok_and(|meta| meta.is_dir())
        {
            return Err(tr("shell-dock-folder-unavailable").into());
        }
        self.open_in_files(root, path).await
    }

    /// Opens the folder a file is in, with the file selected.
    pub async fn show_in_files(&self, root: &Path, path: &Path) -> Result<(), String> {
        // Files unpacks an archive and installs an extension it is given.
        const ACTED_ON: [&str; 13] = [
            "enzfiles", "zip", "tar", "gz", "tgz", "xz", "txz", "zst", "bz2", "7z", "rar", "iso",
            "img",
        ];
        let acted_on = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                ACTED_ON
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(extension))
            });
        let shown = if acted_on { path.parent() } else { Some(path) };
        self.open_in_files(root, shown.unwrap_or(path)).await
    }

    async fn open_in_files(&self, root: &Path, path: &Path) -> Result<(), String> {
        let desktop_id = crate::catalog::desktop_id("enzim-files").expect("registered Files app");
        let executable = crate::catalog::executable(root, "enzim-files");
        let mut command = if executable.is_file() {
            if !crate::parental::program_allowed(&executable) {
                return Err(tr("shell-this-app-is-not-allowed-on-this-account").into());
            }
            let mut command = scoped(
                desktop_id,
                root.join("scripts/launch-desktop-app").as_os_str(),
            );
            command.arg("enzim-files");
            command
        } else {
            let entry = super::catalogue::installed_entry(desktop_id)
                .ok_or_else(|| tr("shell-application-is-no-longer-installed"))?;
            if !crate::parental::entry_allowed(&entry) {
                return Err(tr("shell-this-app-is-not-allowed-on-this-account").into());
            }
            let mut command = scoped(desktop_id, std::ffi::OsStr::new("/usr/bin/gio"));
            command.args(["launch", "--"]).arg(entry);
            command
        };
        command.arg(crate::desktop_portal::uri(path));
        spawn_desktop_application(command).await
    }
}

async fn spawn_desktop_application(mut command: tokio::process::Command) -> Result<(), String> {
    let mut child = command
        .envs(crate::network_proxy::session_environment().await)
        .envs(crate::i18n::application_environment())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(false)
        .spawn()
        .map_err(|_| tr("shell-application-could-not-be-started"))?;
    let mut exited = tokio::spawn(async move { child.wait().await });
    match tokio::time::timeout(std::time::Duration::from_millis(300), &mut exited).await {
        Ok(Ok(Ok(status))) if status.success() => Ok(()),
        Ok(_) => Err(tr(
            "shell-application-exited-before-opening-check-its-installation-or-default-app",
        )
        .into()),
        Err(_) => Ok(()),
    }
}

fn scoped(app: &str, program: &std::ffi::OsStr) -> tokio::process::Command {
    let prefix = crate::app_scope::prefix(app);
    match prefix.split_first() {
        Some((run, rest)) => {
            let mut command = tokio::process::Command::new(run);
            command.args(rest).arg(program);
            command
        }
        None => tokio::process::Command::new(program),
    }
}

// Wait for D-Bus activation acknowledgement; gio launch may exit before a starting service
// accepts it.
pub(crate) async fn activate_application(name: &str) -> Result<(), String> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|_| tr("shell-this-desktop-s-session-bus-is-unavailable"))?;
    activate_application_on(&connection, name, None).await
}

async fn activate_action(name: &str, action: &str) -> Result<(), String> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|_| tr("shell-this-desktop-s-session-bus-is-unavailable"))?;
    let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
    let parameters: Vec<zbus::zvariant::Value<'_>> = Vec::new();
    let platform = std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        connection.call_method(
            Some(name),
            path.as_str(),
            Some("org.freedesktop.Application"),
            "ActivateAction",
            &(action, parameters, platform),
        ),
    )
    .await
    .map_err(|_| tr("shell-application-did-not-respond-it-may-still-be-starting"))?
    .map(drop)
    .map_err(|_| tr("shell-application-could-not-be-started").into())
}

pub async fn activate_application_on(
    connection: &zbus::Connection,
    name: &str,
    token: Option<&str>,
) -> Result<(), String> {
    let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
    let mut platform = std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    if let Some(token) = token {
        platform.insert("activation-token", zbus::zvariant::Value::from(token));
    }
    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        connection.call_method(
            Some(name),
            path.as_str(),
            Some("org.freedesktop.Application"),
            "Activate",
            &(platform,),
        ),
    )
    .await
    .map_err(|_| tr("shell-application-did-not-respond-it-may-still-be-starting"))?
    .map(drop)
    .map_err(|_| tr("shell-application-could-not-be-started").into())
}
