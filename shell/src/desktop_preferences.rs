use enzui_shell::i18n::tr;
use enzui_shell::tr;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKey {
    InnerGap,
    OuterGap,
    Border,
    BorderColor,
    BorderCustom,
    BorderOpacity,
    InactiveBorderOpacity,
    Rounding,
    Animations,
    AnimationRate,
    AnimationStyle,
    FocusPointer,
    NaturalScroll,
    PointerSpeed,
    PointerAcceleration,
    LeftHanded,
    ScrollSpeed,
    TapToClick,
    DisableWhileTyping,
    RepeatDelay,
    RepeatRate,
    CapsLock,
    ComposeKey,
    LayoutSwitch,
    Gestures,
    Zoom,
    CursorSize,
    StickyKeys,
    SlowKeys,
    BounceKeys,
    ColorFilter,
    SuperKey,
}
impl OptionKey {
    pub const ALL: [Self; 32] = [
        Self::InnerGap,
        Self::OuterGap,
        Self::Border,
        Self::BorderColor,
        Self::BorderCustom,
        Self::BorderOpacity,
        Self::InactiveBorderOpacity,
        Self::Rounding,
        Self::Animations,
        Self::AnimationRate,
        Self::AnimationStyle,
        Self::FocusPointer,
        Self::NaturalScroll,
        Self::PointerSpeed,
        Self::PointerAcceleration,
        Self::LeftHanded,
        Self::ScrollSpeed,
        Self::TapToClick,
        Self::DisableWhileTyping,
        Self::RepeatDelay,
        Self::RepeatRate,
        Self::CapsLock,
        Self::ComposeKey,
        Self::LayoutSwitch,
        Self::Gestures,
        Self::Zoom,
        Self::CursorSize,
        Self::StickyKeys,
        Self::SlowKeys,
        Self::BounceKeys,
        Self::ColorFilter,
        Self::SuperKey,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::InnerGap => "gaps_inner",
            Self::OuterGap => "gaps_outer",
            Self::Border => "border_size",
            Self::BorderColor => "border_color",
            Self::BorderCustom => "border_custom",
            Self::BorderOpacity => "border_opacity",
            Self::InactiveBorderOpacity => "border_inactive_opacity",
            Self::Rounding => "rounding",
            Self::Animations => "animations",
            Self::AnimationRate => "animation_rate",
            Self::AnimationStyle => "animation_style",
            Self::FocusPointer => "focus_pointer",
            Self::NaturalScroll => "natural_scroll",
            Self::PointerSpeed => "pointer_speed",
            Self::PointerAcceleration => "pointer_acceleration",
            Self::LeftHanded => "left_handed",
            Self::ScrollSpeed => "scroll_speed",
            Self::TapToClick => "tap_to_click",
            Self::DisableWhileTyping => "disable_while_typing",
            Self::RepeatDelay => "repeat_delay",
            Self::RepeatRate => "repeat_rate",
            Self::CapsLock => "caps_lock",
            Self::ComposeKey => "compose_key",
            Self::LayoutSwitch => "layout_switch",
            Self::Gestures => "gestures",
            Self::Zoom => "zoom",
            Self::CursorSize => "cursor_size",
            Self::StickyKeys => "sticky_keys",
            Self::SlowKeys => "slow_keys",
            Self::BounceKeys => "bounce_keys",
            Self::ColorFilter => "color_filter",
            Self::SuperKey => "super_key",
        }
    }
    pub fn bounds(self) -> (i32, i32) {
        match self {
            Self::InnerGap => (0, 48),
            Self::OuterGap => (0, 96),
            Self::Border => (0, 6),
            Self::BorderColor => (0, BorderColor::ALL.len() as i32 - 1),
            Self::BorderCustom => (0, 0xff_ffff),
            Self::BorderOpacity | Self::InactiveBorderOpacity => (0, 100),
            Self::Rounding => (0, 32),
            Self::AnimationRate => (25, 200),
            Self::AnimationStyle => (0, 3),
            Self::PointerSpeed => (-100, 100),
            Self::ScrollSpeed => (25, 300),
            Self::RepeatDelay => (150, 1000),
            Self::RepeatRate => (10, 80),
            Self::CapsLock => (0, CapsLock::ALL.len() as i32 - 1),
            Self::ComposeKey => (0, ComposeKey::ALL.len() as i32 - 1),
            Self::LayoutSwitch => (0, LayoutSwitch::ALL.len() as i32 - 1),
            Self::Zoom => (ZOOM_MIN, ZOOM_MAX),
            Self::CursorSize => (16, 96),
            Self::ColorFilter => (0, 4),
            Self::SuperKey => (0, SuperKey::ALL.len() as i32 - 1),
            _ => (0, 1),
        }
    }
    pub fn toggle(self) -> bool {
        matches!(
            self,
            Self::Animations
                | Self::FocusPointer
                | Self::NaturalScroll
                | Self::PointerAcceleration
                | Self::LeftHanded
                | Self::TapToClick
                | Self::DisableWhileTyping
                | Self::Gestures
                | Self::StickyKeys
                | Self::SlowKeys
                | Self::BounceKeys
        )
    }
}
/// What the focused window's border is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderColor {
    /// Neutral floating borders and an accent border on the focused tile.
    Automatic,
    Accent,
    Neutral,
    White,
    /// The colour chosen in `CompositorPreferences::border_custom`.
    Custom,
}
impl BorderColor {
    pub const ALL: [Self; 5] = [
        Self::Automatic,
        Self::Accent,
        Self::Neutral,
        Self::White,
        Self::Custom,
    ];
    pub fn from_value(value: i32) -> Self {
        usize::try_from(value)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::Automatic)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => tr("shell-border-color-automatic"),
            Self::Accent => tr("shell-border-color-accent"),
            Self::Neutral => tr("shell-border-color-neutral"),
            Self::White => tr("shell-border-color-white"),
            Self::Custom => tr("shell-border-color-custom"),
        }
    }
}
pub const MAX_LAYOUTS: usize = 4;
/// Screen zoom around the pointer, in percent.
pub const ZOOM_MIN: i32 = 100;
pub const ZOOM_MAX: i32 = 800;
pub const ZOOM_STEP: i32 = 50;

/// What Caps Lock does, as an XKB option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapsLock {
    Default,
    Control,
    Escape,
    Off,
}
impl CapsLock {
    pub const ALL: [Self; 4] = [Self::Default, Self::Control, Self::Escape, Self::Off];
    pub fn from_value(value: i32) -> Self {
        Self::ALL
            .get(value as usize)
            .copied()
            .unwrap_or(Self::Default)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => tr("shell-caps-lock-default"),
            Self::Control => tr("shell-control"),
            Self::Escape => tr("shell-escape"),
            Self::Off => tr("shell-disabled"),
        }
    }
    pub fn xkb_option(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Control => "caps:ctrl_modifier",
            Self::Escape => "caps:escape",
            Self::Off => "caps:none",
        }
    }
}

/// Which key starts a Compose sequence, as an XKB option. `Default` keeps
/// the computer's own setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposeKey {
    Default,
    RightAlt,
    Menu,
    RightCtrl,
}
impl ComposeKey {
    pub const ALL: [Self; 4] = [Self::Default, Self::RightAlt, Self::Menu, Self::RightCtrl];
    pub fn from_value(value: i32) -> Self {
        usize::try_from(value)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::Default)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => tr("shell-compose-key-none"),
            Self::RightAlt => tr("shell-compose-key-right-alt"),
            Self::Menu => tr("shell-compose-key-menu"),
            Self::RightCtrl => tr("shell-compose-key-right-ctrl"),
        }
    }
    pub fn xkb_option(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::RightAlt => "compose:ralt",
            Self::Menu => "compose:menu",
            Self::RightCtrl => "compose:rctrl",
        }
    }
}

/// What pressing and releasing Super on its own opens with the Island bar.
/// The framed bar keeps Super for shortcuts only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperKey {
    /// Search, desktops and the current desktop's windows together; Search
    /// alone on a tiling desktop. A tap over a fullscreen app does nothing.
    Overview,
    Search,
    Nothing,
}
impl SuperKey {
    pub const ALL: [Self; 3] = [Self::Overview, Self::Search, Self::Nothing];
    pub fn from_value(value: i32) -> Self {
        usize::try_from(value)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::Overview)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => tr("shell-super-key-overview"),
            Self::Search => tr("shell-super-key-search"),
            Self::Nothing => tr("shell-super-key-nothing"),
        }
    }
}

/// The key combination that moves to the next keyboard layout. Super +
/// Space is not offered: the shell uses it for Quick Search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutSwitch {
    Off,
    AltShift,
    CtrlSpace,
}
impl LayoutSwitch {
    pub const ALL: [Self; 3] = [Self::Off, Self::AltShift, Self::CtrlSpace];
    pub fn from_value(value: i32) -> Self {
        Self::ALL
            .get(value as usize)
            .copied()
            .unwrap_or(Self::AltShift)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => tr("shell-no-shortcut"),
            Self::AltShift => "Alt + Shift",
            Self::CtrlSpace => "Ctrl + Space",
        }
    }
    pub fn xkb_option(self) -> &'static str {
        match self {
            Self::Off => "",
            Self::AltShift => "grp:alt_shift_toggle",
            Self::CtrlSpace => "grp:ctrl_space_toggle",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompositorPreferences {
    pub gaps_inner: u16,
    pub gaps_outer: u16,
    pub border_size: u16,
    /// What the focused window's border is drawn in (`BorderColor`).
    pub border_color: u8,
    /// The custom border colour as 0xRRGGBB, used when `border_color` is
    /// `BorderColor::Custom`.
    pub border_custom: u32,
    /// Opacity of the focused window's border, in percent.
    pub border_opacity: u8,
    /// Opacity of every other window's border, in percent.
    pub border_inactive_opacity: u8,
    /// Window corner radius; unset follows the theme's window radius, so the
    /// compositor rounds windows as enzUI apps draw their own elsewhere.
    pub rounding: Option<u16>,
    pub animations: bool,
    pub animation_rate: u16,
    pub animation_style: u8,
    pub focus_pointer: bool,
    pub natural_scroll: bool,
    pub pointer_speed: i16,
    pub pointer_acceleration: bool,
    pub left_handed: bool,
    pub scroll_speed: u16,
    pub tap_to_click: bool,
    pub disable_while_typing: bool,
    pub repeat_delay: u16,
    pub repeat_rate: u16,
    pub caps_lock: u8,
    /// Which key starts a Compose sequence (`ComposeKey`).
    pub compose_key: u8,
    pub layout_switch: u8,
    /// Three-finger touchpad swipes switch desktops and open the overview.
    pub gestures: bool,
    /// Percent; 100 is no zoom.
    pub zoom: u16,
    /// Pointer size in pixels.
    pub cursor_size: u16,
    pub sticky_keys: bool,
    pub slow_keys: bool,
    pub bounce_keys: bool,
    pub color_filter: u8,
    /// Comma-separated XKB layout codes; empty keeps the compositor's own.
    pub keyboard_layouts: String,
    /// The program Super+Return starts; empty keeps the installed desktop's.
    pub terminal: String,
    /// X11 apps draw at the display's full resolution (sharp, sized by the
    /// app) instead of being scaled up by the compositor.
    pub x11_sharp: bool,
    /// Colour mode per output name (`wide`, `hdr`); absent is standard sRGB.
    pub color_modes: std::collections::BTreeMap<String, String>,
    /// Chosen chords per changeable action (`crate::shortcut_map`); an
    /// action not listed keeps its default.
    pub shortcuts: std::collections::BTreeMap<String, String>,
    pub custom_shortcuts: std::collections::BTreeMap<String, crate::shortcut_map::CustomShortcut>,
    /// What a lone Super press opens (`SuperKey`).
    pub super_key: u8,
}
impl Default for CompositorPreferences {
    fn default() -> Self {
        Self {
            gaps_inner: 6,
            gaps_outer: 12,
            border_size: 2,
            border_color: 0,
            border_custom: 0x0a84ff,
            border_opacity: 80,
            border_inactive_opacity: 20,
            rounding: None,
            animations: true,
            animation_rate: 150,
            animation_style: 0,
            focus_pointer: false,
            natural_scroll: false,
            pointer_speed: 0,
            pointer_acceleration: true,
            left_handed: false,
            scroll_speed: 100,
            tap_to_click: true,
            disable_while_typing: true,
            repeat_delay: 600,
            repeat_rate: 25,
            caps_lock: 0,
            compose_key: 0,
            layout_switch: 1,
            gestures: true,
            zoom: 100,
            cursor_size: 24,
            sticky_keys: false,
            slow_keys: false,
            bounce_keys: false,
            color_filter: 0,
            keyboard_layouts: String::new(),
            terminal: String::new(),
            x11_sharp: false,
            color_modes: std::collections::BTreeMap::new(),
            shortcuts: std::collections::BTreeMap::new(),
            custom_shortcuts: std::collections::BTreeMap::new(),
            super_key: 0,
        }
    }
}
impl CompositorPreferences {
    pub fn from_json(value: Option<&serde_json::Value>) -> Result<Self, String> {
        let mut result: Self = match value {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| tr("shell-invalid-compositor-preferences"))?,
            None => Self::default(),
        };
        let keys = result.shortcut_keys();
        crate::shortcut_map::preserve_existing_assignments(
            &mut result.shortcuts,
            &result.custom_shortcuts,
            &keys,
        );
        result.validate()?;
        Ok(result)
    }
    pub fn motion(&self) -> crate::motion::Policy {
        crate::motion::Policy {
            rate: self.animation_rate,
            windows: self.animations,
        }
    }
    /// The window corner radius in effect: the chosen one, else the theme's.
    pub fn rounding(&self) -> u16 {
        self.rounding.unwrap_or_else(|| {
            let (min, max) = OptionKey::Rounding.bounds();
            enzui_theme::text_defaults::window_radius()
                .round()
                .clamp(min as f32, max as f32) as u16
        })
    }
    pub fn value(&self, key: OptionKey) -> i32 {
        match key {
            OptionKey::InnerGap => self.gaps_inner.into(),
            OptionKey::OuterGap => self.gaps_outer.into(),
            OptionKey::Border => self.border_size.into(),
            OptionKey::BorderColor => self.border_color.into(),
            OptionKey::BorderCustom => self.border_custom as i32,
            OptionKey::BorderOpacity => self.border_opacity.into(),
            OptionKey::InactiveBorderOpacity => self.border_inactive_opacity.into(),
            OptionKey::Rounding => self.rounding().into(),
            OptionKey::Animations => self.animations.into(),
            OptionKey::AnimationRate => self.animation_rate.into(),
            OptionKey::AnimationStyle => self.animation_style.into(),
            OptionKey::FocusPointer => self.focus_pointer.into(),
            OptionKey::NaturalScroll => self.natural_scroll.into(),
            OptionKey::PointerSpeed => self.pointer_speed.into(),
            OptionKey::PointerAcceleration => self.pointer_acceleration.into(),
            OptionKey::LeftHanded => self.left_handed.into(),
            OptionKey::ScrollSpeed => self.scroll_speed.into(),
            OptionKey::TapToClick => self.tap_to_click.into(),
            OptionKey::DisableWhileTyping => self.disable_while_typing.into(),
            OptionKey::RepeatDelay => self.repeat_delay.into(),
            OptionKey::RepeatRate => self.repeat_rate.into(),
            OptionKey::CapsLock => self.caps_lock.into(),
            OptionKey::ComposeKey => self.compose_key.into(),
            OptionKey::LayoutSwitch => self.layout_switch.into(),
            OptionKey::Gestures => self.gestures.into(),
            OptionKey::Zoom => self.zoom.into(),
            OptionKey::CursorSize => self.cursor_size.into(),
            OptionKey::StickyKeys => self.sticky_keys.into(),
            OptionKey::SlowKeys => self.slow_keys.into(),
            OptionKey::BounceKeys => self.bounce_keys.into(),
            OptionKey::ColorFilter => self.color_filter.into(),
            OptionKey::SuperKey => self.super_key.into(),
        }
    }
    pub fn set(&mut self, key: OptionKey, value: i32) -> Result<(), String> {
        let (min, max) = key.bounds();
        if !(min..=max).contains(&value) {
            return Err(
                tr!("shell-must-be-between-and", "arg0" => key.key().to_owned(), "arg1" => format!("{:}", min), "arg2" => format!("{:}", max)),
            );
        }
        match key {
            OptionKey::InnerGap => self.gaps_inner = value as u16,
            OptionKey::OuterGap => self.gaps_outer = value as u16,
            OptionKey::Border => self.border_size = value as u16,
            OptionKey::BorderColor => self.border_color = value as u8,
            OptionKey::BorderCustom => self.border_custom = value as u32,
            OptionKey::BorderOpacity => self.border_opacity = value as u8,
            OptionKey::InactiveBorderOpacity => self.border_inactive_opacity = value as u8,
            OptionKey::Rounding => self.rounding = Some(value as u16),
            OptionKey::Animations => self.animations = value != 0,
            OptionKey::AnimationRate => self.animation_rate = value as u16,
            OptionKey::AnimationStyle => self.animation_style = value as u8,
            OptionKey::FocusPointer => self.focus_pointer = value != 0,
            OptionKey::NaturalScroll => self.natural_scroll = value != 0,
            OptionKey::PointerSpeed => self.pointer_speed = value as i16,
            OptionKey::PointerAcceleration => self.pointer_acceleration = value != 0,
            OptionKey::LeftHanded => self.left_handed = value != 0,
            OptionKey::ScrollSpeed => self.scroll_speed = value as u16,
            OptionKey::TapToClick => self.tap_to_click = value != 0,
            OptionKey::DisableWhileTyping => self.disable_while_typing = value != 0,
            OptionKey::RepeatDelay => self.repeat_delay = value as u16,
            OptionKey::RepeatRate => self.repeat_rate = value as u16,
            OptionKey::CapsLock => self.caps_lock = value as u8,
            OptionKey::ComposeKey => self.compose_key = value as u8,
            OptionKey::LayoutSwitch => self.layout_switch = value as u8,
            OptionKey::Gestures => self.gestures = value != 0,
            OptionKey::Zoom => self.zoom = value as u16,
            OptionKey::CursorSize => self.cursor_size = value as u16,
            OptionKey::StickyKeys => self.sticky_keys = value != 0,
            OptionKey::SlowKeys => self.slow_keys = value != 0,
            OptionKey::BounceKeys => self.bounce_keys = value != 0,
            OptionKey::ColorFilter => self.color_filter = value as u8,
            OptionKey::SuperKey => self.super_key = value as u8,
        }
        Ok(())
    }
    pub fn layouts(&self) -> Vec<&str> {
        self.keyboard_layouts
            .split(',')
            .filter(|code| !code.is_empty())
            .collect()
    }
    pub fn set_layouts(&mut self, layouts: &[String]) -> Result<(), String> {
        if layouts.len() > MAX_LAYOUTS
            || !layouts
                .iter()
                .all(|code| crate::system_settings::valid_layout_entry(code))
        {
            return Err(tr("shell-keyboard-layouts-must-be-up-to-four-xkb-layout-codes").into());
        }
        let mut unique: Vec<&str> = Vec::new();
        for code in layouts {
            if !unique.contains(&code.as_str()) {
                unique.push(code);
            }
        }
        self.keyboard_layouts = unique.join(",");
        Ok(())
    }
    pub(crate) fn shortcut_keys(&self) -> crate::shortcut_map::KeyLabels {
        let (layout, variant, options) = keyboard(self, &system_keyboard());
        crate::shortcut_map::KeyLabels::configured(&layout, &variant, &options)
    }
    pub fn validate(&self) -> Result<(), String> {
        for key in OptionKey::ALL {
            let (min, max) = key.bounds();
            if !(min..=max).contains(&self.value(key)) {
                return Err(tr("shell-compositor-preferences-exceed-their-bounds").into());
            }
        }
        let layouts: Vec<String> = self.layouts().into_iter().map(str::to_owned).collect();
        if layouts.len() > MAX_LAYOUTS
            || !layouts
                .iter()
                .all(|code| crate::system_settings::valid_layout_entry(code))
        {
            return Err(tr("shell-invalid-keyboard-layouts").into());
        }
        if !valid_terminal(&self.terminal) {
            return Err(tr("shell-invalid-terminal").into());
        }
        if self.color_modes.len() > 8
            || !self.color_modes.iter().all(|(output, mode)| {
                valid_output_name(output) && COLOR_MODES.contains(&mode.as_str())
            })
        {
            return Err(tr("shell-invalid-colour-modes").into());
        }
        crate::shortcut_map::validate(
            &self.shortcuts,
            &self.custom_shortcuts,
            &self.shortcut_keys(),
            None,
        )
    }

    pub(crate) fn shortcuts_from_account(value: &serde_json::Value) -> Result<Self, String> {
        let mut next = Self::from_json(value.get("compositor"))?;
        if !next.shortcuts.contains_key("search") {
            let legacy = value
                .get("quick_search")
                .and_then(|search| search.get("shortcut"));
            let chord = match legacy.and_then(serde_json::Value::as_str) {
                Some("ctrl_space") => Some("CTRL + SPACE"),
                Some("alt_space") => Some("ALT + SPACE"),
                Some("off") => Some(""),
                _ => None,
            };
            if let Some(chord) = chord {
                next.set_shortcut("search", Some(chord))?;
            }
        }
        Ok(next)
    }

    /// Chooses a chord, or restores the default when the chord is absent.
    pub fn set_shortcut(&mut self, id: &str, chord: Option<&str>) -> Result<(), String> {
        let mut choices = self.shortcuts.clone();
        match (id, chord) {
            ("", None) => {
                self.shortcuts.clear();
                self.custom_shortcuts.clear();
                return Ok(());
            }
            (id, chord) => {
                let action =
                    crate::shortcut_map::action(id).ok_or_else(|| tr("shell-unknown-shortcut"))?;
                if let Some(chord) = chord.filter(|chord| *chord != action.default) {
                    choices.insert(id.to_owned(), chord.to_owned());
                } else {
                    choices.remove(id);
                }
            }
        }
        crate::shortcut_map::validate(
            &choices,
            &self.custom_shortcuts,
            &self.shortcut_keys(),
            Some(id),
        )?;
        self.shortcuts = choices;
        Ok(())
    }

    /// Adds, replaces or removes one custom shortcut if its assignment is valid.
    pub fn set_custom_shortcut(
        &mut self,
        id: &str,
        shortcut: Option<&crate::shortcut_map::CustomShortcut>,
    ) -> Result<(), String> {
        let mut custom = self.custom_shortcuts.clone();
        if let Some(shortcut) = shortcut {
            custom.insert(id.into(), shortcut.clone());
        } else {
            custom.remove(id);
        }
        crate::shortcut_map::validate(&self.shortcuts, &custom, &self.shortcut_keys(), Some(id))?;
        self.custom_shortcuts = custom;
        Ok(())
    }

    pub(crate) fn write_shortcuts(&self, value: &mut serde_json::Value) -> Result<(), String> {
        if value.get("compositor").is_none() {
            value["compositor"] = serde_json::json!({});
        }
        value["compositor"]["shortcuts"] = serde_json::to_value(&self.shortcuts)
            .map_err(|_| tr("shell-cannot-encode-shortcuts"))?;
        value["compositor"]["custom_shortcuts"] = serde_json::to_value(&self.custom_shortcuts)
            .map_err(|_| tr("shell-cannot-encode-shortcuts"))?;
        if let Some(search) = value
            .get_mut("quick_search")
            .and_then(serde_json::Value::as_object_mut)
        {
            search.remove("shortcut");
        }
        Ok(())
    }

    pub fn update_display_json(
        value: &mut serde_json::Value,
        change: &DisplayChange,
    ) -> Result<(), String> {
        let mut next = Self::from_json(value.get("compositor"))?;
        match change {
            DisplayChange::X11Sharp(on) => next.x11_sharp = *on,
            DisplayChange::ColorMode {
                output,
                mode: Some(mode),
            } => {
                next.color_modes.insert(output.clone(), mode.clone());
            }
            DisplayChange::ColorMode { output, mode: None } => {
                next.color_modes.remove(output);
            }
        }
        next.validate()?;
        if value.get("compositor").is_none() {
            value["compositor"] = serde_json::json!({});
        }
        value["compositor"]["x11_sharp"] = next.x11_sharp.into();
        value["compositor"]["color_modes"] = serde_json::to_value(&next.color_modes)
            .map_err(|_| tr("shell-cannot-encode-colour-modes"))?;
        Ok(())
    }
    pub fn update_terminal_json(
        value: &mut serde_json::Value,
        terminal: &str,
    ) -> Result<(), String> {
        let mut next = Self::from_json(value.get("compositor"))?;
        terminal.clone_into(&mut next.terminal);
        next.validate()?;
        if value.get("compositor").is_none() {
            value["compositor"] = serde_json::json!({});
        }
        value["compositor"]["terminal"] = next.terminal.into();
        Ok(())
    }
    pub fn update_layouts_json(
        value: &mut serde_json::Value,
        layouts: &[String],
    ) -> Result<(), String> {
        let mut next = Self::from_json(value.get("compositor"))?;
        next.set_layouts(layouts)?;
        if value.get("compositor").is_none() {
            value["compositor"] = serde_json::json!({});
        }
        value["compositor"]["keyboard_layouts"] = next.keyboard_layouts.into();
        Ok(())
    }
    pub fn update_json(
        value: &mut serde_json::Value,
        key: OptionKey,
        setting: i32,
    ) -> Result<(), String> {
        let mut next = Self::from_json(value.get("compositor"))?;
        next.set(key, setting)?;
        let serialized = serde_json::to_value(next)
            .map_err(|_| tr("shell-cannot-encode-compositor-preferences"))?;
        if value.get("compositor").is_none() {
            value["compositor"] = serde_json::json!({});
        }
        value["compositor"][key.key()] = serialized[key.key()].clone();
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperKind {
    /// An absent or legacy default resolves to [`DEFAULT_SCENE`].
    #[default]
    Default,
    Color,
    Image,
    Live,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperFit {
    #[default]
    Fill,
    Fit,
    Center,
    Stretch,
    Tile,
}
impl WallpaperFit {
    pub const ALL: [Self; 5] = [
        Self::Fill,
        Self::Fit,
        Self::Center,
        Self::Stretch,
        Self::Tile,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Fill => tr("shell-fill"),
            Self::Fit => tr("shell-fit"),
            Self::Center => tr("shell-center"),
            Self::Stretch => tr("shell-stretch"),
            Self::Tile => tr("shell-tile"),
        }
    }
}
/// Frame rate policy for live wallpapers, passed to enzwall as `--smooth`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperMotion {
    /// Smooth on mains power, Balanced on battery.
    #[default]
    Auto,
    Smooth,
    Balanced,
}
impl WallpaperMotion {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Smooth, Self::Balanced];
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => tr("shell-automatic"),
            Self::Smooth => tr("shell-smooth"),
            Self::Balanced => tr("shell-balanced"),
        }
    }
}
#[derive(Clone, Debug)]
pub enum WallpaperChange {
    Kind(WallpaperKind),
    Color(String),
    Solid(String),
    Image(String),
    Live(String),
    Motion(WallpaperMotion),
    PauseIdle(bool),
    HideClock(bool),
    HideDate(bool),
    Fit(WallpaperFit),
    Retry,
}
impl WallpaperChange {
    pub fn same_slot(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Color(_), Self::Color(_))
                | (Self::Fit(_), Self::Fit(_))
                | (Self::Retry, Self::Retry)
                | (Self::PauseIdle(_), Self::PauseIdle(_))
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wallpaper {
    pub kind: WallpaperKind,
    pub color: String,
    pub image: Option<String>,
    pub fit: WallpaperFit,
    pub revision: u64,
    /// Bundled enzwall scene id, used when `kind` is `Live`.
    pub scene: Option<String>,
    pub motion: WallpaperMotion,
    /// Live scenes sleep (dim and stop moving) after a while without input.
    pub pause_idle: bool,
    pub hide_clock: bool,
    pub hide_date: bool,
}
impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            kind: WallpaperKind::Default,
            color: "#172b40".into(),
            image: None,
            fit: WallpaperFit::Fill,
            revision: 0,
            scene: None,
            motion: WallpaperMotion::Auto,
            pause_idle: false,
            hide_clock: false,
            hide_date: false,
        }
    }
}
/// The live scene a new desktop starts with, presented as "Lumen".
pub const DEFAULT_SCENE: &str = "still";
pub fn valid_scene_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0] != b'-'
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}
/// Bundled imports that resolve to [`DEFAULT_SCENE`]. Keep in sync with `scripts/run-wallpaper`.
pub const RETIRED_IMPORTS: [&str; 6] = [
    "9ed29916d1038bb883bf9c8cf9ab91a16c740cef6eb17dfca71c4bee773b05c0",
    "4b73dce1f771f95d3e1bb1e1736031d08189e1a0fce0d096421f6c9780676aa7",
    "d9a6c63fed4d28d3fbba6d8ba59276cc1580075d2d3814e63f748af418c17597",
    "c27879c00cf0aafb6932a0c213c9dce94eae3e70e114b3900793d0c0b9fcafdf",
    "87280908db09b352aeee6bfeb9d6578ec3a8cefa3735d039914fc2f36105353f",
    "3ecdac8671eeb8e96bc212c6c70a1cc170b032581a5cdf3f11d1dbf23b8a4ae3",
];

/// The other theme's file of a bundled still that comes in a dark and a
/// light variant, such as `enzimos-drafting-dark.webp`.
#[must_use]
pub fn bundled_counterpart(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_prefix("enzimos-")?.strip_suffix(".webp")?;
    let other = if let Some(design) = stem.strip_suffix("-dark") {
        format!("enzimos-{design}-light.webp")
    } else {
        format!("enzimos-{}-dark.webp", stem.strip_suffix("-light")?)
    };
    let parent = path.parent()?;
    parent
        .ends_with("assets/wallpapers")
        .then(|| parent.join(other))
}

/// The picture a new profile starts with, under the desktop root; it follows
/// the light or dark appearance like any bundled still.
pub const FIRST_RUN_WALLPAPER: &str = "assets/wallpapers/enzimos-graphite-dark.webp";

/// The screen shapes a bundled still is also drawn for, as width over height.
/// The plain file is 16:9; the others are `aspects/<name>-<shape>.webp`.
pub const BUNDLED_SHAPES: [(&str, f32); 5] = [
    ("16x10", 16.0 / 10.0),
    ("3x2", 3.0 / 2.0),
    ("4x3", 4.0 / 3.0),
    ("21x9", 43.0 / 18.0),
    ("9x16", 9.0 / 16.0),
];

/// How far, as a log ratio, an output may be from a shape and still use it.
const SHAPE_TOLERANCE: f32 = 0.03;

/// The file to draw for the bundled still `path` on an output of
/// `width` by `height` pixels as it is presented (after rotation): the
/// variant made for that shape, so the mark stays in view. Pictures that
/// are not bundled, 16:9 outputs and unusual shapes keep `path`.
#[must_use]
pub fn bundled_for_shape(path: &std::path::Path, width: u32, height: u32) -> std::path::PathBuf {
    let fallback = path.to_path_buf();
    let Some(name) = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.starts_with("enzimos-"))
        .and_then(|name| name.strip_suffix(".webp"))
    else {
        return fallback;
    };
    let Some(parent) = path.parent().filter(|p| p.ends_with("assets/wallpapers")) else {
        return fallback;
    };
    if width == 0 || height == 0 {
        return fallback;
    }
    let aspect = width as f32 / height as f32;
    let distance = |ratio: f32| (aspect / ratio).ln().abs();
    let Some((shape, ratio)) = BUNDLED_SHAPES
        .into_iter()
        .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
    else {
        return fallback;
    };
    if distance(ratio) > SHAPE_TOLERANCE || distance(ratio) >= distance(16.0 / 9.0) {
        return fallback;
    }
    let variant = parent.join("aspects").join(format!("{name}-{shape}.webp"));
    if variant.is_file() { variant } else { fallback }
}

/// Whether a bundled still's file name names the light variant.
#[must_use]
pub fn bundled_light(path: &std::path::Path) -> bool {
    path.to_str()
        .is_some_and(|name| name.ends_with("-light.webp"))
}

impl Wallpaper {
    /// The wallpaper the desktop shows. A `default` preference, and a
    /// picture that is gone or that enzimOS no longer ships, follow the
    /// default live scene; renderers without that scene fall back to the
    /// bundled picture themselves. The saved value is never rewritten.
    #[must_use]
    pub fn resolved(&self) -> Self {
        let mut shown = self.clone();
        let removed = shown.kind == WallpaperKind::Image
            && shown.image.as_deref().is_some_and(|image| {
                let path = std::path::Path::new(image);
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| RETIRED_IMPORTS.contains(&stem))
                    || !path.is_file()
            });
        if shown.kind == WallpaperKind::Default || removed {
            shown.kind = WallpaperKind::Live;
            shown.scene = Some(DEFAULT_SCENE.into());
        }
        shown
    }
    /// A bundled still in its variant for the desktop's light or dark
    /// appearance; any other wallpaper unchanged. Apply after [`Self::resolved`].
    #[must_use]
    pub fn themed(&self, light: bool) -> Self {
        let mut shown = self.clone();
        if shown.kind == WallpaperKind::Image
            && let Some(image) = shown.image.as_deref().map(std::path::Path::new)
            && bundled_light(image) != light
            && let Some(other) = bundled_counterpart(image).filter(|other| other.is_file())
        {
            shown.image = Some(other.to_string_lossy().into_owned());
        }
        shown
    }
    pub fn apply(&mut self, change: WallpaperChange) -> Result<(), String> {
        let mut next = self.clone();
        match change {
            WallpaperChange::Kind(kind) => next.kind = kind,
            WallpaperChange::Color(color) => next.color = color,
            WallpaperChange::Solid(color) => {
                next.color = color;
                next.kind = WallpaperKind::Color;
            }
            WallpaperChange::Image(image) => {
                next.image = Some(image);
                next.kind = WallpaperKind::Image;
            }
            WallpaperChange::Live(scene) => {
                next.scene = Some(scene);
                next.kind = WallpaperKind::Live;
            }
            WallpaperChange::Motion(motion) => next.motion = motion,
            WallpaperChange::PauseIdle(pause) => next.pause_idle = pause,
            WallpaperChange::HideClock(hide) => next.hide_clock = hide,
            WallpaperChange::HideDate(hide) => next.hide_date = hide,
            WallpaperChange::Fit(fit) => next.fit = fit,
            WallpaperChange::Retry => {}
        }
        next.validate()?;
        next.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| tr("shell-wallpaper-revisions-exhausted"))?;
        *self = next;
        Ok(())
    }
    pub fn from_json(value: Option<&serde_json::Value>) -> Result<Self, String> {
        let result: Self = match value {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| tr("shell-invalid-wallpaper-preferences"))?,
            None => Self::default(),
        };
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.color.len() != 7
            || !self.color.starts_with('#')
            || !self
                .color
                .strip_prefix('#')
                .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(tr("shell-use-a-six-digit-color-such-as-172b40").into());
        }
        if self.image.as_ref().is_some_and(|path| {
            path.len() > 4096
                || path.chars().any(char::is_control)
                || !std::path::Path::new(path).is_absolute()
        }) {
            return Err(tr("shell-wallpaper-must-name-an-absolute-local-image-path").into());
        }
        if self.kind == WallpaperKind::Image && self.image.is_none() {
            return Err(tr("shell-choose-a-wallpaper-image-first").into());
        }
        if self
            .scene
            .as_deref()
            .is_some_and(|scene| !valid_scene_id(scene))
        {
            return Err(
                tr("shell-live-wallpaper-names-use-lowercase-letters-digits-and-dashes").into(),
            );
        }
        if self.kind == WallpaperKind::Live && self.scene.is_none() {
            return Err(tr("shell-choose-a-live-wallpaper-first").into());
        }
        Ok(())
    }
}

/// System-localed X11 keyboard configuration, shared with the greeter.
/// Which configured layouts would stop typing AltGr characters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AltGrLoss {
    /// Layout entries, such as `de` or `us(intl)`, that lose AltGr.
    pub lost: Vec<String>,
    /// Whether another configured layout keeps AltGr.
    pub kept: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemKeyboard {
    pub layout: String,
    pub model: String,
    pub variant: String,
    pub options: Vec<String>,
}

impl SystemKeyboard {
    /// The configured layouts whose AltGr Right Alt Compose replaces.
    ///
    /// XKB applies `compose:ralt` to the first layout group, so later layouts
    /// with their own Right Alt definition keep AltGr.
    pub fn right_alt_compose_altgr_loss(&self) -> AltGrLoss {
        let before = self.right_alt_altgr_groups(false);
        let after = self.right_alt_altgr_groups(true);
        let mut loss = AltGrLoss::default();
        for (index, (had, has)) in before.into_iter().zip(after).enumerate() {
            match (had, has) {
                (true, false) => loss.lost.push(self.layout_entry(index)),
                (true, true) => loss.kept = true,
                _ => {}
            }
        }
        loss
    }

    fn layout_entry(&self, index: usize) -> String {
        let layout = self.layout.split(',').nth(index).unwrap_or_default();
        match self.variant.split(',').nth(index).unwrap_or_default() {
            "" => layout.to_owned(),
            variant => format!("{layout}({variant})"),
        }
    }

    fn right_alt_altgr_groups(&self, compose: bool) -> Vec<bool> {
        use xkbcommon::xkb;

        let options = self
            .options
            .iter()
            .map(String::as_str)
            .filter(|option| *option != "compose:ralt")
            .chain(compose.then_some("compose:ralt"))
            .collect::<Vec<_>>()
            .join(",");
        let layouts = self.layout.split(',').count();
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let Some(keymap) = xkb::Keymap::new_from_names(
            &context,
            "evdev",
            self.model.as_str(),
            self.layout.as_str(),
            self.variant.as_str(),
            Some(options),
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        ) else {
            return vec![false; layouts];
        };
        let Some(right_alt) = keymap.key_by_name("RALT") else {
            return vec![false; layouts];
        };
        let altgr = xkb::Keysym::new(xkb::keysyms::KEY_ISO_Level3_Shift);
        let groups = keymap.num_layouts_for_key(right_alt).max(1);
        (0..layouts as u32)
            .map(|layout| {
                // A key with fewer groups than the keymap wraps to its first ones.
                let group = layout % groups;
                (0..keymap.num_levels_for_key(right_alt, group))
                    .any(|level| keymap.key_get_syms_by_level(right_alt, group, level).contains(&altgr))
            })
            .collect()
    }

    /// Whether both type the same, whatever the order of their options.
    pub fn same_as(&self, other: &Self) -> bool {
        let sorted = |options: &[String]| {
            let mut options = options.to_vec();
            options.sort();
            options
        };
        self.layout == other.layout
            && self.variant == other.variant
            && sorted(&self.options) == sorted(&other.options)
    }
}

pub fn system_keyboard() -> SystemKeyboard {
    parse_system_keyboard(
        &std::fs::read_to_string("/etc/X11/xorg.conf.d/00-keyboard.conf").unwrap_or_default(),
    )
}

fn xkb_option<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let quoted = format!("\"{name}\"");
    let line = text.lines().find(|l| {
        l.split_whitespace().next() == Some("Option")
            && l.split_whitespace().nth(1) == Some(quoted.as_str())
    })?;
    line.split('"').nth(3)
}

fn parse_system_keyboard(text: &str) -> SystemKeyboard {
    let layout = xkb_option(text, "XkbLayout").filter(|v| {
        !v.is_empty()
            && v.split(',').count() <= MAX_LAYOUTS
            && v.split(',').all(crate::system_settings::valid_layout)
    });
    let Some(layout) = layout else {
        return SystemKeyboard {
            layout: "us".into(),
            ..SystemKeyboard::default()
        };
    };
    let variant = xkb_option(text, "XkbVariant")
        .filter(|v| {
            v.len() <= 256
                && v.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_,-".contains(&b))
        })
        .unwrap_or_default();
    let model = xkb_option(text, "XkbModel")
        .filter(|m| m.len() <= 64 && m.bytes().all(valid_model_byte))
        .unwrap_or_default();
    let options = xkb_option(text, "XkbOptions")
        .unwrap_or_default()
        .split(',')
        .filter(|o| {
            !o.is_empty()
                && o.len() <= 64
                && o.contains(':')
                && o.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_:".contains(&b))
        })
        .take(16)
        .map(str::to_owned)
        .collect();
    SystemKeyboard {
        layout: layout.into(),
        model: model.into(),
        variant: variant.into(),
        options,
    }
}

fn valid_model_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b"_+-".contains(&b)
}

// Preserve system variants and XKB options unless Settings explicitly overrides them.
fn keyboard(
    preferences: &CompositorPreferences,
    system: &SystemKeyboard,
) -> (String, String, String) {
    let caps = CapsLock::from_value(preferences.caps_lock.into()).xkb_option();
    let compose = ComposeKey::from_value(preferences.compose_key.into()).xkb_option();
    let switch = LayoutSwitch::from_value(preferences.layout_switch.into()).xkb_option();
    let own_layouts = !preferences.keyboard_layouts.is_empty();
    let kept = system.options.iter().filter(|o| {
        !(o.starts_with("caps:") && !caps.is_empty())
            && !(o.starts_with("compose:") && !compose.is_empty())
            && !(o.starts_with("grp:") && (!switch.is_empty() || own_layouts))
    });
    let options: Vec<&str> = kept
        .map(String::as_str)
        .chain(
            [caps, compose, switch]
                .into_iter()
                .filter(|o| !o.is_empty()),
        )
        .collect();
    if own_layouts {
        let mut system_variants = system.variant.split(',');
        let variants: std::collections::HashMap<&str, &str> = system
            .layout
            .split(',')
            .map(|layout| (layout, system_variants.next().unwrap_or("")))
            .collect();
        let (layouts, chosen): (Vec<&str>, Vec<&str>) = preferences
            .layouts()
            .into_iter()
            .map(
                |entry| match crate::system_settings::split_layout_entry(entry) {
                    (layout, Some(variant)) => (layout, variant),
                    (layout, None) => (layout, variants.get(layout).copied().unwrap_or("")),
                },
            )
            .unzip();
        let variant = if chosen.iter().all(|v| v.is_empty()) {
            String::new()
        } else {
            chosen.join(",")
        };
        (layouts.join(","), variant, options.join(","))
    } else {
        (
            system.layout.clone(),
            system.variant.clone(),
            options.join(","),
        )
    }
}

/// Writes the sign-in screen's keyboard through systemd-localed, which asks
/// for administrator approval. A refused or cancelled approval returns an
/// empty error.
pub async fn set_sign_in_keyboard(keyboard: &SystemKeyboard) -> Result<(), String> {
    let failed = || String::from(tr("shell-sign-in-layouts-failed"));
    let SystemKeyboard {
        layout,
        model,
        variant,
        options,
    } = keyboard;
    let valid = !layout.is_empty()
        && model.len() <= 64
        && model.bytes().all(valid_model_byte)
        && layout.split(',').count() <= MAX_LAYOUTS
        && layout.split(',').all(crate::system_settings::valid_layout)
        && variant.split(',').all(|v| {
            v.is_empty() || crate::system_settings::valid_layout_entry(&format!("us({v})"))
        })
        && options.iter().all(|o| {
            o.len() <= 64
                && o.contains(':')
                && o.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_:".contains(&b))
        });
    if !valid {
        return Err(failed());
    }
    let connection = zbus::Connection::system().await.map_err(|_| failed())?;
    let body = (layout, model, variant, options.join(","), false, true);
    let call = connection.call_method(
        Some("org.freedesktop.locale1"),
        "/org/freedesktop/locale1",
        Some("org.freedesktop.locale1"),
        "SetX11Keyboard",
        &body,
    );
    // Long enough for someone to answer the approval dialog.
    match tokio::time::timeout(std::time::Duration::from_secs(300), call).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(zbus::Error::MethodError(name, _, _)))
            if name.as_str() == "org.freedesktop.DBus.Error.AccessDenied"
                || name.as_str().ends_with("InteractiveAuthorizationRequired") =>
        {
            Err(String::new())
        }
        _ => Err(failed()),
    }
}

impl CompositorPreferences {
    /// The XKB layouts, variants and options this account types with, as
    /// the sign-in screen would read them from the system configuration.
    pub fn sign_in_keyboard(&self) -> SystemKeyboard {
        self.keyboard_with_system(&system_keyboard())
    }

    /// Resolve this account's XKB settings against the system keyboard configuration.
    pub fn keyboard_with_system(&self, system: &SystemKeyboard) -> SystemKeyboard {
        let (layout, variant, options) = keyboard(self, system);
        SystemKeyboard {
            layout,
            model: system.model.clone(),
            variant,
            options: options
                .split(',')
                .filter(|o| !o.is_empty())
                .map(str::to_owned)
                .collect(),
        }
    }
}

impl crate::compositor::Compositor {
    /// What each output can show, and its colour preset now.
    pub async fn color_support(&self) -> Result<Vec<ColorSupport>, String> {
        let monitors: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "monitors", "all"]).await?)
                .map_err(|_| tr("shell-invalid-output-list"))?;
        Ok(color_support(&monitors))
    }
    pub async fn apply_desktop_preferences(
        &self,
        preferences: &CompositorPreferences,
    ) -> Result<(), String> {
        preferences.validate()?;
        self.desktop_output().await?;
        let p = preferences;
        let keyboard = keyboard(p, &system_keyboard());
        // A rebuilt keymap starts at its first layout; the user's choice survives below.
        let groups = self
            .request(&["-j", "devices"])
            .await
            .map(|devices| keyboard_groups(&devices))
            .unwrap_or_default();
        let command = format!(
            "{}\nreturn enzui_apply_desktop_preferences({},{},{},{},{},{},{},{},{},{{accel={},left_handed={},scroll={},tap={},dwt={},repeat_delay={},repeat_rate={},gestures={},zoom={},cursor={},sticky_keys={},slow_keys={},bounce_keys={},color_filter={},border_color={},border_custom={},border_active={},border_inactive={},terminal=\"{}\",x11_sharp={},kb_options=\"{}\",kb_layout=\"{}\",kb_variant=\"{}\"}})",
            include_str!("../../config/desktop-preferences.lua"),
            p.gaps_inner,
            p.gaps_outer,
            p.border_size,
            p.rounding(),
            p.animations,
            p.focus_pointer,
            p.natural_scroll,
            p.pointer_speed,
            p.animation_rate,
            p.pointer_acceleration,
            p.left_handed,
            p.scroll_speed,
            p.tap_to_click,
            p.disable_while_typing,
            p.repeat_delay,
            p.repeat_rate,
            p.gestures,
            p.zoom,
            p.cursor_size,
            p.sticky_keys,
            p.slow_keys,
            p.bounce_keys,
            p.color_filter,
            p.border_color,
            p.border_custom,
            p.border_opacity,
            p.border_inactive_opacity,
            terminal(p),
            p.x11_sharp,
            keyboard.2,
            keyboard.0,
            keyboard.1,
        );
        if self.request(&["eval", &command]).await?.trim() != "ok" {
            return Err(tr("shell-compositor-settings-were-rejected").into());
        }
        match self
            .request(&[
                "eval",
                &crate::shortcut_map::lua(&p.shortcuts, &p.custom_shortcuts),
            ])
            .await?
            .trim()
        {
            "ok" => {}
            "missing" => {
                return Err(
                    tr("shell-changed-shortcuts-need-the-current-desktop-configuration").into(),
                );
            }
            _ => {
                return Err(tr("shell-keyboard-shortcuts-were-rejected").into());
            }
        }
        let colors = color_lua(p, &self.color_support().await?);
        if !colors.is_empty()
            && self
                .request(&["eval", &format!("{colors}return \"ok\"")])
                .await?
                .trim()
                != "ok"
        {
            return Err(tr("shell-colour-modes-were-rejected").into());
        }
        // The pointer the compositor draws (and the cursor-shape pointers of
        // apps) changes size at once; new apps also get it in XCURSOR_SIZE.
        let size = p.cursor_size.to_string();
        if self.request(&["setcursor", &size]).await?.trim() != "ok" {
            return Err(tr("shell-pointer-size-was-not-applied").into());
        }
        let response = self.request(&["-j", "animations"]).await?;
        let value =
            serde_json::from_str(&response).map_err(|_| tr("shell-invalid-animation-readback"))?;
        if !animation_readback(&value, p.animation_rate) {
            return Err(tr("shell-animation-speed-was-not-applied").into());
        }
        if let Ok(devices) = self.request(&["-j", "devices"]).await {
            for (name, index) in restored_groups(&groups, &keyboard_groups(&devices)) {
                if self
                    .request(&["switchxkblayout", &name, &index.to_string()])
                    .await
                    .map_or(true, |reply| reply.trim() != "ok")
                {
                    eprintln!("enzui-shell: keyboard layout {index} was not restored on {name}");
                }
            }
        }
        Ok(())
    }
}

/// A keyboard's name, configured layout codes and active layout index.
#[derive(Debug, PartialEq, Eq)]
struct KeyboardGroup {
    name: String,
    layouts: Vec<String>,
    active: usize,
}

fn keyboard_groups(devices: &str) -> Vec<KeyboardGroup> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(devices) else {
        return Vec::new();
    };
    value["keyboards"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|keyboard| {
            let name = keyboard["name"].as_str()?;
            // switchxkblayout takes the device name as one space-separated word.
            if name.is_empty() || name.contains(char::is_whitespace) {
                return None;
            }
            Some(KeyboardGroup {
                name: name.to_owned(),
                layouts: keyboard["layout"]
                    .as_str()?
                    .split(',')
                    .map(str::to_owned)
                    .collect(),
                active: usize::try_from(keyboard["active_layout_index"].as_u64()?).ok()?,
            })
        })
        .collect()
}

/// The layout each keyboard should return to after preferences rebuilt its keymap:
/// the same position in an unchanged list, or the same layout in an edited one.
fn restored_groups(before: &[KeyboardGroup], after: &[KeyboardGroup]) -> Vec<(String, usize)> {
    after
        .iter()
        .filter_map(|now| {
            let then = before.iter().find(|then| then.name == now.name)?;
            let target = if then.layouts == now.layouts {
                then.active
            } else {
                let layout = then.layouts.get(then.active)?;
                now.layouts.iter().position(|l| l == layout)?
            };
            (target != now.active && target < now.layouts.len()).then(|| (now.name.clone(), target))
        })
        .collect()
}

/// The colour modes Settings offers beyond standard sRGB.
pub const COLOR_MODES: [&str; 2] = ["wide", "hdr"];

/// A display-wide preference the shell gives the compositor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayChange {
    X11Sharp(bool),
    /// `None` returns the output to standard sRGB.
    ColorMode {
        output: String,
        mode: Option<String>,
    },
}

#[must_use]
pub fn valid_output_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with("ENZREMOTE-")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// What one output can show, from `hyprctl -j monitors`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorSupport {
    pub name: String,
    /// The compositor's preset now (`srgb`, `wide`, `hdr`, …).
    pub mode: String,
    /// The display's EDID describes HDR, or BT.2020 primaries.
    pub hdr: bool,
    pub wide: bool,
}

#[must_use]
pub fn color_support(monitors: &serde_json::Value) -> Vec<ColorSupport> {
    monitors
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let name = m["name"]
                .as_str()
                .filter(|n| valid_output_name(n))?
                .to_owned();
            let details = &m["hardwareDetails"];
            Some(ColorSupport {
                name,
                mode: m["colorManagementPreset"]
                    .as_str()
                    .unwrap_or("srgb")
                    .chars()
                    .take(16)
                    .collect(),
                hdr: details["hdr"].as_bool().unwrap_or(false),
                wide: details["bt2020"].as_bool().unwrap_or(false),
            })
        })
        .take(8)
        .collect()
}

/// Lua that gives each output its wanted preset, for outputs whose preset
/// differs (a change reconfigures the output).
#[must_use]
pub fn color_lua(preferences: &CompositorPreferences, support: &[ColorSupport]) -> String {
    let mut lua = String::new();
    for output in support {
        let wanted = preferences
            .color_modes
            .get(&output.name)
            .map_or("srgb", String::as_str);
        // Only what the display reports it can show; anything else is sRGB.
        let wanted = match wanted {
            "hdr" if output.hdr => "hdr",
            "wide" if output.wide || output.hdr => "wide",
            _ => "srgb",
        };
        let current = if output.mode == "auto" {
            "srgb"
        } else {
            output.mode.as_str()
        };
        if current != wanted {
            let depth = if wanted == "srgb" { 8 } else { 10 };
            let _ = writeln!(
                lua,
                "hl.monitor({{output = \"{}\", cm = \"{wanted}\", bitdepth = {depth}}})",
                output.name
            );
        }
    }
    lua
}

/// A program name or absolute path the compositor's shell can run unquoted.
#[must_use]
pub fn valid_terminal(program: &str) -> bool {
    program.is_empty()
        || (program.len() <= 255
            && !program.starts_with('-')
            && program.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'/' | b'_' | b'+' | b'-')
            }))
}

fn terminal(preferences: &CompositorPreferences) -> String {
    if !preferences.terminal.is_empty() {
        return preferences.terminal.clone();
    }
    static INSTALLED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INSTALLED
        .get_or_init(|| {
            std::env::var("ENZUI_TERMINAL")
                .ok()
                .filter(|t| !t.is_empty() && valid_terminal(t))
                .unwrap_or_else(|| "foot".into())
        })
        .clone()
}

fn animation_readback(value: &serde_json::Value, rate: u16) -> bool {
    if !(25..=200).contains(&rate) {
        return false;
    }
    let Some(leaves) = value.get(0).and_then(serde_json::Value::as_array) else {
        return false;
    };
    ["global", "workspaces"].into_iter().all(|name| {
        let matches: Vec<_> = leaves.iter().filter(|leaf| leaf["name"] == name).collect();
        matches.len() == 1
            && matches[0]["speed"]
                .as_f64()
                .is_some_and(|speed| (speed - 300.0 / f64::from(rate)).abs() <= 0.011)
            && matches[0]["enabled"] == true
            && matches[0]["bezier"] == "desktop-ease"
            && (name != "workspaces" || matches[0]["style"] == "slide")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_alt_compose_replaces_german_altgr() {
        use xkbcommon::xkb;

        let character = |choice: ComposeKey| {
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let keymap = xkb::Keymap::new_from_names(
                &context,
                "evdev",
                "pc105",
                "de",
                "",
                Some(choice.xkb_option().to_owned()),
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
            .unwrap();
            let mut state = xkb::State::new(&keymap);
            let right_alt = keymap.key_by_name("RALT").unwrap();
            let q = keymap.key_by_name("AD01").unwrap();
            state.update_key(right_alt, xkb::KeyDirection::Down);
            state.key_get_utf8(q)
        };
        assert_eq!(character(ComposeKey::Default), "@");
        assert_eq!(character(ComposeKey::RightAlt), "q");
        assert_eq!(character(ComposeKey::Menu), "@");
    }

    #[test]
    fn keyboard_entries_carry_variants_and_compose() {
        let system = parse_system_keyboard(
            "Section \"InputClass\"\n  Option \"XkbLayout\" \"de\"\n  Option \"XkbVariant\" \"nodeadkeys\"\n  Option \"XkbModel\" \"pc105+inet\"\n  Option \"XkbOptions\" \"compose:menu,grp:win_space_toggle\"\nEndSection\n",
        );
        // localed rewrites the whole file, so the model must travel with the layouts.
        assert_eq!(system.model, "pc105+inet");
        let mut p = CompositorPreferences::default();
        p.set_layouts(&["us(intl)".into(), "de".into()]).unwrap();
        p.set(OptionKey::ComposeKey, 1).unwrap();
        let (layout, variant, options) = keyboard(&p, &system);
        assert_eq!(
            (layout.as_str(), variant.as_str()),
            ("us,de", "intl,nodeadkeys")
        );
        assert_eq!(options, "compose:ralt,grp:alt_shift_toggle");
        p.set(OptionKey::ComposeKey, 0).unwrap();
        assert_eq!(keyboard(&p, &system).2, "compose:menu,grp:alt_shift_toggle");
        // Entries reach a Lua string and localed, so only XKB names pass.
        for hostile in ["us(intl\")", "us(a,b)", "us()", "us(intl", "(intl)"] {
            assert!(p.set_layouts(&[hostile.into()]).is_err(), "{hostile}");
        }
        let rules = "! layout\n  us              English (US)\n\n! variant\n  intl            us: English (US, intl., with dead keys)\n";
        assert_eq!(
            crate::system_settings::xkb_layouts(rules),
            [
                ("us".to_owned(), "English (US)".to_owned()),
                (
                    "us(intl)".to_owned(),
                    "English (US, intl., with dead keys)".to_owned()
                ),
            ]
        );
        // The sign-in screen matches whatever order localed wrote the options in.
        let reordered = SystemKeyboard {
            options: system.options.iter().rev().cloned().collect(),
            ..system.clone()
        };
        assert!(reordered.same_as(&system));
        assert!(!SystemKeyboard::default().same_as(&system));
    }

    #[test]
    fn rebuilt_keymaps_return_to_the_chosen_layout() {
        let devices = |layout: &str, active: u64| {
            serde_json::json!({"keyboards":[
                {"name":"at-keyboard","layout":layout,"active_layout_index":active,"main":true},
                {"name":"with space","layout":"us,de","active_layout_index":1}
            ]})
            .to_string()
        };
        let before = keyboard_groups(&devices("us,de", 1));
        assert_eq!(before.len(), 1, "names with spaces cannot be addressed");
        // Same list, keymap rebuilt at its first layout: back to German.
        assert_eq!(
            restored_groups(&before, &keyboard_groups(&devices("us,de", 0))),
            vec![("at-keyboard".to_owned(), 1)]
        );
        // An unchanged keymap needs nothing.
        assert!(restored_groups(&before, &keyboard_groups(&devices("us,de", 1))).is_empty());
        // An edited list follows the active layout to its new position.
        assert_eq!(
            restored_groups(&before, &keyboard_groups(&devices("fr,de,us", 0))),
            vec![("at-keyboard".to_owned(), 1)]
        );
        // A removed layout leaves the compositor's choice alone.
        assert!(restored_groups(&before, &keyboard_groups(&devices("us,fr", 0))).is_empty());
    }

    #[test]
    fn bundled_stills_follow_the_screen_shape() {
        let root = tempfile::tempdir().unwrap();
        let bundled = root.path().join("assets/wallpapers");
        std::fs::create_dir_all(bundled.join("aspects")).unwrap();
        let still = bundled.join("enzimos-graphite-dark.webp");
        for name in [
            "enzimos-graphite-dark.webp",
            "aspects/enzimos-graphite-dark-3x2.webp",
            "aspects/enzimos-graphite-dark-16x10.webp",
            "aspects/enzimos-graphite-dark-9x16.webp",
        ] {
            std::fs::write(bundled.join(name), b"").unwrap();
        }
        let shown = |width, height| bundled_for_shape(&still, width, height);
        let variant =
            |shape: &str| bundled.join(format!("aspects/enzimos-graphite-dark-{shape}.webp"));
        assert_eq!(shown(2256, 1504), variant("3x2"));
        assert_eq!(shown(2880, 1920), variant("3x2"));
        assert_eq!(shown(1920, 1200), variant("16x10"));
        assert_eq!(shown(1080, 1920), variant("9x16"));
        assert_eq!(shown(1920, 1080), still);
        assert_eq!(shown(1366, 768), still);
        // A shape without a file, an unusual shape, and a user's picture keep the plain file.
        assert_eq!(shown(1600, 1200), still);
        assert_eq!(shown(1280, 1024), still);
        let own = root.path().join("Pictures/enzimos-graphite-dark.webp");
        assert_eq!(bundled_for_shape(&own, 2256, 1504), own);
    }

    #[test]
    fn desktop_preferences_behaviour() {
        {
            use crate::settings::{Change, Store};
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("settings.json");
            std::fs::write(
                &path,
                r##"{"wallpaper":{"future":42},"compositor":{"future":17}}"##,
            )
            .unwrap();
            let first = Store::at(path.clone()).unwrap();
            let peer = Store::at(path.clone()).unwrap();
            let _old = first.load().unwrap();
            peer.update(Change::Wallpaper(WallpaperChange::Fit(WallpaperFit::Fit)))
                .unwrap();
            let next = first
                .update(Change::Wallpaper(WallpaperChange::Color("#223344".into())))
                .unwrap();
            assert_eq!(next.wallpaper.fit, WallpaperFit::Fit);
            assert_eq!(next.wallpaper.revision, 2);
            peer.update(Change::Compositor(OptionKey::OuterGap, 40))
                .unwrap();
            let next = first
                .update(Change::Compositor(OptionKey::InnerGap, 8))
                .unwrap();
            assert_eq!(next.compositor.gaps_outer, 40);
            let json: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(json["wallpaper"]["future"], 42);
            assert_eq!(json["compositor"]["future"], 17);
        }
        {
            let mut p = CompositorPreferences::default();
            for key in OptionKey::ALL {
                let before = p.clone();
                let (min, max) = key.bounds();
                assert!(p.set(key, min - 1).is_err());
                assert_eq!(p, before);
                assert!(p.set(key, max + 1).is_err());
                assert_eq!(p, before);
                p.set(key, max).unwrap();
                assert_eq!(p.value(key), max);
            }
            assert!(
                CompositorPreferences::from_json(Some(&serde_json::json!({"animations":3})))
                    .is_err()
            );
        }
        {
            let mut p = Wallpaper {
                color: "red".into(),
                ..Wallpaper::default()
            };
            assert!(p.validate().is_err());
            p.color = "#aabbcc".into();
            p.kind = WallpaperKind::Image;
            assert!(p.validate().is_err());
            p.image = Some("https://example.invalid/a.png".into());
            assert!(p.validate().is_err());
            p.image = Some("/owned/picture.png".into());
            assert!(p.validate().is_ok());
        }
        // A saved or missing `default` shows the default live scene and keeps
        // the stored value, so the wallpaper worker's status still matches it.
        {
            for saved in [
                serde_json::json!({}),
                serde_json::json!({"kind":"default","scene":"tide"}),
            ] {
                let p = Wallpaper::from_json(Some(&saved)).unwrap();
                assert_eq!(p.kind, WallpaperKind::Default);
                let shown = p.resolved();
                assert_eq!(shown.kind, WallpaperKind::Live);
                assert_eq!(shown.scene.as_deref(), Some(DEFAULT_SCENE));
                assert!(shown.validate().is_ok());
            }
            let chosen =
                Wallpaper::from_json(Some(&serde_json::json!({"kind":"live","scene":"tide"})))
                    .unwrap();
            assert_eq!(chosen.resolved(), chosen);
        }
        {
            let directory = tempfile::tempdir().unwrap();
            let private = directory.path().join("wallpapers");
            let bundled = directory.path().join("assets/wallpapers");
            std::fs::create_dir_all(&private).unwrap();
            std::fs::create_dir_all(&bundled).unwrap();
            let picture = |path: &std::path::Path| Wallpaper {
                kind: WallpaperKind::Image,
                image: Some(path.to_string_lossy().into_owned()),
                ..Wallpaper::default()
            };
            let retired = private.join(format!("{}.png", RETIRED_IMPORTS[1]));
            let own = private.join(format!("{}.png", "a".repeat(64)));
            for path in [&retired, &own] {
                std::fs::write(path, b"png").unwrap();
            }
            for gone in [retired, private.join("missing.png")] {
                let shown = picture(&gone).resolved().themed(true);
                assert_eq!(shown.kind, WallpaperKind::Live);
                assert_eq!(shown.scene.as_deref(), Some(DEFAULT_SCENE));
                assert!(shown.validate().is_ok());
            }
            assert_eq!(picture(&own).resolved().themed(true), picture(&own));

            let dark = bundled.join("enzimos-drafting-dark.webp");
            let light = bundled.join("enzimos-drafting-light.webp");
            let single = bundled.join("enzimos-veil.webp");
            for path in [&dark, &light, &single] {
                std::fs::write(path, b"webp").unwrap();
            }
            assert_eq!(picture(&dark).resolved().themed(true), picture(&light));
            assert_eq!(picture(&dark).resolved().themed(false), picture(&dark));
            assert_eq!(picture(&light).resolved().themed(false), picture(&dark));
            assert_eq!(picture(&single).resolved().themed(true), picture(&single));
            // A user's file with a matching name outside the bundled folder
            // is never swapped.
            let lookalike = private.join("enzimos-drafting-dark.webp");
            std::fs::write(&lookalike, b"webp").unwrap();
            std::fs::write(private.join("enzimos-drafting-light.webp"), b"webp").unwrap();
            assert_eq!(
                picture(&lookalike).resolved().themed(true),
                picture(&lookalike)
            );
        }
        {
            let mut p = CompositorPreferences::default();
            let theme = enzui_theme::text_defaults::window_radius().round() as i32;
            assert_eq!(p.value(OptionKey::Rounding), theme);
            let saved: CompositorPreferences = serde_json::from_str("{}").unwrap();
            assert_eq!(saved.value(OptionKey::Rounding), theme);
            p.set(OptionKey::Rounding, 7).unwrap();
            assert_eq!(p.value(OptionKey::Rounding), 7);
        }
    }
}
