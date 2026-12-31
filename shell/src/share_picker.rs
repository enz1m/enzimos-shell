//! Request and reply of the screen-sharing picker that the screen-cast portal starts.
//!
//! The portal passes the request in the environment and reads one line from the
//! picker's standard output: `[SELECTION]<flags>/<source>`, where flags are `r`
//! (until sign-out or the program closes), `p` (always) and `i` (presses and scrolls
//! for the screen recorder, if the portal offered it), and the source is
//! `screen:<output>`, `window:<handle>` or `region:<output>@<x>,<y>,<w>,<h>`.
//! Anything else, including no output, cancels the request.

use std::collections::HashMap;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{wl_output, wl_registry},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

/// A window the portal can share, from `XDPH_WINDOW_SHARING_LIST`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedWindow {
    /// The low 32 bits of the portal's toplevel handle, echoed back in the reply.
    pub handle: u32,
    pub class: String,
    pub title: String,
}

/// How long an app can go on without asking when it is not always allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remember {
    UntilSignOut,
    UntilClose,
}

/// What the portal asked the picker to offer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// The requesting app's ID, empty for host apps without one.
    pub app_id: String,
    /// The website a browser asks for, which the portal took from the browser's engine.
    pub site: Option<String>,
    /// How long the portal can remember the choice, if at all.
    pub remember: Option<Remember>,
    /// Whether the portal verified the app and can always allow it.
    pub offer_always: bool,
    /// Whether "Allow after restart" may be offered.
    pub offer_persist: bool,
    /// Whether the verified screen recorder also asks for presses and scrolls.
    pub offer_input: bool,
    pub windows: Vec<SharedWindow>,
}

impl Request {
    /// Reads the request from the environment the portal passes.
    pub fn new(env: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            app_id: env("XDPH_APP_ID").unwrap_or_default().trim().to_owned(),
            site: env("XDPH_SITE")
                .filter(|site| !site.is_empty())
                .map(|site| recognizable_end(&site)),
            remember: match env("XDPH_REMEMBER").as_deref() {
                Some("signout") => Some(Remember::UntilSignOut),
                Some("close") => Some(Remember::UntilClose),
                _ => None,
            },
            offer_always: env("XDPH_OFFER_ALWAYS").as_deref() == Some("1"),
            offer_persist: env("XDPH_OFFER_PERSIST").as_deref() == Some("1"),
            offer_input: env("XDPH_OFFER_INPUT").as_deref() == Some("1"),
            windows: parse_window_list(&env("XDPH_WINDOW_SHARING_LIST").unwrap_or_default())
                .into_iter()
                .filter(|window| !crate::workspaces::is_shell_surface(&window.class))
                .collect(),
        }
    }
}

/// A host with its end in view, which is what tells one site from another. A long one loses its start.
fn recognizable_end(host: &str) -> String {
    const LONGEST: usize = 64;
    match host.char_indices().rev().nth(LONGEST - 1) {
        Some((start, _)) if start > 0 => format!("…{}", host.split_at(start).1),
        _ => host.to_owned(),
    }
}

/// Parses `<handle>[HC>]<class>[HT>]<title>[HE>]<address>[HA>]` records.
pub fn parse_window_list(list: &str) -> Vec<SharedWindow> {
    list.split("[HA>]")
        .filter_map(|record| {
            let (handle, rest) = record.split_once("[HC>]")?;
            let (class, rest) = rest.split_once("[HT>]")?;
            let (title, _) = rest.split_once("[HE>]")?;
            Some(SharedWindow {
                handle: handle.trim().parse().ok()?,
                class: class.to_owned(),
                title: title.to_owned(),
            })
        })
        .collect()
}

/// A rectangle in an output's logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Screen(String),
    Window(u32),
    Region(String, Region),
}

impl Selection {
    /// Whether the portal can keep this source after a restart; windows cannot be.
    pub fn persistable(&self) -> bool {
        !matches!(self, Self::Window(_))
    }
}

/// The reply line, newline included, for a selection and the grant choices.
/// `always` wins over `remember` where the source can be kept.
pub fn reply(selection: &Selection, remember: bool, always: bool, input: bool) -> String {
    let kept = if always && selection.persistable() {
        "p"
    } else if remember {
        "r"
    } else {
        ""
    };
    let source = match selection {
        Selection::Screen(output) => format!("screen:{output}"),
        Selection::Window(handle) => format!("window:{handle}"),
        Selection::Region(output, r) => {
            format!("region:{output}@{},{},{},{}", r.x, r.y, r.width, r.height)
        }
    };
    let input = if input { "i" } else { "" };
    format!("[SELECTION]{kept}{input}/{source}\n")
}

/// An output as the compositor presents it to clients.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub name: String,
    pub description: String,
    /// Logical position in the global layout.
    pub x: i32,
    pub y: i32,
    /// Logical size.
    pub width: i32,
    pub height: i32,
    /// Current mode in device pixels.
    pub pixel_width: i32,
    pub pixel_height: i32,
    rotated: bool,
}

impl Output {
    /// Device pixels per logical pixel, two decimals.
    pub fn scale(&self) -> f64 {
        let pixels = if self.rotated {
            self.pixel_height
        } else {
            self.pixel_width
        };
        if self.width <= 0 || pixels <= 0 {
            return 1.0;
        }
        (f64::from(pixels) / f64::from(self.width) * 100.0).round() / 100.0
    }

    pub fn full_region(&self) -> Region {
        Region {
            x: 0,
            y: 0,
            width: self.width.max(1),
            height: self.height.max(1),
        }
    }

    /// Clamps a region to this output, keeping at least one pixel.
    pub fn clamp(&self, region: Region) -> Region {
        let (w, h) = (self.width.max(1), self.height.max(1));
        let x = region.x.clamp(0, w - 1);
        let y = region.y.clamp(0, h - 1);
        Region {
            x,
            y,
            width: region.width.clamp(1, w - x),
            height: region.height.clamp(1, h - y),
        }
    }
}

/// Parses `slurp -f "%o %x %y %w %h"` output into an output-relative region.
pub fn parse_slurp(text: &str, outputs: &[Output]) -> Option<(String, Region)> {
    let mut words = text.split_whitespace();
    let name = words.next()?;
    let mut number = || words.next()?.parse::<i32>().ok();
    let (x, y, width, height) = (number()?, number()?, number()?, number()?);
    let output = outputs.iter().find(|o| o.name == name)?;
    let region = output.clamp(Region {
        x: x - output.x,
        y: y - output.y,
        width,
        height,
    });
    Some((name.to_owned(), region))
}

#[derive(Default)]
struct Enumeration {
    manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    outputs: Vec<(wl_output::WlOutput, Output)>,
}

/// Lists the outputs on the picker's Wayland display, ordered by position.
pub fn outputs() -> Result<Vec<Output>, String> {
    let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let mut queue = connection.new_event_queue();
    let handle = queue.handle();
    connection.display().get_registry(&handle, ());
    let mut state = Enumeration::default();
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    if let Some(manager) = state.manager.clone() {
        for (index, (output, _)) in state.outputs.iter().enumerate() {
            manager.get_xdg_output(output, &handle, index);
        }
        queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    }
    let mut list: Vec<Output> = state
        .outputs
        .into_iter()
        .map(|(_, o)| o)
        .filter(|o| !o.name.is_empty())
        .collect();
    for output in &mut list {
        if output.width <= 0 {
            (output.width, output.height) = if output.rotated {
                (output.pixel_height, output.pixel_width)
            } else {
                (output.pixel_width, output.pixel_height)
            };
        }
    }
    list.sort_by_key(|o| (o.x, o.y));
    Ok(list)
}

impl Dispatch<wl_registry::WlRegistry, ()> for Enumeration {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_output" if version >= 4 => {
                    let index = state.outputs.len();
                    let output = registry.bind::<wl_output::WlOutput, _, _>(name, 4, handle, index);
                    state.outputs.push((output, Output::default()));
                }
                "zxdg_output_manager_v1" if version >= 3 => {
                    state.manager = Some(registry.bind(name, 3, handle, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for Enumeration {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((_, output)) = state.outputs.get_mut(*index) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => output.name = name,
            wl_output::Event::Description { description } => output.description = description,
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                (output.pixel_width, output.pixel_height) = (width, height);
            }
            wl_output::Event::Geometry {
                transform: WEnum::Value(transform),
                ..
            } => {
                use wl_output::Transform;
                output.rotated = matches!(
                    transform,
                    Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for Enumeration {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((_, output)) = state.outputs.get_mut(*index) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => (output.x, output.y) = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                (output.width, output.height) = (width, height);
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(Enumeration: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);

/// Display names for the windows' classes, from their desktop entries where present.
pub fn app_names(windows: &[SharedWindow]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for window in windows {
        names.entry(window.class.clone()).or_insert_with(|| {
            crate::search::catalogue::name_for_app_id(&window.class)
                .unwrap_or_else(|| window.class.clone())
        });
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_site_keeps_its_end() {
        let request = |site: &str| {
            let site = site.to_owned();
            Request::new(move |key| (key == "XDPH_SITE").then(|| site.clone())).site
        };
        assert_eq!(request(""), None);
        assert_eq!(request("meet.example").as_deref(), Some("meet.example"));
        let shown = request(&format!("meet.example.{}evil.example", "a.".repeat(100))).unwrap();
        assert!(shown.starts_with('…') && shown.ends_with("a.evil.example"));
    }

    #[test]
    fn a_window_is_never_always_allowed() {
        let screen = Selection::Screen("DP-1".into());
        assert_eq!(
            reply(&screen, false, true, true),
            "[SELECTION]pi/screen:DP-1\n"
        );
        assert_eq!(
            reply(&Selection::Window(7), false, true, false),
            "[SELECTION]/window:7\n"
        );
    }
}
