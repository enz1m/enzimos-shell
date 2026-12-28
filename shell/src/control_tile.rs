use crate::{
    control_layout::{Face, Shape},
    settings::{QuickAction, Settings},
    system_controls::SystemSnapshot,
};
use enzui_core::semantics::{Role, Semantics, Toggle};
use enzimos_shell::i18n::{has_own, tr, tr_own};
use enzimos_shell::tr;
use enzui_theme::EnzTheme;
use enzui_widgets::{
    focus_button::{FocusStatus, focus_button_maybe},
    icon::enz_icon,
    slider::enz_slider,
    text::enz_text,
};
use iced::{
    Color, Element, Length,
    widget::{column, container, row},
};

#[derive(Clone, Debug)]
pub struct Info {
    pub action: QuickAction,
    pub icon: &'static str,
    pub title: &'static str,
    pub detail: String,
    pub active: bool,
    pub toggle: Option<bool>,
    pub enabled: bool,
    pub primary_enabled: bool,
    pub disclosure: bool,
    /// Whether a click opens the tile's area rather than acting at once.
    pub opens: bool,
    /// Detail for the 3-wide size; empty uses `detail`.
    pub medium: String,
    /// Detail for the full-width size; empty uses `medium`.
    pub extra: String,
    /// `detail` is a name someone chose, which may lose its last words.
    pub named: bool,
    /// Shorter wordings of `detail` for a tile too small for it, longest first.
    pub brief: Vec<String>,
    /// What the tooltip says; empty uses the longest detail.
    pub tip: String,
    /// Optional accessible label overriding `title` on the live tile.
    pub aria_label: Option<&'static str>,
}
// The network's state for its tile: what needs attention first, then what the
// computer is connected to.
fn network_detail(network: &crate::system_controls::Network) -> String {
    use crate::network_connectivity::State;
    let connected = network.ethernet || network.wifi_connected;
    match network.connectivity {
        State::Portal if connected => return tr("shell-sign-in").into(),
        State::Limited if connected => return tr("shell-limited").into(),
        _ => {}
    }
    if let Some(name) = &network.hotspot {
        name.clone()
    } else if network.ethernet {
        tr("shell-ethernet-2").into()
    } else if network.wifi_connected {
        network
            .wifi_name
            .clone()
            .unwrap_or_else(|| tr("shell-connected").into())
    } else if network.connecting {
        tr("shell-connecting").into()
    } else if network.wifi_enabled == Some(false) {
        tr("shell-off").into()
    } else {
        tr("shell-not-connected").into()
    }
}

impl Info {
    pub fn read(
        action: QuickAction,
        settings: &Settings,
        system: &SystemSnapshot,
        tiled: bool,
        notifications_ready: bool,
        stay_awake: bool,
    ) -> Self {
        use QuickAction::*;
        let (icon, detail, toggle, enabled, disclosure) = match action {
            Network if system.network.service_unavailable => (
                "wifi-off",
                tr("shell-not-running").into(),
                None,
                true,
                true,
            ),
            Network if system.network.wifi_present => (
                if system.network.ethernet {
                    "ethernet-port"
                } else if system.network.wifi_enabled == Some(false) {
                    "wifi-off"
                } else {
                    "wifi"
                },
                network_detail(&system.network),
                system.network.wifi_enabled,
                system.network.wifi_enabled.is_some(),
                true,
            ),
            Network => (
                "ethernet-port",
                if system.network.ethernet_present {
                    network_detail(&system.network)
                } else {
                    tr("shell-no-network").into()
                },
                None,
                system.network.ethernet_present,
                true,
            ),
            Bluetooth if system.bluetooth_service_unavailable => (
                "bluetooth-off",
                tr("shell-not-running").into(),
                None,
                true,
                true,
            ),
            Bluetooth => (
                "bluetooth",
                match (system.bluetooth, system.bluetooth_devices.as_slice()) {
                    (Some(true), []) => tr("shell-on").into(),
                    (Some(true), [device]) => device.clone(),
                    (Some(true), devices) => {
                        enzimos_shell::i18n::count("amount-bluetooth-devices", devices.len())
                    }
                    (Some(false), _) => tr("shell-off").into(),
                    (None, _) => tr("shell-no-adapter").into(),
                },
                system.bluetooth,
                system.bluetooth.is_some(),
                true,
            ),
            Appearance => (
                // Keep the feature icon stable when toggled.
                "moon",
                if settings.light {
                    tr("shell-off")
                } else {
                    tr("shell-on")
                }
                .into(),
                Some(!settings.light),
                true,
                false,
            ),
            Tiling => (
                "panels-top-left",
                if tiled {
                    tr("shell-on")
                } else {
                    tr("shell-off")
                }
                .into(),
                Some(tiled),
                true,
                false,
            ),
            Volume => {
                let muted = system.audio.as_ref().is_none_or(|audio| audio.muted);
                (
                    if muted { "volume-x" } else { "volume-2" },
                    system.audio.as_ref().map_or_else(
                        || tr("shell-no-audio-output").into(),
                        |audio| {
                            if audio.muted {
                                tr("shell-muted").into()
                            } else {
                                format!("{}%", audio.percent)
                            }
                        },
                    ),
                    system.audio.as_ref().map(|audio| !audio.muted),
                    system.audio.is_some(),
                    true,
                )
            }
            Brightness => (
                "sun",
                system.brightness.as_ref().map_or_else(
                    || tr("shell-no-backlight").into(),
                    |value| format!("{}%", value.percent),
                ),
                None,
                system.brightness.is_some(),
                true,
            ),
            Dnd => (
                "bell-off",
                if settings.notifications.policy.dnd {
                    tr("shell-on")
                } else if settings.notifications.silence_game_mode
                    && system
                        .game_mode
                        .as_ref()
                        .is_some_and(crate::game_mode::Status::active)
                {
                    tr("shell-game-mode-manual-choice-is-off")
                } else {
                    tr("shell-off")
                }
                .into(),
                Some(
                    settings
                        .notifications
                        .effective_policy(
                            system
                                .game_mode
                                .as_ref()
                                .is_some_and(crate::game_mode::Status::active),
                        )
                        .dnd,
                ),
                notifications_ready,
                false,
            ),
            Screenshot => (
                "camera",
                if system.screenshot {
                    tr("shell-this-desktop")
                } else {
                    tr("shell-grim-is-not-installed")
                }
                .into(),
                None,
                system.screenshot,
                false,
            ),
            Phone => (
                "smartphone",
                system.phone.as_ref().map_or_else(
                    || {
                        tr(if crate::phone_link::available() {
                            "shell-off"
                        } else {
                            "shell-phone-not-installed"
                        })
                        .into()
                    },
                    |presence| {
                        if let Some(name) = &presence.name {
                            name.clone()
                        } else if presence.connected > 0 {
                            let connected = enzimos_shell::i18n::count(
                                "amount-phones-connected",
                                presence.connected,
                            );
                            match presence.battery {
                                Some(level) => format!("{connected} · {level}%"),
                                None => connected,
                            }
                        } else {
                            tr("shell-not-connected").to_owned()
                        }
                    },
                ),
                None,
                true,
                false,
            ),
            Dictation => (
                "mic",
                if system.dictation {
                    tr("shell-speak-to-type")
                } else {
                    tr("shell-not-installed")
                }
                .into(),
                None,
                system.dictation,
                false,
            ),
            Lock => (
                "lock-keyhole",
                if system.lock {
                    tr("shell-lock-desktop")
                } else {
                    tr("shell-the-enzui-lock-screen-is-not-installed")
                }
                .into(),
                None,
                system.lock,
                false,
            ),
            Power => (
                "power",
                if system.power {
                    tr("shell-power-options")
                } else {
                    tr("shell-not-available")
                }
                .into(),
                None,
                system.power,
                true,
            ),
            StayAwake => (
                "coffee",
                if stay_awake {
                    tr("shell-on")
                } else {
                    tr("shell-off")
                }
                .into(),
                Some(stay_awake),
                true,
                false,
            ),
            NightLight => {
                let night = &settings.night_light;
                (
                    "sunset",
                    if !night.enabled {
                        tr("shell-off").into()
                    } else if night.scheduled {
                        format!("{}–{}", clock(night.from), clock(night.to))
                    } else {
                        tr("shell-on").into()
                    },
                    Some(night.enabled),
                    true,
                    true,
                )
            }
            GameMode => {
                let mode = system.game_mode.as_ref();
                (
                    "gamepad-2",
                    mode.map_or_else(
                        || tr("shell-gamemode-service-unavailable").into(),
                        |mode| {
                            if mode.requested || mode.active() {
                                tr("shell-on")
                            } else {
                                tr("shell-off")
                            }
                            .into()
                        },
                    ),
                    Some(mode.is_some_and(super::game_mode::Status::active)),
                    system.system_writes,
                    false,
                )
            }
            PowerMode => match &system.power_mode {
                Some(mode) => (
                    mode.active.icon(),
                    mode.active.label().into(),
                    None,
                    system.system_writes,
                    true,
                ),
                None => (
                    "gauge",
                    tr("shell-power-modes-are-not-available").into(),
                    None,
                    false,
                    true,
                ),
            },
            Keyboard => {
                let layouts = settings.compositor.layouts();
                (
                    "keyboard",
                    layouts.first().map_or_else(
                        || tr("shell-default-layout").into(),
                        |code| code.to_uppercase(),
                    ),
                    None,
                    true,
                    true,
                )
            }
            Drives => match system.drives.as_deref() {
                None => (
                    "hard-drive",
                    tr("shell-disks-service-unavailable").into(),
                    None,
                    false,
                    true,
                ),
                Some([]) => ("hard-drive", tr("shell-no-drives").into(), None, true, true),
                Some([drive]) => ("usb", drive.label.clone(), None, true, true),
                Some(drives) => (
                    "usb",
                    tr!("shell-drives-2", "arg0" => format!("{:}", drives.len())),
                    None,
                    true,
                    true,
                ),
            },
        };
        let medium = match action {
            Network if system.network.service_unavailable => tr("shell-service-not-running").into(),
            Bluetooth if system.bluetooth_service_unavailable => {
                tr("shell-service-not-running").into()
            }
            StayAwake if stay_awake => tr("shell-screen-stays-on").into(),
            Phone => phone_with_battery(system),
            NightLight if settings.night_light.enabled && !settings.night_light.scheduled => {
                tr!("shell-on-k-2", "arg0" => format!("{:}", settings.night_light.temperature))
            }
            _ => String::new(),
        };
        let extra = match action {
            Network if system.network.service_unavailable => {
                tr("shell-network-service-not-running").into()
            }
            Bluetooth if system.bluetooth_service_unavailable => {
                tr("shell-bluetooth-service-not-running").into()
            }
            StayAwake if stay_awake => tr("shell-screen-stays-on").into(),
            NightLight => night_light_extra(settings.night_light),
            GameMode => match &system.game_mode {
                Some(mode) if mode.requested => tr("shell-desktop-request-click-to-release").into(),
                Some(mode) if mode.active() => {
                    enzimos_shell::i18n::count("amount-game-clients", mode.clients)
                }
                Some(_) => tr("shell-off-click-to-request").into(),
                None => String::new(),
            },
            PowerMode => system
                .power_mode
                .as_ref()
                .map(|mode| mode.active.description().to_owned())
                .unwrap_or_default(),
            Drives => match system.drives.as_deref() {
                Some(drives) if drives.len() > 1 => drives
                    .iter()
                    .map(|drive| drive.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                Some([drive]) => match &drive.mount {
                    Some(mount) => format!("{} · {}", drive.label, mount.display()),
                    None if drive.ejecting => tr("shell-drive-do-not-unplug-yet").into(),
                    None => {
                        tr!("shell-not-mounted-2", "arg0" => drive.label.clone())
                    }
                },
                _ => String::new(),
            },
            _ => String::new(),
        };
        let named = match action {
            Network => [&system.network.hotspot, &system.network.wifi_name]
                .into_iter()
                .any(|name| name.as_ref() == Some(&detail)),
            Bluetooth => system.bluetooth == Some(true) && system.bluetooth_devices.len() == 1,
            Phone => system
                .phone
                .as_ref()
                .is_some_and(|phone| phone.name.is_some()),
            Drives => system
                .drives
                .as_ref()
                .is_some_and(|drives| drives.len() == 1),
            _ => false,
        };
        let brief = match action {
            NightLight => night_light_brief(settings.night_light),
            Phone if !named => system
                .phone
                .as_ref()
                .filter(|phone| phone.connected > 0 && has_own("amount-phones"))
                .map(|phone| enzimos_shell::i18n::count("amount-phones", phone.connected))
                .into_iter()
                .collect(),
            _ => Vec::new(),
        };
        Self {
            action,
            icon,
            title: action.label(),
            detail,
            named,
            brief,
            active: toggle == Some(true)
                || (action == Network && !system.network.wifi_present && system.network.ethernet)
                || (action == Phone
                    && system
                        .phone
                        .as_ref()
                        .is_some_and(|phone| phone.connected > 0)),
            toggle,
            enabled,
            primary_enabled: true,
            disclosure,
            opens: false,
            medium,
            extra,
            tip: if action == Bluetooth && system.bluetooth == Some(true) {
                system.bluetooth_devices.join(", ")
            } else {
                String::new()
            },
            aria_label: (action == StayAwake)
                .then(|| tr("shell-stay-awake-accessible-label")),
        }
    }

    /// The detail a tile of `shape` shows.
    #[must_use]
    pub fn detail_for(&self, shape: Shape) -> &str {
        let medium = if self.medium.is_empty() {
            &self.detail
        } else {
            &self.medium
        };
        match shape {
            Shape::Wide if !self.extra.is_empty() => &self.extra,
            Shape::Wide | Shape::Triple => medium,
            Shape::Compact | Shape::Pill => &self.detail,
        }
    }

    /// The control's name and everything its details say, for the tooltip.
    fn tooltip(&self) -> String {
        let detail = [&self.tip, &self.extra, &self.medium, &self.detail]
            .into_iter()
            .find(|text| !text.is_empty());
        match detail {
            // The description of a power mode leaves out its name.
            Some(detail) if self.action == QuickAction::PowerMode && *detail != self.detail => {
                format!("{} · {} · {detail}", self.title, self.detail)
            }
            Some(detail) => format!("{} · {detail}", self.title),
            None => self.title.to_owned(),
        }
    }

    /// The title for a space: the full one, or the short one where only that `fits`.
    fn title_within(&self, fits: impl Fn(&str) -> bool) -> &'static str {
        if fits(self.title) {
            return self.title;
        }
        self.action
            .short_label()
            .filter(|short| fits(short))
            .unwrap_or(self.title)
    }

    /// The state for a space: the longest wording that `fits`. A name keeps
    /// whole words; a state keeps its meaning. Without either, the full detail.
    fn detail_within(&self, shape: Shape, fits: impl Fn(&str) -> bool) -> String {
        let full = self.detail_for(shape);
        if fits(full) {
            return full.to_owned();
        }
        if fits(&self.detail) {
            return self.detail.clone();
        }
        if self.named {
            return whole_words(&self.detail, fits).unwrap_or_else(|| self.detail.clone());
        }
        self.brief
            .iter()
            .map(String::as_str)
            .chain(short_state(&self.detail))
            .find(|text| fits(text))
            .unwrap_or(&self.detail)
            .to_owned()
    }
}

/// As many whole words of `name` as `fits`, without a loose sign, an open
/// bracket or a possessive ending; `None` when not even the first word fits.
fn whole_words(name: &str, fits: impl Fn(&str) -> bool) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    (1..=words.len()).rev().find_map(|count| {
        let mut text = words[..count].join(" ");
        for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
            if let Some((before, after)) = text.rsplit_once(open)
                && !after.contains(close)
            {
                text.truncate(before.len());
            }
        }
        if count < words.len() {
            let end = text.trim_end_matches(|c: char| {
                !c.is_alphanumeric() && !matches!(c, ')' | ']' | '}' | '!' | '?' | '.' | '+')
            });
            let end = end
                .strip_suffix("'s")
                .or_else(|| end.strip_suffix("’s"))
                .unwrap_or(end);
            text.truncate(end.len());
        }
        (!text.is_empty() && fits(&text)).then_some(text)
    })
}

/// A shorter wording of a state that means the same, where the language has one.
fn short_state(state: &str) -> Option<&'static str> {
    [
        ("shell-not-connected", "shell-offline-short"),
        ("shell-no-network", "shell-offline-short"),
        ("shell-not-running", "shell-stopped-short"),
        ("shell-no-adapter", "shell-none-short"),
        ("shell-no-drives", "shell-none-short"),
        ("shell-connecting", "shell-connecting-short"),
        ("shell-power-saver", "shell-power-saver-short"),
        ("shell-performance", "shell-performance-short"),
        ("shell-game-mode-manual-choice-is-off", "shell-on"),
        ("shell-dictation-ready", "shell-ready-short"),
        ("shell-speak-to-type", "shell-ready-short"),
        ("shell-this-desktop", "shell-ready-short"),
        ("shell-lock-desktop", "shell-ready-short"),
        ("shell-power-options", "shell-options-short"),
        ("shell-default-layout", "shell-default-short"),
    ]
    .into_iter()
    .find(|(full, _)| tr(full) == state)
    .and_then(|(_, short)| tr_own(short))
}

fn night_light_brief(night: crate::night_light::Preferences) -> Vec<String> {
    if !night.enabled || !night.scheduled {
        return Vec::new();
    }
    let time = if night.active_at(crate::night_light::local_minutes()) {
        has_own("shell-until-time").then(|| tr!("shell-until-time", "arg0" => clock(night.to)))
    } else {
        has_own("shell-at-time").then(|| tr!("shell-at-time", "arg0" => clock(night.from)))
    };
    time.into_iter()
        .chain([tr("shell-on").to_owned()])
        .collect()
}

fn phone_with_battery(system: &SystemSnapshot) -> String {
    system
        .phone
        .as_ref()
        .and_then(|phone| Some(format!("{} · {}%", phone.name.as_ref()?, phone.battery?)))
        .unwrap_or_default()
}

/// A tile icon's size, and the width of the button that opens its details.
const ICON: f32 = 18.0;
const DISCLOSURE: f32 = 28.0;

fn clock(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

fn night_light_extra(night: crate::night_light::Preferences) -> String {
    if !night.enabled {
        return if night.scheduled {
            tr!("shell-off-scheduled", "arg0" => clock(night.from), "arg1" => clock(night.to))
        } else {
            tr("shell-off").into()
        };
    }
    if !night.scheduled {
        return tr!("shell-on-k-2", "arg0" => format!("{:}", night.temperature));
    }
    if night.active_at(crate::night_light::local_minutes()) {
        tr!("shell-on-k-until", "arg0" => format!("{:}", night.temperature), "arg1" => clock(night.to))
    } else {
        tr!("shell-waiting-from", "arg0" => clock(night.from))
    }
}

pub fn inline_value(shape: Shape) -> bool {
    matches!(shape, Shape::Triple | Shape::Wide)
}

pub fn detail_height(action: QuickAction) -> f32 {
    match action {
        QuickAction::Bluetooth | QuickAction::Network => 228.0,
        // The most the sound details grow to; see `audio_detail_height`.
        QuickAction::Volume => 360.0,
        QuickAction::NightLight => 150.0,
        QuickAction::PowerMode => 186.0,
        QuickAction::Keyboard => 196.0,
        QuickAction::Drives => 196.0,
        _ => 136.0,
    }
}

/// The height the title and switch add above an opened area's content.
pub const DETAIL_HEADER: f32 = 28.0;

/// The most an opened area takes below its tile, its title included.
pub fn open_height(action: QuickAction) -> f32 {
    match action {
        // These leave room for the title already.
        QuickAction::Volume | QuickAction::Brightness => detail_height(action),
        _ => detail_height(action) + DETAIL_HEADER,
    }
}

pub fn detail_preview<'a, Message: Clone + 'a>(
    action: QuickAction,
    theme: EnzTheme,
) -> Element<'a, Message> {
    let p = theme.palette;
    let sample = |name: &'static str, icon: &'static str| -> Element<'a, Message> {
        row![
            enz_icon(icon).size(18.0).into_element(),
            enz_text(name)
                .size_px(enzui_theme::text_scale::effective().apply_px(13.0))
                .single_line_elided()
                .width(Length::Fill)
                .into_element(),
            enz_text(enzimos_shell::i18n::tr("shell-example"))
                .size_px(enzui_theme::text_scale::effective().apply_px(11.0))
                .muted_on(p.surface_alt)
                .into_element()
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center)
        .height(34)
        .into()
    };
    let details: Element<'a, Message> = match action {
        QuickAction::Bluetooth => column![
            sample(tr("shell-example-headphones"), "headphones"),
            sample(tr("shell-example-keyboard"), "keyboard"),
            sample(tr("shell-example-speaker"), "speaker")
        ]
        .spacing(6)
        .into(),
        QuickAction::Network => column![sample(tr("shell-example-network"), "wifi")].into(),
        _ => enz_text(match action {
            QuickAction::Volume => tr("shell-expanded-volume-slider-and-mute-control"),
            QuickAction::Brightness => tr("shell-expanded-brightness-slider"),
            QuickAction::Power => tr("shell-restart-and-power-off-require-confirmation"),
            QuickAction::NightLight => tr("shell-colour-temperature-and-schedule"),
            QuickAction::PowerMode => tr("shell-power-saver-balanced-and-performance"),
            QuickAction::Keyboard => tr("shell-keyboard-layouts-and-the-input-method"),
            QuickAction::Drives => tr("shell-removable-drives-with-open-and-eject"),
            _ => tr("shell-expanded-control-preview"),
        })
        .into_element(),
    };
    container(
        column![
            enz_text(
                if matches!(action, QuickAction::Network | QuickAction::Bluetooth) {
                    tr("shell-design-examples-only-device-connections-are-not-available-in-this-preview")
                } else {
                    tr("shell-layout-preview-only-use-control-center-to-adjust-the-live-control")
                }
            )
            .size_px(enzui_theme::text_scale::effective().apply_px(12.0))
            .muted_on(p.surface_alt)
            .into_element(),
            details,
        ]
        .spacing(10),
    )
    .padding(14)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

pub struct ValueControl<'a, Message> {
    pub value: u8,
    pub minimum: u8,
    pub change: Box<dyn Fn(f32) -> Message + 'a>,
}

fn blend(a: Color, b: Color, amount: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: a.a + (b.a - a.a) * amount,
    }
}

/// A labelled action tile in the Control Center's tile language: a rounded
/// surface with the icon above its label. Used by the power menu.
pub fn action_tile<'a, Message: Clone + 'a>(
    icon: &'static str,
    label: &'static str,
    message: Message,
    id: &str,
    theme: &EnzTheme,
    enabled: bool,
    font: f32,
) -> Element<'a, Message> {
    let p = &theme.palette;
    let ink = if enabled {
        p.text
    } else {
        Color { a: 0.45, ..p.text }
    };
    let content = column![
        enz_icon(icon).size(22.0).tint(ink).into_element(),
        enz_text(label)
            .announce(false)
            .size_px((font - 1.0).max(10.0))
            .weight_rung(enzui_theme::WeightRung::Medium)
            .color(ink)
            .no_wrap()
            .into_element(),
    ]
    .spacing(8)
    .align_x(iced::Alignment::Center);
    button(
        content.into(),
        message,
        Semantics::new(Role::Button).label(label),
        id.to_owned(),
        theme,
        false,
        enabled,
        16.0.into(),
        iced::Padding::from([8.0, 8.0]),
        false,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "The view composes independent state and actions supplied by its caller."
)]
fn button<'a, Message: Clone + 'a>(
    content: Element<'a, Message>,
    message: Message,
    semantics: Semantics,
    id: String,
    theme: &EnzTheme,
    active: bool,
    enabled: bool,
    radius: iced::border::Radius,
    padding: iced::Padding,
    focusable: bool,
) -> Element<'a, Message> {
    let p = theme.palette.clone();
    let bg = tile_background(theme, active);
    let ink = if enabled { p.text } else { p.text_muted_on(bg) };
    focus_button_maybe(content, enabled.then_some(message))
        .focusable_without_activation(focusable)
        .id(id.into())
        .semantics(semantics)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(padding)
        .clip(true)
        .content_align_x(iced::Alignment::Center)
        .content_align_y(iced::Alignment::Center)
        .style_focus(move |_, status| iced::widget::button::Style {
            background: Some(
                match status {
                    FocusStatus::Hovered => blend(bg, ink, 0.07),
                    FocusStatus::Pressed => blend(bg, ink, 0.12),
                    _ => bg,
                }
                .into(),
            ),
            text_color: ink,
            border: iced::Border {
                color: if active { ink } else { p.accent },
                width: if status == FocusStatus::Focused {
                    2.0
                } else {
                    0.0
                },
                radius,
            },
            ..Default::default()
        })
        .into()
}

fn disclosure_button<'a, Message: Clone + 'a>(
    info: &Info,
    theme: &EnzTheme,
    message: Message,
    radius: f32,
    expanded: bool,
) -> Element<'a, Message> {
    let p = theme.palette.clone();
    let bg = tile_background(theme, info.active);
    let ink = if info.active {
        tile_ink(&p, bg)
    } else {
        p.text
    };
    let muted = if info.active {
        blend(ink, bg, 0.15)
    } else {
        p.text_muted_on(bg)
    };
    let focus = if info.active { ink } else { p.accent };
    let status = std::rc::Rc::new(std::cell::Cell::new(FocusStatus::Active));
    let glyph = enz_icon(if expanded {
        "chevron-up"
    } else {
        "chevron-down"
    })
    .size(16.0)
    .tint_with_status(std::rc::Rc::clone(&status), move |_, status| {
        if status == FocusStatus::Active {
            muted
        } else {
            ink
        }
    })
    .into_element();
    focus_button_maybe(glyph, info.enabled.then_some(message))
        .id(format!("control-{}-details", info.action.key()).into())
        .semantics(
            Semantics::new(Role::Button)
                .label(tr!("shell-details-2", "arg0" => (if expanded { tr("shell-hide") } else { tr("shell-show") }).to_owned(), "arg1" => info.title.to_owned()))
                .expanded(expanded),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(0)
        .content_align_x(iced::Alignment::Center)
        .content_align_y(iced::Alignment::Center)
        .style_focus(move |_, current| {
            status.set(current);
            iced::widget::button::Style {
                background: Some(bg.into()),
                text_color: ink,
                border: iced::Border {
                    color: focus,
                    width: if current == FocusStatus::Focused {
                        2.0
                    } else {
                        0.0
                    },
                    radius: iced::border::Radius {
                        top_left: 0.0,
                        bottom_left: 0.0,
                        top_right: radius,
                        bottom_right: radius,
                    },
                },
                ..Default::default()
            }
        })
        .into()
}

pub fn has_disclosure(shape: Shape) -> bool {
    matches!(shape, Shape::Triple | Shape::Wide)
}

#[allow(
    clippy::too_many_arguments,
    reason = "The view composes independent state and actions supplied by its caller."
)]
pub fn view<'a, Message: Clone + 'a>(
    info: Info,
    shape: Shape,
    theme: EnzTheme,
    primary: Message,
    disclosure: Option<Message>,
    value: Option<ValueControl<'a, Message>>,
    preview: bool,
    width: f32,
    height: f32,
    font: f32,
    expanded: bool,
    window_margins: iced::Padding,
) -> Element<'a, Message> {
    if info.action == QuickAction::Volume {
        return volume_row(
            info, theme, primary, disclosure, value, preview, expanded, height,
        );
    }
    let row_height = crate::control_layout::row_height(font);
    // A row is taller than the grid's only while it stacks its tiles.
    let face = match Face::of(width, row_height) {
        Face::Narrow | Face::Stacked if height <= row_height + 1.0 => Face::Beside,
        face => face,
    };
    let compact = face == Face::Icon;
    let radius = row_height / 2.0;
    let disclosure = disclosure.filter(|_| has_disclosure(shape) && !compact);
    let p = theme.palette.clone();
    let bg = tile_background(&theme, info.active);
    // An inactive tile inherits the panel surface and ink.
    let ink = if info.active {
        tile_ink(&p, bg)
    } else {
        p.text
    };
    let switches = !preview && !info.opens;
    let mut semantics = Semantics::new(if switches && info.toggle.is_some() {
        Role::Switch
    } else {
        Role::Button
    })
    .label(if preview {
        tr!("shell-select-layout", "arg0" => info.title.to_owned())
    } else {
        info.aria_label.unwrap_or(info.title).to_owned()
    })
    .description(info.detail_for(shape).to_owned());
    if switches && let Some(active) = info.toggle {
        semantics = semantics.toggled(if active { Toggle::True } else { Toggle::False });
    }
    if !preview && info.opens {
        semantics = semantics.expanded(expanded);
    }
    let enabled = preview || (info.enabled && info.primary_enabled);
    if inline_value(shape)
        && width >= row_height * 1.8
        && disclosure.is_none()
        && let Some(value) = value
    {
        let icon = enzui_widgets::enz_toolbar_icon(info.icon, primary)
            .aria_label(info.title)
            .tooltip("")
            .id(format!("control-{}-primary", info.action.key()).into())
            .enabled(enabled)
            .into_element();
        let level = pill_level(
            value,
            info.title,
            format!("control-{}-value", info.action.key()),
            enabled,
            false,
            &p,
        );
        return value_row(icon, level, None, &p, height);
    }
    // Tight tiles give up their gaps before any text is cut off.
    let (gap, padding) = match face {
        Face::Icon => (0.0, iced::Padding::from([5.0, 0.0])),
        Face::Narrow => (0.0, iced::Padding::from([9.0, 10.0]).right(5.0)),
        Face::Stacked => (0.0, iced::Padding::from([9.0, 11.0]).right(7.0)),
        Face::Beside if width < row_height * 2.5 => {
            (5.0, iced::Padding::from([5.0, 7.0]).right(4.0))
        }
        Face::Beside if width < row_height * 3.0 => {
            (7.0, iced::Padding::from([5.0, 11.0]).right(6.0))
        }
        Face::Beside => (10.0, iced::Padding::from([5.0, 12.0])),
    };
    let mut cut_off = false;
    let icon = enz_icon(info.icon).size(ICON).tint(ink).into_element();
    let content: Element<'a, Message> = if compact {
        icon
    } else {
        let available = width
            - padding.left
            - padding.right
            - disclosure.as_ref().map_or(0.0, |_| DISCLOSURE)
            - f32::from(face == Face::Beside) * (ICON + gap);
        // Drawn text can round up to a pixel wider than its measure.
        let fits = |text: &str, size: f32, weight, lines| {
            wraps_within(text, lines, available - 1.0, |text| {
                enzui_widgets::text_measure::enz_text_measure_width(
                    text,
                    enzui_widgets::text_measure::MeasureTypography::default()
                        .pin_size_px(size)
                        .weight(weight),
                )
            })
        };
        // A narrow tile has three lines for both: a state on one line leaves
        // the name two. Single words have nowhere to wrap.
        let wraps = |text: &str| face == Face::Narrow && text.contains(' ');
        let full = info.detail_for(shape);
        let state_lines = if full.chars().count() > 10 && wraps(full) {
            2
        } else {
            1
        };
        let detail = info.detail_within(shape, |text| {
            fits(text, font - 1.5, iced::font::Weight::Normal, state_lines)
        });
        let title_lines = if state_lines == 1 && wraps(info.title) {
            2
        } else {
            1
        };
        let title_fits =
            |text: &str| fits(text, font - 0.5, iced::font::Weight::Semibold, title_lines);
        let title = info.title_within(title_fits);
        cut_off = title != info.title
            || !title_fits(title)
            || detail != full
            || !fits(&detail, font - 1.5, iced::font::Weight::Normal, state_lines);
        let lines = |text: enzui_widgets::text::EnzText, lines| {
            if lines == 2 {
                text.lines(2)
            } else {
                text.single_line_elided()
            }
        };
        let name = lines(
            enz_text(title)
                .size_px(font - 0.5)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .color(ink),
            title_lines,
        );
        let state = lines(
            enz_text(detail).size_px(font - 1.5).color(if info.active {
                ink
            } else {
                p.text_muted_on(bg)
            }),
            state_lines,
        );
        let text = column![name.into_element(), state.into_element()].width(Length::Fill);
        if face == Face::Beside {
            row![icon, text]
                .spacing(gap)
                .align_y(iced::Alignment::Center)
                .into()
        } else {
            column![icon, iced::widget::space().height(Length::Fill), text].into()
        }
    };
    let main = button(
        content,
        primary,
        semantics,
        format!("control-{}-primary", info.action.key()),
        &theme,
        info.active,
        enabled,
        if disclosure.is_some() {
            iced::border::Radius {
                top_left: radius,
                bottom_left: radius,
                top_right: 0.0,
                bottom_right: 0.0,
            }
        } else {
            radius.into()
        },
        padding,
        // Keeps details without a chevron reachable from the keyboard while the toggle is unavailable.
        !preview && info.enabled && info.disclosure && disclosure.is_none(),
    );
    let main = if compact || cut_off || (!info.tip.is_empty() && info.tip != info.detail) {
        explained(main, info.tooltip(), window_margins)
    } else {
        main
    };
    if let Some(disclosure) = disclosure {
        let arrow = disclosure_button(&info, &theme, disclosure, radius, expanded);
        enzui_widgets::rounded_clip::rounded_clip(
            container(
                row![
                    container(main).width(Length::Fill),
                    container(arrow).width(DISCLOSURE).height(Length::Fill)
                ]
                .spacing(0),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(bg.into()),
                border: iced::Border {
                    radius: radius.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            radius,
        )
        .into()
    } else {
        main
    }
}

/// Whether `text` wraps between words into `lines` lines of `width`.
fn wraps_within(text: &str, lines: usize, width: f32, measure: impl Fn(&str) -> f32) -> bool {
    if lines == 1 {
        return measure(text) <= width;
    }
    let mut used = 1;
    let mut line = String::new();
    for word in text.split_whitespace() {
        let longer = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if measure(&longer) <= width {
            line = longer;
        } else if line.is_empty() || measure(word) > width {
            return false;
        } else {
            used += 1;
            word.clone_into(&mut line);
        }
    }
    used <= lines
}

/// `tile` with a tooltip that stays inside the window's `margins`.
fn explained<'a, Message: 'a>(
    tile: Element<'a, Message>,
    tip: String,
    margins: iced::Padding,
) -> Element<'a, Message> {
    enzui_widgets::tooltip::FadeTooltip::new(tile, tip, iced::widget::tooltip::Position::Bottom)
        .delay(enzui_widgets::tooltip::default_tooltip_delay())
        .insets(margins)
        .into()
}

/// The volume pill: the framework's soft groove with no outline, the accent
/// fill and a borderless white knob.
pub fn pill_slider(p: &enzui_theme::Palette) -> enzui_widgets::slider::SliderTokens {
    let mut tokens = enzui_widgets::slider::SliderTokens::from_palette(p);
    tokens.track_border_width = Some(0.0);
    tokens.thumb = iced::Color::WHITE;
    tokens.thumb_dragging = iced::Color::WHITE;
    tokens.thumb_border_width = Some(0.0);
    tokens.thumb_shadow = iced::Color {
        a: 0.25,
        ..iced::Color::BLACK
    };
    tokens.thumb_shadow_offset = iced::Vector::new(0.0, 1.0);
    tokens.thumb_shadow_blur = 4.0;
    tokens
}

#[allow(
    clippy::too_many_arguments,
    reason = "The view composes independent state and actions supplied by its caller."
)]
fn volume_row<'a, Message: Clone + 'a>(
    info: Info,
    theme: EnzTheme,
    primary: Message,
    disclosure: Option<Message>,
    value: Option<ValueControl<'a, Message>>,
    preview: bool,
    expanded: bool,
    height: f32,
) -> Element<'a, Message> {
    let enabled = info.enabled && info.primary_enabled && !preview;
    let p = theme.palette;
    let muted = info.toggle != Some(true);
    let action = if muted {
        tr("shell-unmute-output")
    } else {
        tr("shell-mute-output")
    };
    let mute = enzui_widgets::enz_toolbar_icon(info.icon, primary)
        .aria_label(action)
        .tooltip("")
        .id("control-volume-primary".into())
        .enabled(enabled)
        .into_element();
    let level: Element<'a, Message> = if let Some(value) = value {
        pill_level(
            value,
            tr("shell-output-volume"),
            "control-volume-value".to_owned(),
            enabled,
            muted,
            &p,
        )
    } else {
        enz_text(tr("shell-no-audio-output"))
            .single_line_elided()
            .into_element()
    };
    let arrow = disclosure.map(|message| {
        enzui_widgets::enz_toolbar_icon(
            if expanded {
                "chevron-up"
            } else {
                "chevron-down"
            },
            message,
        )
        .aria_label(if expanded {
            tr("shell-hide-audio-devices")
        } else {
            tr("shell-show-audio-devices")
        })
        .tooltip("")
        .id("control-volume-details".into())
        .enabled(info.enabled || preview)
        .into_element()
    });
    value_row(mute, level, arrow, &p, height)
}

/// A level as the volume shows it: a thick pill whose fill is the level, with
/// a flush round knob, and the percentage beside it.
fn pill_level<'a, Message: Clone + 'a>(
    value: ValueControl<'a, Message>,
    label: &str,
    id: String,
    enabled: bool,
    muted: bool,
    p: &enzui_theme::Palette,
) -> Element<'a, Message> {
    let percent = value.value;
    let mut tokens = pill_slider(p);
    if muted {
        tokens.fill = blend(tokens.track, p.text, 0.22);
        tokens.fill_hover = tokens.fill;
    }
    row![
        container(
            enz_slider(
                f32::from(value.minimum)..=100.0,
                f32::from(value.value),
                value.change
            )
            .step(1.0)
            .step_marks(false)
            .aria_label(label)
            .show_value(false)
            .track_height(20.0)
            .thumb_width(20.0)
            .thumb_height(20.0)
            .tokens(tokens)
            .enabled(enabled)
            .id(id.into())
            .into_element()
        )
        .width(Length::Fill),
        container(
            enz_text(format!("{percent}%"))
                .size_px(enzui_theme::text_scale::effective().apply_px(13.0))
                .color(p.text_muted)
                .into_element()
        )
        .width(40)
        .align_x(iced::Alignment::End),
    ]
    .spacing(10)
    .align_y(iced::Alignment::Center)
    .into()
}

fn value_row<'a, Message: 'a>(
    icon: Element<'a, Message>,
    level: Element<'a, Message>,
    trailing: Option<Element<'a, Message>>,
    p: &enzui_theme::Palette,
    height: f32,
) -> Element<'a, Message> {
    let radius = (height / 2.0).min(28.0);
    let background = p.surface_alt;
    let text = p.text;
    // Both sliders reserve the same trailing column for the volume disclosure.
    let trailing = trailing.unwrap_or_else(|| iced::widget::space().into());
    let content = row![
        container(icon).width(32),
        container(level).width(Length::Fill),
        container(trailing).width(32),
    ]
    .spacing(6)
    .align_y(iced::Alignment::Center);
    container(content)
        .padding([0, 8])
        .width(Length::Fill)
        .height(Length::Fill)
        .center_y(Length::Fill)
        .style(move |_| container::Style {
            background: Some(background.into()),
            border: iced::Border {
                radius: radius.into(),
                ..Default::default()
            },
            text_color: Some(text),
            ..Default::default()
        })
        .into()
}

/// Chooses a label color with sufficient contrast over the tile fill.
fn tile_ink(p: &enzui_theme::Palette, bg: Color) -> Color {
    fn luminance(c: Color) -> f32 {
        let lin = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }
    let contrast = |a: Color, b: Color| {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    };
    let dark = Color::from_rgb8(0x1D, 0x1D, 0x1F);
    let other = if luminance(p.text) > 0.5 {
        dark
    } else {
        Color::WHITE
    };
    let preferred = if contrast(p.text, bg) >= 4.5 || contrast(p.text, bg) >= contrast(other, bg) {
        p.text
    } else {
        other
    };
    enzui_theme::Palette::with_contrast_on(bg, preferred, 4.5)
}

fn tile_background(theme: &EnzTheme, active: bool) -> Color {
    let p = &theme.palette;
    if active {
        // Use the full accent in light themes for a consistent fill across tiles and sliders.
        blend(
            p.filled_color(p.accent).color,
            p.solid_backdrop(p.surface_alt),
            if p.is_dark() { 0.35 } else { 0.0 },
        )
    } else if p.surface_alt.a < 1.0 && !p.is_dark() {
        // Tint light glass toward ink to separate the tile from its pale backdrop.
        Color { a: 0.07, ..p.text }
    } else {
        p.surface_alt
    }
}

#[cfg(test)]
mod tests {
    use super::whole_words;

    #[test]
    fn a_name_keeps_the_whole_words_that_fit() {
        let within = |name, limit| whole_words(name, |text: &str| text.chars().count() <= limit);
        for (name, limit, shown) in [
            ("Home Main Wifi", 14, Some("Home Main Wifi")),
            ("Home Main Wifi", 10, Some("Home Main")),
            ("Home Main Wifi", 6, Some("Home")),
            ("Tom & Jerry", 6, Some("Tom")),
            ("Studio - Upstairs", 9, Some("Studio")),
            ("Studio (Upper floor)", 14, Some("Studio")),
            ("Marlene's Pixel 9", 8, Some("Marlene")),
            ("Superlongnetworkname", 6, None),
        ] {
            assert_eq!(within(name, limit).as_deref(), shown, "{name} in {limit}");
        }
    }
}
