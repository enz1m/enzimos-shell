use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    backend::ObjectId,
    event_created_child,
    protocol::{
        wl_output::{self, Transform, WlOutput},
        wl_registry,
    },
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
    pub preferred: bool,
    /// A mode the compositor runs without listing it, set again as a
    /// custom mode.
    #[serde(default)]
    pub custom: bool,
}
impl Mode {
    pub fn resolution(&self) -> String {
        format!("{} × {}", self.width, self.height)
    }
    pub fn refresh(&self) -> String {
        if self.refresh_mhz <= 0 {
            return "—".into();
        }
        tr!("shell-hz", "arg0" => enzimos_shell::i18n::number(format!("{:.0}", f64::from(self.refresh_mhz) / 1000.0)))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub enabled: bool,
    pub modes: Vec<Mode>,
    pub current: Option<usize>,
    pub scale: f64,
    pub position: (i32, i32),
    pub physical_mm: (i32, i32),
    pub rotation: Rotation,
    pub serial: String,
}

/// How the picture is turned, clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rotation {
    #[default]
    Normal,
    Right,
    UpsideDown,
    Left,
}
impl Rotation {
    pub const ALL: [Self; 4] = [Self::Normal, Self::Right, Self::UpsideDown, Self::Left];
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => tr("shell-landscape"),
            Self::Right => tr("shell-portrait-turned-right"),
            Self::UpsideDown => tr("shell-landscape-upside-down"),
            Self::Left => tr("shell-portrait-turned-left"),
        }
    }
    fn sideways(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }
    fn transform(self) -> Transform {
        match self {
            Self::Normal => Transform::Normal,
            Self::Right => Transform::_90,
            Self::UpsideDown => Transform::_180,
            Self::Left => Transform::_270,
        }
    }
    fn from_transform(transform: Transform) -> Self {
        match transform {
            Transform::_90 | Transform::Flipped90 => Self::Right,
            Transform::_180 | Transform::Flipped180 => Self::UpsideDown,
            Transform::_270 | Transform::Flipped270 => Self::Left,
            _ => Self::Normal,
        }
    }
}

impl Output {
    fn edid_key(&self) -> Option<String> {
        let (make, model, serial) = (self.make.trim(), self.model.trim(), self.serial.trim());
        (!make.is_empty() || !model.is_empty()).then(|| format!("{make}|{model}|{serial}"))
    }

    /// Includes the connector even when a manufacturer repeats an EDID.
    pub fn key(&self) -> String {
        self.edid_key().map_or_else(
            || format!("port:{}", self.name),
            |edid| format!("port:{}|{edid}", self.name),
        )
    }

    /// Whether this is a panel built into the computer, the only kind a
    /// backlight belongs to.
    pub fn is_built_in(&self) -> bool {
        built_in(&self.name)
    }

    /// Whether this output is a screen someone can see. The compositor's
    /// fallback output (shown while no display is on) and headless outputs
    /// are not.
    pub fn is_display(&self) -> bool {
        !(self.name == "FALLBACK"
            || self.name.starts_with("HEADLESS-")
            || self.name.starts_with("ENZREMOTE-"))
    }

    /// The maker's name for this display, when it reports one.
    fn product(&self) -> Option<String> {
        let product = format!("{} {}", self.make.trim(), self.model.trim());
        let product = product.trim();
        (!product.is_empty() && !product.eq_ignore_ascii_case("unknown unknown"))
            .then(|| product.to_owned())
    }

    fn friendly_name(&self) -> String {
        if self.is_built_in() {
            tr("shell-corners-internal").to_owned()
        } else {
            self.product().unwrap_or_else(|| self.name.clone())
        }
    }

    /// The product and the connector, for the details under a display's name.
    pub fn details(&self) -> String {
        self.product().map_or_else(
            || self.name.clone(),
            |product| format!("{product} ({})", self.name),
        )
    }
    pub fn current_mode(&self) -> Option<Mode> {
        self.current.and_then(|i| self.modes.get(i).copied())
    }
    /// The size the output covers in the desktop layout.
    pub fn logical_size(&self) -> (f64, f64) {
        logical(
            self.current_mode().unwrap_or_default(),
            self.scale,
            self.rotation,
        )
    }
    pub fn diagonal_inches(&self) -> Option<f64> {
        let (w, h) = self.physical_mm;
        (w > 0 && h > 0).then(|| (f64::from(w).hypot(f64::from(h))) / 25.4)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Displays {
    /// `false` when the compositor does not offer wlr-output-management.
    pub supported: bool,
    pub outputs: Vec<Output>,
}

impl Displays {
    /// What people call a display. The connector is added only when another
    /// display has the same name.
    pub fn title(&self, output: &Output) -> String {
        let name = output.friendly_name();
        if self
            .outputs
            .iter()
            .any(|other| other.name != output.name && other.friendly_name() == name)
        {
            format!("{name} ({})", output.name)
        } else {
            name
        }
    }
}

fn logical(mode: Mode, scale: f64, rotation: Rotation) -> (f64, f64) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    // The compositor rounds fractional logical sizes to whole pixels.
    let (w, h) = (
        (f64::from(mode.width) / scale).round(),
        (f64::from(mode.height) / scale).round(),
    );
    if rotation.sideways() { (h, w) } else { (w, h) }
}

/// The requested state of one output. A layout lists every output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    #[serde(default)]
    pub key: String,
    pub output: String,
    pub enabled: bool,
    pub mode: Mode,
    pub scale: f64,
    pub rotation: Rotation,
    pub position: (i32, i32),
}
impl Change {
    pub fn of(output: &Output) -> Option<Self> {
        Some(Self {
            key: output.key(),
            output: output.name.clone(),
            enabled: output.enabled,
            mode: output
                .current_mode()
                .or_else(|| output.modes.iter().find(|m| m.preferred).copied())
                .or_else(|| output.modes.first().copied())?,
            scale: if output.scale > 0.0 {
                output.scale
            } else {
                1.0
            },
            rotation: output.rotation,
            position: output.position,
        })
    }
    pub fn logical_size(&self) -> (f64, f64) {
        logical(self.mode, self.scale, self.rotation)
    }
}

/// Where a display sits next to the main (first enabled) display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Right,
    Left,
    Above,
    Below,
}
impl Side {
    pub const ALL: [Self; 4] = [Self::Right, Self::Left, Self::Above, Self::Below];
    pub fn label(self) -> &'static str {
        match self {
            Self::Right => tr("shell-right-of"),
            Self::Left => tr("shell-left-of"),
            Self::Above => tr("shell-above"),
            Self::Below => tr("shell-below"),
        }
    }
}

/// The current layout of every output that can be configured.
pub fn layout(displays: &Displays) -> Vec<Change> {
    displays.outputs.iter().filter_map(Change::of).collect()
}

/// Reconcile a preview snapshot with the heads present at the time of rollback.
pub fn rollback(displays: &Displays, previous: &[Change]) -> Vec<Change> {
    let mut next = layout(displays);
    let mut arrived = Vec::new();
    for (i, change) in next.iter_mut().enumerate() {
        let Some(output) = displays.outputs.iter().find(|o| o.name == change.output) else {
            continue;
        };
        let old = previous.iter().find(|c| c.key == change.key).or_else(|| {
            let edid = output.edid_key()?;
            if displays
                .outputs
                .iter()
                .filter(|o| o.edid_key().as_ref() == Some(&edid))
                .count()
                != 1
            {
                return None;
            }
            let mut candidates = previous
                .iter()
                .filter(|c| c.key.split_once('|').is_some_and(|(_, id)| id == edid));
            let candidate = candidates.next()?;
            candidates.next().is_none().then_some(candidate)
        });
        let Some(old) = old else {
            arrived.push(i);
            continue;
        };
        change.enabled = old.enabled;
        change.position = old.position;
        change.scale = old.scale;
        change.rotation = old.rotation;
        if let Some(mode) = output
            .modes
            .iter()
            .filter(|m| (m.width, m.height) == (old.mode.width, old.mode.height))
            .min_by_key(|m| m.refresh_mhz.abs_diff(old.mode.refresh_mhz))
        {
            change.mode = *mode;
        }
    }
    ensure_visible(displays, &mut next);
    if !arrived.is_empty()
        || previous.len() != next.len()
        || previous
            .iter()
            .any(|old| !next.iter().any(|c| c.key == old.key))
    {
        for i in arrived {
            if next[i].enabled
                && next
                    .iter()
                    .enumerate()
                    .any(|(j, c)| j != i && c.enabled && overlaps(c, &next[i]))
            {
                let right = next
                    .iter()
                    .enumerate()
                    .filter(|(j, c)| *j != i && c.enabled)
                    .map(|(_, c)| {
                        c.position
                            .0
                            .saturating_add(c.logical_size().0.ceil() as i32)
                    })
                    .max()
                    .unwrap_or_default();
                next[i].position = (right, 0);
            }
        }
        repair_layout(&mut next);
    }
    next
}

fn ensure_visible(displays: &Displays, next: &mut [Change]) -> bool {
    let real = |c: &Change| {
        displays
            .outputs
            .iter()
            .any(|o| o.name == c.output && o.is_display())
    };
    if next.iter().any(|c| c.enabled && real(c)) {
        return false;
    }
    let Some(c) = next.iter_mut().find(|c| real(c)) else {
        return false;
    };
    c.enabled = true;
    c.position = (0, 0);
    if let Some(mode) = displays
        .outputs
        .iter()
        .find(|o| o.name == c.output)
        .and_then(|o| o.modes.iter().find(|m| m.preferred))
    {
        c.mode = *mode;
    }
    true
}

pub fn restore(previous: &[Change]) -> Result<(), String> {
    apply(&rollback(&read(), previous))
}

/// Which side of the main display each other enabled display is on.
pub fn sides(layout: &[Change]) -> Vec<(String, Side)> {
    let Some(main) = layout.iter().find(|c| c.enabled) else {
        return Vec::new();
    };
    let (mw, mh) = main.logical_size();
    let centre = |c: &Change| {
        let (w, h) = c.logical_size();
        (
            f64::from(c.position.0) + w / 2.0,
            f64::from(c.position.1) + h / 2.0,
        )
    };
    let (mx, my) = centre(main);
    layout
        .iter()
        .filter(|c| c.enabled && c.output != main.output)
        .map(|c| {
            let (x, y) = centre(c);
            let (dx, dy) = ((x - mx) / mw.max(1.0), (y - my) / mh.max(1.0));
            let side = if dx.abs() >= dy.abs() {
                if dx >= 0.0 { Side::Right } else { Side::Left }
            } else if dy >= 0.0 {
                Side::Below
            } else {
                Side::Above
            };
            (c.output.clone(), side)
        })
        .collect()
}

/// Places displays edge to edge around the main one, so a size, scale or
/// rotation change never leaves gaps or overlaps.
pub fn pack(layout: &mut [Change], sides: &[(String, Side)]) {
    let Some(main) = layout.iter().position(|c| c.enabled) else {
        return;
    };
    let (mw, mh) = layout[main].logical_size();
    layout[main].position = (0, 0);
    let mut offsets = [0.0f64; 4];
    for (index, change) in layout.iter_mut().enumerate() {
        if index == main || !change.enabled {
            continue;
        }
        let Some(&(_, side)) = sides.iter().find(|(name, _)| *name == change.output) else {
            continue;
        };
        let (w, h) = change.logical_size();
        let slot = Side::ALL.iter().position(|s| *s == side).unwrap_or(0);
        let offset = offsets[slot];
        change.position = match side {
            Side::Right => ((mw + offset).round() as i32, 0),
            Side::Left => ((-offset - w).round() as i32, 0),
            Side::Below => (0, (mh + offset).round() as i32),
            Side::Above => (0, (-offset - h).round() as i32),
        };
        offsets[slot] += if matches!(side, Side::Right | Side::Left) {
            w
        } else {
            h
        };
    }
    let min_x = layout
        .iter()
        .filter(|c| c.enabled)
        .map(|c| c.position.0)
        .min()
        .unwrap_or(0);
    let min_y = layout
        .iter()
        .filter(|c| c.enabled)
        .map(|c| c.position.1)
        .min()
        .unwrap_or(0);
    for change in layout.iter_mut().filter(|c| c.enabled) {
        change.position = (change.position.0 - min_x, change.position.1 - min_y);
    }
}

/// A display layout remembered in the shell settings (`displays`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub key: String,
    /// Sorted connector identities, empty for legacy per-monitor preferences.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub monitors: Vec<String>,
    pub enabled: bool,
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
    pub scale: f64,
    #[serde(default)]
    pub rotation: Rotation,
    pub x: i32,
    pub y: i32,
}
// Loaded entries pass `valid`, which rules out a NaN scale.
impl Eq for Saved {}
impl Saved {
    pub fn valid(&self) -> bool {
        !self.key.is_empty()
            && self.key.len() <= 320
            && self.monitors.len() <= REMEMBERED
            && self
                .monitors
                .iter()
                .all(|key| !key.is_empty() && key.len() <= 320)
            && (1..=16384).contains(&self.width)
            && (1..=16384).contains(&self.height)
            && (0..=1_000_000).contains(&self.refresh_mhz)
            && (0.5..=4.0).contains(&self.scale)
            && (-65536..=65536).contains(&self.x)
            && (-65536..=65536).contains(&self.y)
    }
}

const REMEMBERED: usize = 32;

/// Reads the remembered layouts that are valid, so a damaged one costs only itself.
pub fn saved_from_json(value: Option<&serde_json::Value>) -> Vec<Saved> {
    let mut saved: Vec<Saved> = value
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| Saved::deserialize(entry).ok())
        .filter(Saved::valid)
        .collect();
    forget_oldest(&mut saved);
    saved
}

/// Updates one monitor set, evicting whole layouts when space runs out.
pub fn remember(existing: &mut Vec<Saved>, update: &[Saved]) -> Result<(), String> {
    if update.len() > REMEMBERED || update.iter().any(|s| !s.valid()) {
        return Err(tr("shell-invalid-display-layout").into());
    }
    existing.retain(|old| {
        !update
            .iter()
            .any(|new| new.key == old.key && new.monitors == old.monitors)
    });
    existing.extend(update.iter().cloned());
    forget_oldest(existing);
    Ok(())
}

fn forget_oldest(saved: &mut Vec<Saved>) {
    while saved.len() > REMEMBERED {
        let oldest = saved.remove(0);
        if !oldest.monitors.is_empty() {
            saved.retain(|entry| entry.monitors != oldest.monitors);
        }
    }
}

fn monitor_set(displays: &Displays) -> Vec<String> {
    let mut keys: Vec<_> = displays.outputs.iter().map(Output::key).collect();
    keys.sort();
    keys
}

/// What to remember for `layout`, keyed by each monitor's identity.
pub fn saved(displays: &Displays, layout: &[Change]) -> Vec<Saved> {
    let monitors = monitor_set(displays);
    layout
        .iter()
        .filter_map(|c| {
            let output = displays.outputs.iter().find(|o| o.name == c.output)?;
            Some(Saved {
                key: output.key(),
                monitors: monitors.clone(),
                enabled: c.enabled,
                width: c.mode.width,
                height: c.mode.height,
                refresh_mhz: c.mode.refresh_mhz,
                scale: c.scale,
                rotation: c.rotation,
                x: c.position.0,
                y: c.position.1,
            })
        })
        .collect()
}

fn matching_saved<'a>(
    displays: &Displays,
    output: &Output,
    saved: &'a [Saved],
    monitors: &[String],
) -> Option<&'a Saved> {
    let key = output.key();
    let exact = saved
        .iter()
        .rev()
        .filter(|entry| entry.valid() && entry.key == key)
        .min_by_key(|entry| entry.monitors != monitors);
    exact.or_else(|| {
        let edid = output.edid_key()?;
        // Accept a legacy EDID-only entry when it identifies a single output.
        if displays
            .outputs
            .iter()
            .filter(|o| o.edid_key().as_ref() == Some(&edid))
            .count()
            != 1
        {
            return None;
        }
        let mut candidates = saved.iter().rev().filter(|entry| {
            entry.valid()
                && (entry.key == edid
                    || (!output.serial.trim_matches([' ', '0']).is_empty()
                        && entry
                            .key
                            .strip_prefix("port:")
                            .and_then(|key| key.split_once('|'))
                            .is_some_and(|(_, identity)| identity == edid)))
        });
        let first = candidates.next()?;
        candidates
            .all(|entry| entry.key == first.key)
            .then_some(first)
    })
}

fn overlaps(a: &Change, b: &Change) -> bool {
    let (aw, ah) = a.logical_size();
    let (bw, bh) = b.logical_size();
    let (ax, ay) = (f64::from(a.position.0), f64::from(a.position.1));
    let (bx, by) = (f64::from(b.position.0), f64::from(b.position.1));
    ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
}

// An existing overlap may be intentional. Never combine part of a saved
// arrangement with the live coordinates of an overlapping group.
fn has_overlap(layout: &[Change]) -> bool {
    layout
        .iter()
        .enumerate()
        .any(|(i, a)| a.enabled && layout[..i].iter().any(|b| b.enabled && overlaps(a, b)))
}

fn repair_layout(layout: &mut [Change]) -> bool {
    close_gaps(layout, &HashMap::new())
}

fn close_gaps(layout: &mut [Change], mirrors: &HashMap<String, String>) -> bool {
    if has_overlap(layout) {
        return false;
    }
    let fixed_output =
        |layout: &[Change], i: usize| mirrors.values().any(|name| name == &layout[i].output);
    let mut groups: Vec<Vec<usize>> = layout
        .iter()
        .enumerate()
        .filter(|(_, o)| o.enabled)
        .map(|(i, _)| vec![i])
        .collect();
    let mut moved = false;
    while groups.len() > 1 {
        let mut best = None;
        for (i, left) in groups.iter().enumerate() {
            for (j, right) in groups.iter().enumerate() {
                if i == j {
                    continue;
                }
                for &a in left {
                    for &b in right {
                        let (x, y) = layout[a].position;
                        let (u, v) = layout[b].position;
                        let (w, h) = layout[a].logical_size();
                        let (bw, bh) = layout[b].logical_size();
                        let dx = u - x - w as i32;
                        let dy = v - y - h as i32;
                        let shift = if dx >= 0 && dy < 0 && y < v + bh as i32 {
                            (dx, 0)
                        } else if dy >= 0 && dx < 0 && x < u + bw as i32 {
                            (0, dy)
                        } else {
                            continue;
                        };
                        let distance = shift.0 + shift.1;
                        if best.as_ref().is_some_and(|&(d, _, _, _)| d <= distance) {
                            continue;
                        }
                        let mut delta = (-shift.0, -shift.1);
                        let (fixed, moving) =
                            if distance > 0 && right.iter().any(|&k| fixed_output(layout, k)) {
                                delta = shift;
                                (j, i)
                            } else {
                                (i, j)
                            };
                        if distance > 0
                            && groups[moving].iter().any(|&k| {
                                if fixed_output(layout, k) {
                                    return true;
                                }
                                let mut candidate = layout[k].clone();
                                candidate.position.0 += delta.0;
                                candidate.position.1 += delta.1;
                                layout.iter().enumerate().any(|(l, o)| {
                                    o.enabled
                                        && !groups[moving].contains(&l)
                                        && overlaps(&candidate, o)
                                })
                            })
                        {
                            continue;
                        }
                        best = Some((distance, fixed, moving, delta));
                    }
                }
            }
        }
        let Some((distance, fixed, moving, delta)) = best else {
            break;
        };
        moved |= distance > 0;
        for k in std::mem::take(&mut groups[moving]) {
            layout[k].position.0 += delta.0;
            layout[k].position.1 += delta.1;
            groups[fixed].push(k);
        }
        groups.remove(moving);
    }
    moved
}

// A mirror keeps its physical mode but contributes no desktop area. Do not
// import a different arrangement while mirroring. Only move independent heads.
fn automatic_layout(
    displays: &Displays,
    saved: &[Saved],
    mirrors: &HashMap<String, String>,
) -> Option<Vec<Change>> {
    if mirrors.is_empty() {
        // Even a complete saved arrangement must not introduce a collision
        // when it is applied automatically.
        return restored(displays, saved).filter(|next| !has_overlap(next));
    }
    let mut next = layout(displays);
    let mut independent: Vec<_> = next
        .iter()
        .filter(|o| !mirrors.contains_key(&o.output))
        .cloned()
        .collect();
    if !close_gaps(&mut independent, mirrors) || has_overlap(&independent) {
        return None;
    }
    for change in &mut next {
        if let Some(new) = independent.iter().find(|o| o.output == change.output) {
            change.position = new.position;
        }
    }
    Some(next)
}

// Coordinates from unrelated monitor sets have no shared origin. Carry a
// growing edge forward in spatial order, retaining the perpendicular offset.
fn extend_edges(current: &[Change], next: &mut [Change]) {
    for vertical in [false, true] {
        let rect = |c: &Change| {
            let (w, h) = c.logical_size();
            let (x, y) = c.position;
            if vertical {
                (y, x, h as i32, w as i32)
            } else {
                (x, y, w as i32, h as i32)
            }
        };
        let mut order: Vec<_> = (0..current.len())
            .filter(|&i| current[i].enabled && next[i].enabled)
            .collect();
        order.sort_by_key(|&i| rect(&current[i]).0);
        for (slot, &i) in order.iter().enumerate() {
            let (x, y, _, h) = rect(&current[i]);
            for &j in &order[..slot] {
                let (u, v, w, k) = rect(&current[j]);
                if u + w <= x && v < y + h && y < v + k {
                    let (origin, _, size, _) = rect(&next[j]);
                    let edge = origin + size;
                    let coord = if vertical {
                        &mut next[i].position.1
                    } else {
                        &mut next[i].position.0
                    };
                    *coord = (*coord).max(edge);
                }
            }
        }
    }
}

/// Restores connected-output layouts without switching off the last display.
pub fn restored(displays: &Displays, saved: &[Saved]) -> Option<Vec<Change>> {
    let current = layout(displays);
    if has_overlap(&current) {
        return None;
    }
    let monitors = monitor_set(displays);
    let mut next = current.clone();
    let mut joint = true;
    for change in &mut next {
        let entry = displays
            .outputs
            .iter()
            .find(|o| o.name == change.output)
            .and_then(|output| {
                let entry = matching_saved(displays, output, saved, &monitors)?;
                let mode = output
                    .modes
                    .iter()
                    .filter(|m| (m.width, m.height) == (entry.width, entry.height))
                    .min_by_key(|m| (m.refresh_mhz - entry.refresh_mhz).abs())?;
                Some((entry, *mode))
            });
        let Some((entry, mode)) = entry else {
            joint = false;
            continue;
        };
        joint &= entry.monitors == monitors;
        *change = Change {
            key: change.key.clone(),
            output: change.output.clone(),
            enabled: entry.enabled,
            mode,
            scale: entry.scale,
            rotation: entry.rotation,
            position: (entry.x, entry.y),
        };
    }
    // A dock-only profile must not leave the panel dark after unplugging.
    // Prefer a display that is already lit over switching to another one.
    if !next.iter().any(|c| {
        c.enabled
            && displays
                .outputs
                .iter()
                .any(|o| o.name == c.output && o.is_display())
    }) {
        let mut fallback = current;
        return ensure_visible(displays, &mut fallback).then_some(fallback);
    }

    if !joint {
        for (new, old) in next.iter_mut().zip(&current) {
            new.position = old.position;
        }
        extend_edges(&current, &mut next);
        if has_overlap(&next) {
            return None;
        }
    }
    repair_layout(&mut next);
    (next != current).then_some(next)
}

pub const SCALES: [f64; 9] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

/// Checks for usable logical dimensions after compositor rounding, matching the automatic-scale
/// limit.
#[must_use]
pub fn supports_scale(mode: Mode, scale: f64) -> bool {
    let (w, h) = (
        (f64::from(mode.width) / scale).round(),
        (f64::from(mode.height) / scale).round(),
    );
    (scale <= 1.0 && w.max(h) <= 16384.0)
        || (w.max(h) >= 1024.0 && w.min(h) >= 640.0)
        || ((1.75..=2.0).contains(&scale) && w.max(h) >= 960.0 && w.min(h) >= 540.0)
}

#[derive(Default)]
struct State {
    transforms: HashMap<ObjectId, Transform>,
    manager: Option<ZwlrOutputManagerV1>,
    serial: Option<u32>,
    heads: Vec<(ZwlrOutputHeadV1, Output, Vec<ZwlrOutputModeV1>)>,
    modes: HashMap<ObjectId, (usize, usize)>,
    outcome: Option<Result<(), String>>,
    /// Each `wl_output`'s connector name and current mode, which output
    /// management leaves out for a custom mode.
    outputs: Vec<(WlOutput, Option<String>, Option<Mode>)>,
}
impl State {
    fn head(&mut self, head: &ZwlrOutputHeadV1) -> Option<usize> {
        self.heads.iter().position(|(h, ..)| h == head)
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == ZwlrOutputManagerV1::interface().name {
                state.manager = Some(registry.bind(name, version.min(4), qh, ()));
            } else if interface == WlOutput::interface().name && version >= 4 {
                let output = registry.bind(name, 4, qh, ());
                state.outputs.push((output, None, None));
            }
        }
    }
}
impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.outputs.iter_mut().find(|(o, ..)| o == output) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => entry.1 = Some(name.chars().take(96).collect()),
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                refresh,
            } if flags.contains(wl_output::Mode::Current) => {
                entry.2 = Some(Mode {
                    width,
                    height,
                    refresh_mhz: refresh,
                    ..Mode::default()
                });
            }
            _ => {}
        }
    }
}
impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => {
                state.heads.push((
                    head,
                    Output {
                        scale: 1.0,
                        ..Output::default()
                    },
                    Vec::new(),
                ));
            }
            zwlr_output_manager_v1::Event::Done { serial } => state.serial = Some(serial),
            _ => {}
        }
    }
    event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}
impl Dispatch<ZwlrOutputHeadV1, ()> for State {
    fn event(
        state: &mut Self,
        head: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(index) = state.head(head) else {
            return;
        };
        let text = |s: String| s.chars().take(96).collect::<String>();
        match event {
            zwlr_output_head_v1::Event::Name { name } => state.heads[index].1.name = text(name),
            zwlr_output_head_v1::Event::Description { description } => {
                state.heads[index].1.description = text(description);
            }
            zwlr_output_head_v1::Event::Make { make } => state.heads[index].1.make = text(make),
            zwlr_output_head_v1::Event::Model { model } => state.heads[index].1.model = text(model),
            zwlr_output_head_v1::Event::PhysicalSize { width, height } => {
                state.heads[index].1.physical_mm = (width, height);
            }
            zwlr_output_head_v1::Event::Enabled { enabled } => {
                state.heads[index].1.enabled = enabled != 0;
            }
            zwlr_output_head_v1::Event::Position { x, y } => state.heads[index].1.position = (x, y),
            zwlr_output_head_v1::Event::Scale { scale } => state.heads[index].1.scale = scale,
            zwlr_output_head_v1::Event::Transform {
                transform: WEnum::Value(transform),
            } => {
                state.transforms.insert(head.id(), transform);
                state.heads[index].1.rotation = Rotation::from_transform(transform);
            }
            zwlr_output_head_v1::Event::SerialNumber { serial_number } => {
                state.heads[index].1.serial = text(serial_number);
            }
            zwlr_output_head_v1::Event::Mode { mode } => {
                let modes = &mut state.heads[index];
                if modes.2.len() < 128 {
                    state.modes.insert(mode.id(), (index, modes.2.len()));
                    modes.1.modes.push(Mode::default());
                    modes.2.push(mode);
                }
            }
            zwlr_output_head_v1::Event::CurrentMode { mode } => {
                if let Some(&(_, m)) = state.modes.get(&mode.id()) {
                    state.heads[index].1.current = Some(m);
                }
            }
            _ => {}
        }
    }
    event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}
impl Dispatch<ZwlrOutputModeV1, ()> for State {
    fn event(
        state: &mut Self,
        mode: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(&(h, m)) = state.modes.get(&mode.id()) else {
            return;
        };
        let entry = &mut state.heads[h].1.modes[m];
        match event {
            zwlr_output_mode_v1::Event::Size { width, height } => {
                (entry.width, entry.height) = (width, height);
            }
            zwlr_output_mode_v1::Event::Refresh { refresh } => entry.refresh_mhz = refresh,
            zwlr_output_mode_v1::Event::Preferred => entry.preferred = true,
            _ => {}
        }
    }
}
impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.outcome = match event {
            zwlr_output_configuration_v1::Event::Succeeded => Some(Ok(())),
            zwlr_output_configuration_v1::Event::Failed => {
                Some(Err(tr("shell-the-display-rejected-that-setting").into()))
            }
            zwlr_output_configuration_v1::Event::Cancelled => {
                Some(Err(tr("shell-displays-changed-try-again").into()))
            }
            _ => state.outcome.take(),
        }
    }
}
impl Dispatch<ZwlrOutputConfigurationHeadV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrOutputConfigurationHeadV1,
        _: <ZwlrOutputConfigurationHeadV1 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

fn connect() -> Result<(Connection, wayland_client::EventQueue<State>, State), String> {
    let connection = Connection::connect_to_env()
        .map_err(|_| tr("shell-no-display-server-connection").to_owned())?;
    let mut queue = connection.new_event_queue();
    let qh = queue.handle();
    connection.display().get_registry(&qh, ());
    let mut state = State::default();
    queue
        .roundtrip(&mut state)
        .map_err(|_| tr("shell-the-display-server-stopped-responding"))?;
    if state.manager.is_some() {
        let deadline = Instant::now() + Duration::from_secs(2);
        while state.serial.is_none() && Instant::now() < deadline {
            queue
                .roundtrip(&mut state)
                .map_err(|_| tr("shell-the-display-server-stopped-responding"))?;
        }
        // Modes arrive after their heads; one more roundtrip settles them.
        queue
            .roundtrip(&mut state)
            .map_err(|_| tr("shell-the-display-server-stopped-responding"))?;
    }
    settle(&mut state);
    Ok((connection, queue, state))
}

fn settle(state: &mut State) {
    for (index, (_, output, _)) in state.heads.iter_mut().enumerate() {
        if output.name.is_empty() {
            output.name = format!("output-{}", index + 1);
        }
        // Output management names no current mode while a custom mode is in
        // use; the display's own `wl_output` still reports it.
        let running = state
            .outputs
            .iter()
            .find(|(_, name, _)| name.as_deref() == Some(output.name.as_str()))
            .and_then(|(.., mode)| *mode);
        settle_current(output, running);
    }
}

/// Picks the listed mode `running` matches, or adds it as a custom mode.
fn settle_current(output: &mut Output, running: Option<Mode>) {
    if output.current.is_some() || !output.enabled {
        return;
    }
    let Some(running) = running else {
        // Nested and virtual outputs may advertise a single mode without
        // naming it current.
        if output.modes.len() == 1 {
            output.current = Some(0);
        }
        return;
    };
    // A listed mode only counts with the same refresh rate: 59.94 Hz beside
    // a listed 60 Hz is a different mode.
    let listed = output.modes.iter().position(|m| {
        (m.width, m.height, m.refresh_mhz) == (running.width, running.height, running.refresh_mhz)
    });
    output.current = Some(listed.unwrap_or_else(|| {
        output.modes.push(Mode {
            custom: true,
            ..running
        });
        output.modes.len() - 1
    }));
}

fn snapshot(state: &State) -> Displays {
    Displays {
        supported: state.manager.is_some(),
        outputs: state
            .heads
            .iter()
            .map(|(_, output, _)| output.clone())
            // Remote-session virtual outputs are managed by their session.
            .filter(|output| !output.name.starts_with("ENZREMOTE-"))
            .collect(),
    }
}

/// Reads the outputs of the compositor this process is connected to.
pub fn read() -> Displays {
    match connect() {
        Ok((_, _, state)) => snapshot(&state),
        Err(_) => Displays::default(),
    }
}

/// Whether a layout changes which displays are on or their logical geometry.
#[must_use]
pub fn changes_geometry(displays: &Displays, layout: &[Change]) -> bool {
    layout.iter().any(|change| {
        displays
            .outputs
            .iter()
            .find(|o| o.name == change.output)
            .is_some_and(|output| {
                output.enabled != change.enabled
                    || (output.enabled
                        && ((output.scale - change.scale).abs() > 1e-6
                            || output.rotation != change.rotation
                            || output.logical_size() != change.logical_size()))
            })
    })
}

fn preserve_transform(rotation: Rotation, current: Option<Transform>) -> Transform {
    current
        .filter(|&t| Rotation::from_transform(t) == rotation)
        .unwrap_or_else(|| rotation.transform())
}

/// Applies a whole layout. Outputs it does not name keep their state.
pub fn apply(layout: &[Change]) -> Result<(), String> {
    apply_layout(layout, &HashMap::new())
}

fn apply_layout(layout: &[Change], mirrors: &HashMap<String, String>) -> Result<(), String> {
    if layout.iter().any(|c| !(0.5..=4.0).contains(&c.scale)) {
        return Err(tr("shell-scale-is-outside-its-allowed-range").into());
    }
    if !layout.iter().any(|c| c.enabled) {
        return Err(tr("shell-at-least-one-display-must-stay-on").into());
    }
    let (_connection, mut queue, mut state) = connect()?;
    let (Some(manager), Some(serial)) = (state.manager.clone(), state.serial) else {
        return Err(tr("shell-this-compositor-does-not-support-changing-displays").into());
    };
    if layout.iter().any(|c| {
        !state
            .heads
            .iter()
            .any(|(_, o, _)| o.name == c.output && (c.key.is_empty() || c.key == o.key()))
    }) {
        return Err(tr("shell-that-display-is-no-longer-connected").into());
    }
    let qh = queue.handle();
    let configuration = manager.create_configuration(serial, &qh, ());
    for (head, output, modes) in &state.heads {
        if output.enabled
            && (mirrors.contains_key(&output.name)
                || mirrors.values().any(|source| source == &output.name))
        {
            // Include the enabled head as required by output management, but
            // leave every optional property on the clone and source untouched.
            configuration.enable_head(head, &qh, ());
            continue;
        }
        let wanted = layout
            .iter()
            .find(|c| c.output == output.name)
            .cloned()
            .or_else(|| Change::of(output).filter(|_| output.enabled));
        let Some(change) = wanted.filter(|c| c.enabled) else {
            configuration.disable_head(head);
            continue;
        };
        let index = output.modes.iter().position(|m| {
            (m.width, m.height, m.refresh_mhz)
                == (
                    change.mode.width,
                    change.mode.height,
                    change.mode.refresh_mhz,
                )
        });
        let config = match index.and_then(|index| modes.get(index)) {
            Some(mode) => {
                let config = configuration.enable_head(head, &qh, ());
                config.set_mode(mode);
                config
            }
            None if change.mode.custom => {
                let config = configuration.enable_head(head, &qh, ());
                config.set_custom_mode(
                    change.mode.width,
                    change.mode.height,
                    change.mode.refresh_mhz.max(0),
                );
                config
            }
            None => {
                configuration.destroy();
                return Err(tr("shell-that-resolution-is-no-longer-offered").into());
            }
        };
        config.set_scale(change.scale);
        config.set_transform(preserve_transform(
            change.rotation,
            state.transforms.get(&head.id()).copied(),
        ));
        config.set_position(change.position.0, change.position.1);
    }
    configuration.apply();
    let deadline = Instant::now() + Duration::from_secs(3);
    while state.outcome.is_none() && Instant::now() < deadline {
        queue
            .roundtrip(&mut state)
            .map_err(|_| tr("shell-the-display-server-stopped-responding"))?;
    }
    configuration.destroy();
    state
        .outcome
        .unwrap_or_else(|| Err(tr("shell-the-display-did-not-confirm-the-change").into()))
}

// Output management exposes clone dimensions, but only the compositor
// identifies the source. Never guess based on coincident positions.
fn mirror_map(displays: &Displays, rows: &serde_json::Value) -> Option<HashMap<String, String>> {
    let rows = rows.as_array()?;
    let mut mirrors = HashMap::new();
    for output in displays.outputs.iter().filter(|o| o.enabled) {
        let row = rows.iter().find(|r| r["name"] == output.name)?;
        let source = row["mirrorOf"].as_str()?;
        if source == "none" {
            continue;
        }
        let id = source.parse::<i64>().ok()?;
        let name = rows.iter().find(|r| r["id"].as_i64() == Some(id))?["name"].as_str()?;
        if !displays.outputs.iter().any(|o| o.enabled && o.name == name) {
            return None;
        }
        mirrors.insert(output.name.clone(), name.to_owned());
    }
    Some(mirrors)
}

fn retry_delay(attempt: &mut u32) -> Duration {
    let delay = (1_u64 << *attempt).min(15);
    *attempt = (*attempt + 1).min(4);
    Duration::from_secs(delay)
}

/// Restores layouts on connection changes, using the newest received list including at startup.
pub fn restore_on_connect(layouts: std::sync::mpsc::Receiver<Vec<Saved>>, restore_initial: bool) {
    let Ok(mut saved) = layouts.recv() else {
        return;
    };
    let mut connected: Option<Vec<String>> = None;
    let mut failed: Option<(Vec<String>, Vec<Change>, Vec<Change>)> = None;
    let mut attempt = 0;
    // Listen for head events as well as manager events. Without a live
    // connection, fall back to reading the layout every two seconds.
    let mut watch = connect().ok();
    let compositor = crate::compositor::Compositor::from_environment().ok();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok();
    loop {
        loop {
            match layouts.try_recv() {
                Ok(next) => saved = next,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
        let displays = read();
        if !displays.supported {
            watch = None;
            match layouts.recv_timeout(Duration::from_secs(2)) {
                Ok(next) => saved = next,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            continue;
        }
        let keys = monitor_set(&displays);
        let mut retry = None;
        if let Some((set, after, wanted)) = failed.take() {
            if set != keys {
                attempt = 0;
            } else if layout(&displays) != after {
                // Someone has edited the layout since the failed commit.
                connected = Some(keys.clone());
                attempt = 0;
            } else {
                // Some backends already advertise the rejected mode.
                retry = Some(wanted);
            }
        }
        let changed_set = connected.as_ref() != Some(&keys);
        if !changed_set || restore_initial || connected.is_some() {
            let mirrors = if displays.outputs.iter().filter(|o| o.enabled).count() < 2 {
                Some(HashMap::new())
            } else {
                runtime
                    .as_ref()
                    .zip(compositor.as_ref())
                    .and_then(|(rt, c)| rt.block_on(c.request(&["-j", "monitors", "all"])).ok())
                    .and_then(|reply| mirror_map(&displays, &serde_json::from_str(&reply).ok()?))
            };
            let mut wait = None;
            if let Some(mirrors) = mirrors {
                let history = if changed_set { saved.as_slice() } else { &[] };
                if let Some(next) = automatic_layout(&displays, history, &mirrors).or(retry)
                    && apply_layout(&next, &mirrors).is_err()
                {
                    let after = read();
                    if after.supported && monitor_set(&after) == keys {
                        failed = Some((keys.clone(), layout(&after), next));
                    }
                    wait = Some(retry_delay(&mut attempt));
                }
            } else {
                failed = retry.map(|wanted| (keys.clone(), layout(&displays), wanted));
                wait = Some(retry_delay(&mut attempt));
            }
            if let Some(delay) = wait {
                match layouts.recv_timeout(delay) {
                    Ok(next) => {
                        saved = next;
                        failed = None;
                        connected = Some(keys);
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                continue;
            }
        }
        attempt = 0;
        connected = Some(keys);
        if watch.is_none() {
            watch = connect().ok();
        }
        let changed = watch.as_mut().is_some_and(|(_, queue, state)| {
            wait_for_output_event(|| queue.blocking_dispatch(state).is_ok())
        });
        if !changed {
            watch = None;
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

// Existing heads can emit geometry without a new manager serial. Debounce
// one batch, then take a fresh snapshot instead of waiting for another done.
fn wait_for_output_event(dispatch: impl FnOnce() -> bool) -> bool {
    if !dispatch() {
        return false;
    }
    std::thread::sleep(Duration::from_millis(120));
    true
}

/// What closing or opening the lid does to the displays.
#[derive(Clone, Debug, PartialEq)]
pub enum Docking {
    /// Turn these built-in panels off; the layout keeps every other display.
    Park {
        panels: Vec<Change>,
        layout: Vec<Change>,
    },
    /// Turn the parked panels back on.
    Unpark(Vec<Change>),
    Keep,
}

/// With the lid closed and another display on, the built-in panels go off so
/// windows move to the displays that can be seen. They come back when the lid
/// opens or the last other display goes, so a display always stays on.
#[must_use]
pub fn docking(displays: &Displays, lid_closed: bool, parked: &[Change]) -> Docking {
    let other_on = displays
        .outputs
        .iter()
        .any(|output| output.enabled && !output.is_built_in() && output.is_display());
    if lid_closed && other_on {
        let panels: Vec<Change> = displays
            .outputs
            .iter()
            .filter(|output| output.enabled && output.is_built_in())
            .filter_map(Change::of)
            .collect();
        if panels.is_empty() {
            return Docking::Keep;
        }
        let layout = displays
            .outputs
            .iter()
            .filter_map(|output| {
                let mut change = Change::of(output)?;
                change.enabled = output.enabled && !output.is_built_in();
                Some(change)
            })
            .collect();
        return Docking::Park { panels, layout };
    }
    let returning: Vec<Change> = parked
        .iter()
        .filter(|panel| {
            displays
                .outputs
                .iter()
                .any(|output| output.name == panel.output && !output.enabled)
        })
        .cloned()
        .collect();
    if returning.is_empty() {
        Docking::Keep
    } else {
        Docking::Unpark(returning)
    }
}

/// An input to [`dock_with_lid`].
pub enum DockEvent {
    LidClosed(bool),
    OutputsChanged,
}

/// Applies [`docking`] whenever the lid or the connected displays change.
/// `sender` feeds output changes into the same channel as the lid.
pub fn dock_with_lid(
    events: std::sync::mpsc::Receiver<DockEvent>,
    sender: std::sync::mpsc::Sender<DockEvent>,
) {
    std::thread::spawn(move || {
        let Ok((_connection, mut queue, mut state)) = connect() else {
            return;
        };
        loop {
            let before = state.serial;
            while state.serial == before {
                if queue.blocking_dispatch(&mut state).is_err() {
                    return;
                }
            }
            if sender.send(DockEvent::OutputsChanged).is_err() {
                return;
            }
        }
    });
    let record = parked_record();
    // A restarted Shell picks up the panels it turned off before, so opening
    // the lid still brings them back.
    let mut parked = record.as_deref().map(load_parked).unwrap_or_default();
    let mut closed = false;
    let mut retry: Option<Instant> = None;
    let mut attempt = 0;
    loop {
        if let Some(deadline) = retry {
            // Output events caused by the failed modeset must not drive retries.
            let wait = deadline.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                match events.recv_timeout(wait) {
                    Ok(DockEvent::LidClosed(now)) => {
                        closed = now;
                        continue;
                    }
                    Ok(DockEvent::OutputsChanged) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        } else {
            match events.recv() {
                Ok(DockEvent::LidClosed(now)) => closed = now,
                Ok(DockEvent::OutputsChanged) => {}
                Err(_) => return,
            }
        }
        let mut displays = read();
        if !displays.supported {
            retry = Some(Instant::now() + retry_delay(&mut attempt));
            continue;
        }
        if retry.take().is_some() {
            // A failed commit can still leave the head reporting 'enabled'.
            for output in &mut displays.outputs {
                if parked.iter().any(|panel| panel.output == output.name) {
                    output.enabled = false;
                }
            }
        }
        // A panel turned back on some other way is no longer the Shell's to
        // restore, so a later choice to turn it off stays.
        let before = parked.len();
        parked.retain(|panel| {
            displays
                .outputs
                .iter()
                .any(|output| output.name == panel.output && !output.enabled)
        });
        if parked.len() != before
            && let Some(record) = &record
        {
            save_parked(record, &parked);
        }
        match docking(&displays, closed, &parked) {
            Docking::Park { panels, layout } => {
                if apply(&layout).is_ok() {
                    parked.retain(|old| panels.iter().all(|new| new.output != old.output));
                    parked.extend(panels);
                    if let Some(record) = &record {
                        save_parked(record, &parked);
                    }
                }
            }
            Docking::Unpark(panels) => {
                let mut layout = rollback(&displays, &panels);
                for change in &mut layout {
                    if panels.iter().any(|panel| panel.output == change.output) {
                        change.enabled = true;
                    }
                }
                if apply(&layout).is_ok() {
                    attempt = 0;
                    parked.retain(|old| panels.iter().all(|new| new.output != old.output));
                    if let Some(record) = &record {
                        save_parked(record, &parked);
                    }
                } else {
                    retry = Some(Instant::now() + retry_delay(&mut attempt));
                }
            }
            Docking::Keep => {}
        }
    }
}

fn built_in(output: &str) -> bool {
    ["eDP", "LVDS", "DSI"]
        .iter()
        .any(|prefix| output.starts_with(prefix))
}

/// Where [`dock_with_lid`] keeps the panels it turned off. The runtime
/// directory lasts as long as the login, like the display server's state.
fn parked_record() -> Option<std::path::PathBuf> {
    let runtime = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    runtime
        .is_absolute()
        .then(|| runtime.join("enzui-shell-docked-panels.json"))
}

fn load_parked(path: &std::path::Path) -> Vec<Change> {
    use std::io::Read;
    let mut text = String::new();
    let read =
        std::fs::File::open(path).and_then(|file| file.take(64 << 10).read_to_string(&mut text));
    if read.is_err() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<Change>>(&text)
        .unwrap_or_default()
        .into_iter()
        .filter(|panel| built_in(&panel.output))
        .collect()
}

fn save_parked(path: &std::path::Path, parked: &[Change]) {
    if parked.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let Ok(json) = serde_json::to_vec(parked) else {
        return;
    };
    let temporary = path.with_extension("new");
    if std::fs::write(&temporary, json).is_err() || std::fs::rename(&temporary, path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// The argument that runs the Settings executable as a [`RevertGuard`].
pub const REVERT_GUARD_ARGUMENT: &str = "--display-revert-guard";

/// Waits between a [`RevertGuard`]'s restore attempts. A display server that is
/// still applying another change can refuse or miss the first one.
const RESTORE_RETRIES: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];

/// A separate process that restores a display layout unless released, so an
/// unconfirmed change is undone even when Settings exits or stops responding.
pub struct RevertGuard(Box<dyn std::io::Write + Send>);

impl RevertGuard {
    /// Starts this executable as the guard for `previous`. It restores that
    /// layout when its input ends or `limit` passes without
    /// [`RevertGuard::release`].
    pub fn start(previous: &[Change], limit: Duration) -> Option<Self> {
        use std::io::Write;
        use std::os::unix::process::CommandExt;
        let line = serde_json::to_string(previous).ok()?;
        let executable = std::env::current_exe().ok()?;
        let (program, script) = guard_program(&executable, std::env::args_os().next());
        let mut command = std::process::Command::new(program);
        command.args(script);
        let mut child = command
            .arg(REVERT_GUARD_ARGUMENT)
            .arg(limit.as_secs().to_string())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .inspect_err(|error| eprintln!("display revert guard did not start: {error}"))
            .ok()?;
        let mut input = child.stdin.take()?;
        let sent = writeln!(input, "{line}").is_ok();
        std::thread::spawn(move || child.wait());
        if !sent {
            eprintln!("display revert guard exited before it was armed");
        }
        sent.then_some(Self::from_input(input))
    }
    /// A guard that is told the outcome through `input`; ending it restores.
    #[doc(hidden)]
    pub fn from_input(input: impl std::io::Write + Send + 'static) -> Self {
        Self(Box::new(input))
    }
    /// Keeps the current layout; the guard exits without restoring.
    pub fn release(mut self) {
        use std::io::Write;
        let _ = self.0.write_all(b"keep\n").and_then(|()| self.0.flush());
    }
}

/// The program and leading arguments that run `executable` again. Started through
/// the dynamic loader, the running executable is the loader and the program is
/// its first argument.
fn guard_program(
    executable: &std::path::Path,
    first: Option<std::ffi::OsString>,
) -> (std::path::PathBuf, Option<std::ffi::OsString>) {
    let loader = executable
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("ld-linux") || name.starts_with("ld.so"));
    let script = first.filter(|first| {
        loader && std::path::Path::new(first).is_absolute() && std::path::Path::new(first).is_file()
    });
    (executable.to_path_buf(), script)
}

/// Runs a [`RevertGuard`] process and returns its exit code.
pub fn revert_guard(
    arguments: &[String],
    restore: impl FnMut(&[Change]) -> Result<(), String>,
) -> i32 {
    use std::io::{BufRead, Read};
    let [seconds] = arguments else {
        return 2;
    };
    let Ok(seconds) = seconds.parse::<u64>() else {
        return 2;
    };
    let mut input = std::io::BufReader::new(std::io::stdin().take(1 << 20));
    let mut line = String::new();
    if input.read_line(&mut line).is_err() {
        return 2;
    }
    let Ok(previous) = serde_json::from_str::<Vec<Change>>(&line) else {
        return 2;
    };
    let (answered, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = input.read_line(&mut line);
        let _ = answered.send(line);
    });
    match answer.recv_timeout(Duration::from_secs(seconds.min(600))) {
        Ok(line) if line == "keep\n" => 0,
        _ if restore_with_retries(&previous, restore, &RESTORE_RETRIES, std::thread::sleep) => 0,
        _ => 1,
    }
}

/// Tries `restore` once and again after each wait, logging every failure.
fn restore_with_retries(
    previous: &[Change],
    mut restore: impl FnMut(&[Change]) -> Result<(), String>,
    waits: &[Duration],
    mut sleep: impl FnMut(Duration),
) -> bool {
    let attempts = waits.len() + 1;
    for attempt in 1..=attempts {
        match restore(previous) {
            Ok(()) => {
                if attempt > 1 {
                    eprintln!("display revert guard restored the layout on attempt {attempt}");
                }
                return true;
            }
            Err(error) => {
                eprintln!(
                    "display revert guard could not restore the layout (attempt {attempt} of {attempts}): {error}"
                );
            }
        }
        if let Some(wait) = waits.get(attempt - 1) {
            sleep(*wait);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revert_guard_retries_until_restored() {
        let previous = layout(&two());
        let mut attempts = Vec::new();
        let mut waits = Vec::new();
        let restored = restore_with_retries(
            &previous,
            |layout| {
                assert_eq!(layout, previous.as_slice());
                attempts.push(());
                if attempts.len() < 3 {
                    Err("the display did not confirm the change".into())
                } else {
                    Ok(())
                }
            },
            &RESTORE_RETRIES,
            |wait| waits.push(wait),
        );
        assert!(restored);
        assert_eq!(attempts.len(), 3);
        assert_eq!(waits, RESTORE_RETRIES[..2]);

        let mut attempts = 0;
        let mut waited = Duration::ZERO;
        let restored = restore_with_retries(
            &previous,
            |_| {
                attempts += 1;
                Err("the display server stopped responding".into())
            },
            &RESTORE_RETRIES,
            |wait| waited += wait,
        );
        assert!(!restored);
        assert_eq!(attempts, RESTORE_RETRIES.len() + 1);
        assert_eq!(waited, RESTORE_RETRIES.iter().sum());
    }

    #[test]
    fn docking_restores_each_monitor_set_after_saving_the_other() {
        let docked = two();
        let mut single = docked.clone();
        single.outputs.pop();
        let mut solo = layout(&single);
        solo[0].scale = 1.75;
        let mut extended = layout(&docked);
        extended[0].scale = 1.25;
        extended[1].position = (1600, 0);
        let mut history = Vec::new();
        remember(&mut history, &saved(&single, &solo)).unwrap();
        remember(&mut history, &saved(&docked, &extended)).unwrap();
        let mut json = serde_json::to_value(&history).unwrap();
        let rows = json.as_array_mut().unwrap();
        let mut invalid = rows[0].clone();
        invalid["scale"] = 0.into();
        rows.extend([invalid, serde_json::json!({"key": 7})]);
        assert_eq!(saved_from_json(Some(&json)), history);
        assert_eq!(restored(&single, &history), Some(solo.clone()));
        solo[0].scale = 1.5;
        remember(&mut history, &saved(&single, &solo)).unwrap();
        assert_eq!(restored(&docked, &history), Some(extended));
        assert_eq!(restored(&single, &history), Some(solo));
        assert_eq!(history.len(), 3);

        let mut moved = single;
        moved.outputs[0].name = "eDP-2".into();
        assert_eq!(restored(&moved, &history).unwrap()[0].scale, 1.5);
        let mut legacy = serde_json::to_value(&history[2..]).unwrap();
        legacy[0].as_object_mut().unwrap().remove("monitors");
        let legacy = saved_from_json(Some(&legacy));
        assert_eq!(restored(&moved, &legacy).unwrap()[0].scale, 1.5);
    }

    #[test]
    fn preserve_order_clones_overlaps_and_reflections() {
        let a = layout(&two())[0].clone();
        let mut l = vec![a.clone(), a.clone(), a];
        l[1].output = "C".into();
        l[2].output = "B".into();
        l[1].position = (2100, 130);
        l[2].position = (1000, 100);
        assert!(repair_layout(&mut l));
        assert_eq!(l[1].position, (2000, 130));
        assert_eq!(l[2].position, (1000, 100));
        l[1].position = (40, 1110);
        l[2].position = (30, 500);
        assert!(repair_layout(&mut l));
        assert_eq!(l[1].position, (40, 1000));
        for x in [0, 20] {
            l[1].position = (x, 0);
            l[2].position = (1646, 0);
            let original = l.clone();
            assert!(!repair_layout(&mut l));
            assert_eq!(l, original);
        }
        assert_eq!(
            preserve_transform(Rotation::Right, Some(Transform::Flipped90)),
            Transform::Flipped90
        );
    }

    #[test]
    fn rollback_tracks_survivors_and_leaves_a_replacement_alone() {
        let mut d = two();
        let previous = layout(&d);
        d.outputs.remove(1);
        d.outputs[0].scale = 1.0;
        d.outputs[0].name = "DP-2".into();
        assert_eq!(rollback(&d, &previous)[0].scale, 2.0);
        d.outputs[0].serial = "replacement".into();
        assert_eq!(rollback(&d, &previous), layout(&d));
        d.outputs[0].enabled = false;
        assert!(rollback(&d, &previous)[0].enabled);
    }

    #[test]
    fn external_only_does_not_strand_the_remaining_panel() {
        let mut d = two();
        d.outputs[0].enabled = false;
        let history = saved(&d, &layout(&d));
        assert!(restored(&d, &history).is_none());
        d.outputs.pop();
        assert!(restored(&d, &history).unwrap()[0].enabled);
    }

    fn two() -> Displays {
        let mode = |w, h| Mode {
            width: w,
            height: h,
            refresh_mhz: 60_000,
            preferred: true,
            custom: false,
        };
        Displays {
            supported: true,
            outputs: vec![
                Output {
                    name: "eDP-1".into(),
                    make: "BOE".into(),
                    model: "X".into(),
                    serial: "1".into(),
                    enabled: true,
                    modes: vec![mode(2000, 1000)],
                    current: Some(0),
                    scale: 2.0,
                    ..Output::default()
                },
                Output {
                    name: "DP-1".into(),
                    make: "Dell".into(),
                    model: "U".into(),
                    serial: "7".into(),
                    enabled: true,
                    modes: vec![mode(1920, 1080), mode(1280, 720)],
                    current: Some(0),
                    scale: 1.0,
                    position: (1000, 0),
                    ..Output::default()
                },
            ],
        }
    }
}
