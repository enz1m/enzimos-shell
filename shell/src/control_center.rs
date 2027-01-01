use enzimos_shell::system_controls::Lane;
use super::{Action, Message, Shell};
pub(crate) mod connections;
use enzui_core::{
    context_menu::{InvocationKind, Point as MenuPoint},
    menu_model::{CheckState, EntryId, MenuEntryModel, MenuModel},
};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzimos_shell::{
    control_grid::{Detail, Grid},
    control_layout::Shape,
    control_tile::{self, Info, ValueControl},
    settings::QuickAction,
};
use enzui_widgets::context_menu_host::{
    ContextMenuEvent, ContextMenuState, apply_event, enz_optional_point_context_menu_host,
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    clickable::enz_clickable,
    icon::enz_icon,
    scroll_view::enz_scroll_view,
    text::enz_text,
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Element, Length,
    widget::{column, container, responsive, row},
};

const DETAIL_PADDING: f32 = 12.0;
const DETAIL_TOP: f32 = 4.0;
const DETAIL_TITLE: f32 = control_tile::DETAIL_HEADER + DETAIL_PADDING - DETAIL_TOP;

/// The microphone, camera and screen dots, while any of them is in use.
pub(crate) fn privacy_dots(shell: &Shell) -> Option<Element<'_, Message>> {
    if !shell.privacy.any() {
        return None;
    }
    let palette = shell.window_tokens(shell.control_center).palette;
    let mut dots = row![].spacing(4).align_y(iced::Alignment::Center);
    for (active, color) in [
        (!shell.privacy.microphone.is_empty(), palette.warning),
        (!shell.privacy.camera.is_empty(), palette.success),
        (!shell.privacy.screen.is_empty(), palette.accent),
    ] {
        if active {
            dots = dots.push(container(iced::widget::space()).width(8).height(8).style(
                move |_| container::Style {
                    background: Some(color.into()),
                    border: iced::Border {
                        radius: 4.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ));
        }
    }
    Some(dots.into())
}

pub(crate) fn status_button(shell: &Shell) -> Element<'_, Message> {
    let s = &shell.system;
    let size = f32::from(shell.metrics.icon);
    let mut icons = row![].spacing(12).align_y(iced::Alignment::Center);
    if let Some(dots) = privacy_dots(shell) {
        icons = icons.push(dots);
    }
    if let Some(layout) = shell
        .snapshot
        .as_ref()
        .and_then(|s| s.keyboard_layout.as_deref())
    {
        icons = icons.push(
            enz_text(layout)
                .size_px(f32::from(shell.metrics.text) - 1.0)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .into_element(),
        );
    }
    if let Some(audio) = &s.audio {
        icons = icons.push(
            enz_icon(if audio.muted || audio.percent == 0 {
                "volume-x"
            } else {
                "volume-2"
            })
            .size(size)
            .into_element(),
        );
    }
    if s.available(QuickAction::Network) {
        icons = icons.push(
            enz_icon(if s.network.service_unavailable {
                "wifi-off"
            } else if s.network.ethernet {
                "ethernet-port"
            } else if s.network.wifi_connected {
                "wifi"
            } else {
                "wifi-off"
            })
            .size(size)
            .into_element(),
        );
    }
    if s.bluetooth == Some(true) {
        icons = icons.push(enz_icon("bluetooth").size(size).into_element());
    }
    if let Some(battery) = &s.battery {
        let icon = enz_icon(battery.icon()).size(size + 3.0).into_element();
        // The bar's surface is only as tall as the bar, so the tooltip opens
        // beside the icon rather than below it.
        icons = icons.push(enzui_widgets::tooltip::enz_tooltip(
            icon,
            battery_summary(battery),
            iced::widget::tooltip::Position::Left,
        ));
    }
    if s.game_mode
        .as_ref()
        .is_some_and(enzimos_shell::game_mode::Status::active)
    {
        icons = icons.push(enz_icon("gamepad-2").size(size).into_element());
    }
    let sliders = enz_icon("sliders-horizontal").size(size).into_element();
    let attention = shell.tray.wants_attention();
    icons = icons.push(if attention {
        let palette = shell.window_tokens(shell.control_center).palette;
        iced::widget::stack![sliders, crate::shell_tray::attention_dot(&palette, None)].into()
    } else {
        sliders
    });
    enzimos_shell::bar_item::trigger(enz_clickable(icons, Message::ToggleControls), shell.metrics)
        .aria_label(tr("shell-control-center-2"))
        .description(if attention {
            tr("shell-app-wants-attention").to_owned()
        } else if shell.privacy.any() {
            shell.privacy.describe()
        } else if let Some(battery) = &s.battery {
            format!("{} · {}", network_label(shell), battery_summary(battery))
        } else {
            network_label(shell).to_owned()
        })
        .id("control-center".into())
        .into_element()
}
fn battery_line<'a>(
    shell: &Shell,
    battery: &enzimos_shell::system_controls::Battery,
    text: String,
) -> Element<'a, Message> {
    let p = shell.window_tokens(shell.control_center).palette;
    row![
        enz_icon(battery.icon())
            .size(f32::from(shell.metrics.icon))
            .tint(p.text_muted)
            .into_element(),
        enz_text(text)
            .size_px((f32::from(shell.metrics.text) - 1.0).max(10.0))
            .muted_on(p.surface)
            .wrapping(iced::widget::text::Wrapping::None)
            .into_element(),
    ]
    .spacing(6)
    .align_y(iced::Alignment::Center)
    .into()
}
/// "62% · About 3 h 20 min left", or the percentage alone.
fn battery_summary(battery: &enzimos_shell::system_controls::Battery) -> String {
    match enzimos_shell::battery_estimate::describe(battery.estimate) {
        Some(time) => format!("{}% · {time}", battery.percent),
        None => format!("{}%", battery.percent),
    }
}
fn network_label(shell: &Shell) -> &'static str {
    if shell.system.network.service_unavailable {
        tr("shell-network-service-not-running")
    } else if shell.system.network.ethernet {
        tr("shell-ethernet-connected")
    } else if shell.system.network.wifi_connected {
        tr("shell-wi-fi-connected")
    } else {
        tr("shell-network-disconnected")
    }
}
fn primary(shell: &Shell, action: QuickAction) -> Message {
    match action {
        QuickAction::Network if shell.system.network.wifi_present => {
            if shell.system.network.wifi_enabled == Some(true) {
                Message::Confirm(Action::Wifi(false))
            } else {
                Message::SystemAction(Action::Wifi(true))
            }
        }
        QuickAction::Network | QuickAction::Brightness => Message::ControlDetails(Some(action)),
        QuickAction::Bluetooth => {
            Message::SystemAction(Action::Bluetooth(shell.system.bluetooth != Some(true)))
        }
        QuickAction::Appearance => Message::ToggleTheme,
        QuickAction::Tiling => Message::Tiling(!shell.snapshot.as_ref().is_some_and(|v| v.tiling)),
        QuickAction::Volume => Message::SystemAction(Action::Mute(
            !shell.system.audio.as_ref().is_some_and(|a| a.muted),
        )),
        QuickAction::Dnd => Message::Notification(crate::notification_panel::Message::Dnd(
            !shell.desired_settings.notifications.policy.dnd,
        )),
        QuickAction::Screenshot => Message::Screenshot,
        QuickAction::Dictation => Message::Dictate,
        QuickAction::Phone => Message::SettingsPage("phone"),
        QuickAction::Lock => Message::SystemAction(Action::Lock),
        QuickAction::Power => Message::ShowPower,
        QuickAction::StayAwake => Message::StayAwake(!shell.stay_awake),
        QuickAction::NightLight => Message::QuickSetting(
            enzimos_shell::settings::Change::NightLight(enzimos_shell::night_light::Change::Enabled(
                !shell.desired_settings.night_light.enabled,
            )),
        ),
        QuickAction::Keyboard if keyboard(shell).is_some_and(|k| k.layouts.len() > 1) => {
            Message::SwitchLayout(None)
        }
        QuickAction::GameMode => Message::SystemAction(Action::GameMode(
            !shell
                .system
                .game_mode
                .as_ref()
                .is_some_and(|mode| mode.requested),
        )),
        QuickAction::PowerMode => match &shell.system.power_mode {
            Some(mode) => {
                let at = mode
                    .available
                    .iter()
                    .position(|profile| *profile == mode.active)
                    .unwrap_or(0);
                mode.available
                    .get((at + 1) % mode.available.len().max(1))
                    .map_or(Message::RegionInterior, |profile| {
                        Message::SystemAction(Action::PowerMode(*profile))
                    })
            }
            None => Message::RegionInterior,
        },
        QuickAction::Keyboard => Message::SettingsPage("keyboard"),
        QuickAction::Drives => match shell.system.drives.as_deref().and_then(|drives| {
            drives
                .iter()
                .find(|d| d.mount.is_some())
                .or_else(|| drives.iter().find(|d| !d.ejecting))
        }) {
            Some(drive) => match &drive.mount {
                Some(mount) => Message::Drive(enzimos_shell::drives::Event::Open(mount.clone())),
                None => Message::SystemAction(Action::Mount(drive.clone())),
            },
            None => Message::RegionInterior,
        },
    }
}
/// A control its opened area turns on and off.
struct Switch {
    name: &'static str,
    on: bool,
    allowed: bool,
    busy: bool,
}
fn switch(shell: &Shell, action: QuickAction) -> Option<Switch> {
    let system = &shell.system;
    let radio = |name, on, lane, pending: fn(&Action) -> bool| {
        let busy = shell.system_queue.busy(lane)
            || (shell.system_busy && shell.reconcile.iter().any(pending));
        Switch {
            name,
            on,
            allowed: connections::radio_toggle_allowed(shell) && !busy,
            busy,
        }
    };
    match action {
        QuickAction::Network if system.network.wifi_present => {
            system.network.wifi_enabled.map(|on| {
                radio(tr("shell-wi-fi"), on, Lane::Network, |action| {
                    matches!(action, Action::Wifi(_))
                })
            })
        }
        QuickAction::Bluetooth if !system.bluetooth_service_unavailable => {
            system.bluetooth.map(|on| {
                radio(tr("shell-bluetooth"), on, Lane::Bluetooth, |action| {
                    matches!(action, Action::Bluetooth(_))
                })
            })
        }
        QuickAction::NightLight => Some(Switch {
            name: tr("shell-night-light"),
            on: shell.desired_settings.night_light.enabled,
            allowed: true,
            busy: false,
        }),
        QuickAction::Volume => system.audio.as_ref().map(|audio| Switch {
            name: tr("shell-sound"),
            on: !audio.muted,
            allowed: true,
            busy: false,
        }),
        _ => None,
    }
}
/// What a held press does on a tile that opens on a click.
fn held(shell: &Shell, action: QuickAction) -> Option<Message> {
    let available = match action {
        QuickAction::PowerMode => shell.system.system_writes && shell.system.power_mode.is_some(),
        QuickAction::Keyboard => keyboard(shell).is_some_and(|k| k.layouts.len() > 1),
        QuickAction::Drives => {
            shell.system.system_writes
                && shell.system.drives.as_ref().is_some_and(|d| !d.is_empty())
        }
        _ => switch(shell, action).is_some_and(|switch| switch.allowed),
    };
    available.then(|| primary(shell, action))
}
/// The transparent room for a shadow between the panel and its window's edges.
fn window_margins(shell: &Shell) -> iced::Padding {
    enzimos_shell::reveal::margins(
        shell.bar == enzimos_shell::settings::BarEdge::Bottom,
        shell.control_attachment,
    )
}
fn keyboard(shell: &Shell) -> Option<&enzimos_shell::compositor::Keyboard> {
    shell
        .snapshot
        .as_ref()
        .and_then(|s| s.keyboard.as_ref())
        .filter(|k| !k.layouts.is_empty())
}
fn value(shell: &Shell, action: QuickAction) -> Option<ValueControl<'static, Message>> {
    match action {
        QuickAction::Volume => shell.system.audio.as_ref().map(|audio| ValueControl {
            value: shell.volume_draft.unwrap_or(audio.percent),
            minimum: 0,
            change: Box::new(Message::Volume),
        }),
        QuickAction::Brightness => {
            shell
                .system
                .brightness
                .as_ref()
                .map(|brightness| ValueControl {
                    value: shell.brightness_draft.unwrap_or(brightness.percent),
                    minimum: 5,
                    change: Box::new(Message::Brightness),
                })
        }
        _ => None,
    }
}
pub(super) fn info(shell: &Shell, action: QuickAction) -> Info {
    let mut info = Info::read(
        action,
        &shell.desired_settings,
        &shell.system,
        shell.snapshot.as_ref().is_some_and(|v| v.tiling),
        shell.notification.ready(),
        shell.stay_awake,
    );
    if action == QuickAction::Dictation && shell.system.dictation && shell.dictation.downloaded {
        info.detail = tr("shell-dictation-ready").into();
    }
    if action == QuickAction::Volume
        && let Some(devices) = shell
            .privacy
            .audio_devices
            .as_ref()
            .or_else(|| shell.audio_devices.as_ref()?.as_ref().ok())
        && let Some(output) = devices.nodes.iter().find(|device| {
            device.kind == enzimos_shell::audio_devices::Kind::Output && devices.selected(device)
        })
    {
        info.tip.clone_from(&output.label);
    }
    let lane = match action {
        QuickAction::Network => Some(Lane::Network),
        QuickAction::Bluetooth => Some(Lane::Bluetooth),
        QuickAction::Lock => Some(Lane::Lock),
        QuickAction::Power => Some(Lane::Power),
        QuickAction::GameMode => Some(Lane::Game),
        _ => None,
    };
    if lane.is_some_and(|lane| shell.system_queue.busy(lane)) {
        info.enabled = false;
    }
    if action == QuickAction::Tiling {
        info.enabled = shell.snapshot.is_some();
    }
    if action == QuickAction::Keyboard
        && let Some(keyboard) = keyboard(shell)
    {
        info.detail = keyboard.layouts[keyboard.active].to_uppercase();
        info.medium.clone_from(&keyboard.keymap);
        info.extra = match keyboard.layouts.len() {
            1 => keyboard.keymap.clone(),
            count => {
                tr!("shell-of-2", "arg0" => keyboard.keymap.clone(), "arg1" => format!("{:}", keyboard.active + 1), "arg2" => format!("{:}", count))
            }
        };
    }
    info.opens = details_reachable(shell, action, info.disclosure)
        && !matches!(action, QuickAction::Volume | QuickAction::Power);
    info
}
// A tile whose inline slider already is its detail has nothing further to open.
fn details_reachable(shell: &Shell, action: QuickAction, disclosure: bool) -> bool {
    disclosure
        && (action == QuickAction::Volume
            || !control_tile::inline_value(shell.desired_settings.controls.shape(action))
            || value(shell, action).is_none())
}
/// Whether the tile's details open from a secondary press at its current size.
pub(super) fn has_details(shell: &Shell, action: QuickAction) -> bool {
    details_reachable(shell, action, info(shell, action).disclosure)
}
// Held presses belong to the tile's slider when it shows one.
fn holds_press(shell: &Shell, action: QuickAction) -> bool {
    action != QuickAction::Volume
        && !(control_tile::inline_value(shell.desired_settings.controls.shape(action))
            && value(shell, action).is_some())
}

pub(super) fn controls(shell: &Shell) -> Element<'_, Message> {
    let theme = shell.window_tokens(shell.control_center);
    let font = f32::from(shell.metrics.text);
    let visible = |action| shell.desired_settings.shows(action) && shell.system.available(action);
    let detail = shell.control_details.filter(|&action| visible(action));
    let margins = window_margins(shell);
    let mut items = Vec::new();
    for action in QuickAction::ALL
        .into_iter()
        .filter(|&action| visible(action))
    {
        let disclosure_only =
            shell.control_details_open && detail.is_some_and(|owner| owner != action);
        let mut info = info(shell, action);
        info.primary_enabled &= info.opens || !disclosure_only;
        let opens = info.opens;
        let shape = shell.desired_settings.controls.shape(action);
        let details = details_reachable(shell, action, info.disclosure);
        let disclosure = details && control_tile::has_disclosure(shape);
        let secondary_enabled = info.enabled;
        let tile_theme = theme.clone();
        let theme = theme.clone();
        let child = responsive(move |size| {
            control_tile::view(
                info.clone(),
                shape,
                theme.clone(),
                if info.opens {
                    Message::ControlDetails(Some(action))
                } else {
                    primary(shell, action)
                },
                disclosure.then_some(Message::ControlDetails(Some(action))),
                value(shell, action),
                false,
                size.width,
                size.height,
                font,
                shell.control_details == Some(action) && shell.control_details_open,
                margins,
            )
        });
        let menu = TileMenu::rows(shell, action).is_some() && !disclosure_only;
        let open = move |at| {
            if details {
                Message::ControlDetails(Some(action))
            } else {
                Message::ControlMenuOpen(action, at)
            }
        };
        let mut child = enzimos_shell::secondary_press::secondary_press(
            child,
            ((details || menu) && secondary_enabled).then_some(open),
        )
        .hold(holds_press(shell, action))
        .feedback(
            tile_theme.palette.text,
            enzimos_shell::control_layout::row_height(font) / 2.0,
        )
        .reduced_motion(tile_theme.motion.reduced_motion);
        if opens {
            child = child.on_hold(held(shell, action).filter(|_| secondary_enabled));
        }
        let child: Element<'_, Message> = if details || menu {
            enzui_widgets::enz_context_target(child, open)
                .enabled((details || menu) && secondary_enabled)
                .id(format!("control-{}-secondary", action.key()))
                .label(if details {
                    let shown = shell.control_details == Some(action) && shell.control_details_open;
                    tr!("shell-details-2", "arg0" => (if shown { tr("shell-hide") } else { tr("shell-show") }).to_owned(), "arg1" => action.label().to_owned())
                } else {
                    tr("shell-control-options").to_owned()
                })
                .into()
        } else {
            child.into()
        };
        items.push((action, details, child));
    }
    if items.is_empty() {
        return enz_text(tr(
            "shell-no-available-controls-selected-add-controls-in-settings",
        ))
        .into_element();
    }
    container(
        Grid::new(
            std::sync::Arc::clone(&shell.desired_settings.controls),
            items,
            enzimos_shell::control_layout::row_height(font),
            &theme,
            false,
            |_| Message::RegionInterior,
        )
        .interactive(!shell.control_placing)
        .switchable_details()
        .detail(detail.map(|action| Detail {
            action,
            open: shell.control_details_open,
            height: match action {
                QuickAction::Volume => audio_detail_height(shell),
                QuickAction::Network => connections::network_detail_height(shell),
                _ => control_tile::open_height(action),
            },
            header_color: if info(shell, action).active {
                theme.palette.accent
            } else {
                theme.palette.surface_alt
            },
            content: column![detail_header(shell, action), details(shell, action)].into(),
        })),
    )
    .id("control-grid-extent")
    .into()
}
/// An opened area's title, with its switch at the end of the same line.
fn detail_header(shell: &Shell, action: QuickAction) -> Element<'_, Message> {
    let title = match action {
        QuickAction::Network if switch(shell, action).is_some() && !connections::wired(shell) => {
            tr("shell-wi-fi")
        }
        QuickAction::Volume => tr("shell-sound"),
        QuickAction::Power => tr("shell-power"),
        _ => action.label(),
    };
    let mut header = row![
        enz_text(title)
            .size_px(f32::from(shell.metrics.text))
            .weight_rung(enzui_theme::WeightRung::Semibold)
            .single_line_elided()
            .width(Length::Fill)
            .into_element()
    ]
    .spacing(8)
    .align_y(iced::Alignment::Center);
    let switch = switch(shell, action);
    if switch.as_ref().is_some_and(|switch| switch.busy) || connections::updating(shell, action) {
        header = header.push(
            enzui_widgets::spinner::enz_spinner()
                .size(14.0)
                .label(tr("shell-checking"))
                .into_element(),
        );
    }
    if let Some(switch) = switch {
        // Beside a wired link the title does not say what the switch turns off.
        if action == QuickAction::Network && connections::wired(shell) {
            header = header.push(
                enz_text(switch.name)
                    .size_px((f32::from(shell.metrics.text) - 2.0).max(10.0))
                    .muted_on(
                        shell
                            .window_tokens(shell.control_center)
                            .palette
                            .surface_alt,
                    )
                    .into_element(),
            );
        }
        // It keeps keyboard focus while busy.
        let message = if switch.busy {
            Message::RegionInterior
        } else {
            primary(shell, action)
        };
        header = header.push(
            enzui_widgets::toggle::enz_toggle(switch.on, "", move |_| message.clone())
                .size(enzui_widgets::toggle::ToggleSize::Sm)
                .aria_label(switch.name)
                .enabled((switch.allowed || switch.busy) && !shell.control_placing)
                .id(format!("control-{}-switch", action.key()).into())
                .into_element(),
        );
    }
    // The edges line up with the text and check marks of the rows below.
    container(header)
        .padding(iced::Padding::from([0.0, 20.0]).top(8.0))
        .height(DETAIL_TITLE)
        .align_y(iced::Alignment::Center)
        .into()
}

fn details(shell: &Shell, action: QuickAction) -> Element<'_, Message> {
    let font = f32::from(shell.metrics.text);
    let p = shell.window_tokens(shell.control_center).palette;
    if action == QuickAction::Power {
        return detail_panel(
            shell,
            column![
                enz_text(tr("shell-save-your-work-before-restarting-or-powering-off"))
                    .size_px((font - 1.0).max(10.0))
                    .muted_on(p.surface_alt)
                    .wrap(true)
                    .into_element()
            ],
            vec![
                enz_button(
                    enzimos_shell::i18n::tr("shell-restart-2"),
                    Message::Confirm(Action::Restart),
                )
                .kind(ButtonKind::Quiet)
                .into_element(),
                enz_button(tr("shell-power-off-2"), Message::Confirm(Action::PowerOff))
                    .into_element(),
            ],
        );
    }
    if action == QuickAction::Volume {
        return audio_devices(shell);
    }
    if let Some(details) = quick_details(shell, action) {
        return details;
    }
    match action {
        QuickAction::Network => return connections::network(shell),
        QuickAction::Bluetooth => return connections::bluetooth(shell),
        QuickAction::Brightness => {}
        _ => return iced::widget::space().into(),
    }
    detail_panel(
        shell,
        column![
            container(responsive(move |size| {
                control_tile::view(
                    info(shell, action),
                    Shape::Wide,
                    shell.window_tokens(shell.control_center),
                    primary(shell, action),
                    None,
                    value(shell, action),
                    false,
                    size.width,
                    size.height,
                    font,
                    true,
                    window_margins(shell),
                )
            }))
            .height(64)
        ],
        Vec::new(),
    )
}
fn privacy_list(shell: &Shell) -> Option<Element<'_, Message>> {
    let p = shell.window_tokens(shell.control_center).palette;
    let font = f32::from(shell.metrics.text);
    let mut list = column![].spacing(6);
    for (apps, icon, what, color) in [
        (
            &shell.privacy.microphone,
            "mic",
            tr("shell-microphone"),
            p.warning,
        ),
        (
            &shell.privacy.camera,
            "video",
            tr("shell-camera"),
            p.success,
        ),
        (
            &shell.privacy.screen,
            "screen-share",
            tr("shell-screen"),
            p.accent,
        ),
    ] {
        if apps.is_empty() {
            continue;
        }
        let names = apps.iter().cloned().collect::<Vec<_>>().join(", ");
        list = list.push(
            row![
                enz_icon(icon).size(16.0).tint(color).into_element(),
                enz_text(enzimos_shell::tr!("shell-in-use-by", "arg0" => enzimos_shell::i18n::argument(&(what)), "arg1" => enzimos_shell::i18n::argument(&(names))))
                    .size_px((font - 1.0).max(10.0))
                    .wrap(true)
                    .into_element(),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        );
    }
    // With the bar's Sharing pill turned off, sharing is reported here instead.
    let sharing = shell
        .remote_sharing
        .filter(|_| !shell.desired_settings.sharing_indicator);
    if let Some(access) = sharing {
        let permission = match access {
            enzimos_shell::remote_access::SharingGrant::ViewOnly => {
                tr("shell-viewers-can-watch-this-desktop")
            }
            enzimos_shell::remote_access::SharingGrant::Control => {
                tr("shell-viewers-can-watch-and-control-this-desktop")
            }
        };
        list = list.push(
            enz_clickable(
                row![
                    enz_icon("screen-share")
                        .size(16.0)
                        .tint(p.destructive)
                        .into_element(),
                    enz_text(tr!("shell-desktop-sharing-is-on", "arg0" => permission.to_owned()))
                        .size_px((font - 1.0).max(10.0))
                        .wrap(true)
                        .into_element(),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
                Message::SettingsPage("remote/sharing"),
            )
            .radius(8.0)
            .aria_label(tr!(
                "shell-desktop-sharing-enabled-open-remote-access-to-stop-sharing",
                "arg0" => permission.to_owned()
            ))
            .id("control-center-desktop-sharing".into())
            .into_element(),
        );
    }
    (shell.privacy.any() || sharing.is_some()).then(|| list.into())
}

fn detail_panel<'a>(
    shell: &Shell,
    content: iced::widget::Column<'a, Message>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let _ = shell;
    detail_body(
        enzui_widgets::scrollable(content.spacing(4).width(Length::Fill))
            .height(Length::Fill)
            .into(),
        actions,
    )
}

/// An area whose radio is off: what is off, in place of the list.
fn off_panel<'a>(
    shell: &Shell,
    icon: &'static str,
    text: &'static str,
    notes: iced::widget::Column<'a, Message>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let p = shell.window_tokens(shell.control_center).palette;
    let off = column![
        enz_icon(icon)
            .size(22.0)
            .tint(p.text_muted_on(p.surface_alt))
            .into_element(),
        enz_text(text)
            .size_px((f32::from(shell.metrics.text) - 1.0).max(10.0))
            .muted_on(p.surface_alt)
            .into_element(),
    ]
    .spacing(6)
    .align_x(iced::Alignment::Center);
    detail_body(
        column![notes, container(off).center(Length::Fill)].into(),
        actions,
    )
}

fn detail_body<'a>(
    content: Element<'a, Message>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut body = column![content].spacing(8);
    if !actions.is_empty() {
        body = body.push(
            row![iced::widget::space().width(Length::Fill)]
                .extend(actions)
                .spacing(8)
                .align_y(iced::Alignment::Center),
        );
    }
    container(body)
        .padding(iced::Padding::new(DETAIL_PADDING).top(DETAIL_TOP))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[allow(
    clippy::too_many_arguments,
    reason = "The view composes independent state and actions supplied by its caller."
)]
fn option_row<'a>(
    shell: &Shell,
    id: String,
    icon: &'static str,
    label: String,
    subtitle: Option<String>,
    selected: bool,
    enabled: bool,
    message: Message,
) -> Element<'a, Message> {
    let p = shell.window_tokens(shell.control_center).palette;
    let font = f32::from(shell.metrics.text);
    let ink = if enabled || selected {
        p.text
    } else {
        p.text_muted_on(p.surface_alt)
    };
    let mut text = column![
        enz_text(label)
            .size_px(font)
            .color(ink)
            .single_line_elided()
            .into_element()
    ]
    .spacing(1);
    if let Some(subtitle) = subtitle {
        text = text.push(
            enz_text(subtitle)
                .size_px((font - 2.0).max(10.0))
                .muted_on(p.surface_alt)
                .single_line_elided()
                .into_element(),
        );
    }
    let check: Element<'a, Message> = if selected {
        enz_icon("check").size(16.0).tint(p.accent).into_element()
    } else {
        iced::widget::space().width(16).into()
    };
    let content = row![
        enz_icon(icon).size(18.0).tint(ink).into_element(),
        container(text).width(Length::Fill),
        check
    ]
    .spacing(10)
    .align_y(iced::Alignment::Center);
    enz_clickable(
        container(content).padding([6, 8]).width(Length::Fill),
        message,
    )
    .width(Length::Fill)
    .radius(10.0)
    .enabled(enabled && !selected && !shell.control_placing)
    .id(id.into())
    .into_element()
}

fn section_label<'a>(shell: &Shell, title: &'static str) -> Element<'a, Message> {
    let p = shell.window_tokens(shell.control_center).palette;
    container(
        enz_text(title)
            .size_px(enzui_theme::text_scale::effective().apply_px(11.0))
            .weight_rung(enzui_theme::WeightRung::Semibold)
            .muted_on(p.surface_alt)
            .into_element(),
    )
    .padding(iced::Padding {
        top: 6.0,
        bottom: 2.0,
        left: 8.0,
        right: 0.0,
    })
    .into()
}

fn quick_details(shell: &Shell, action: QuickAction) -> Option<Element<'_, Message>> {
    use enzimos_shell::settings::Change;
    let p = shell.window_tokens(shell.control_center).palette;
    let font = f32::from(shell.metrics.text);
    let note = |text: String| -> Element<'_, Message> {
        container(
            enz_text(text)
                .size_px((font - 2.0).max(10.0))
                .muted_on(p.surface_alt)
                .wrap(true)
                .into_element(),
        )
        .padding([4, 8])
        .into()
    };
    let writes = shell.system.system_writes
        && !shell
            .system_queue
            .busy(if action == QuickAction::PowerMode {
                Lane::Profile
            } else {
                Lane::Drives
            })
        && !shell.control_placing;
    let settings = |page: &'static str| {
        enz_button(tr("shell-settings"), Message::SettingsPage(page))
            .kind(ButtonKind::Quiet)
            .icon("settings")
            .into_element()
    };
    Some(match action {
        QuickAction::NightLight => {
            use enzimos_shell::night_light::{COOLEST, Change as Night, WARMEST};
            let night = shell.desired_settings.night_light;
            let schedule = if night.scheduled {
                tr!("shell-scheduled-from-to", "arg0" => format!("{:02}", night.from / 60), "arg1" => format!("{:02}", night.from % 60), "arg2" => format!("{:02}", night.to / 60), "arg3" => format!("{:02}", night.to % 60))
            } else {
                tr("shell-on-all-the-time-while-turned-on").into()
            };
            detail_panel(
                shell,
                column![
                    container(
                        enzui_widgets::slider::enz_slider(
                            f32::from(WARMEST)..=f32::from(COOLEST),
                            f32::from(night.temperature),
                            |kelvin| {
                                Message::QuickSetting(Change::NightLight(Night::Temperature(
                                    ((kelvin / 100.0).round() * 100.0) as u16,
                                )))
                            }
                        )
                        .step(100.0)
                        .step_marks(false)
                        .label(tr("shell-colour-temperature"))
                        .show_value(true)
                        .value_format(|kelvin| format!("{kelvin:.0} K"))
                        .enabled(!shell.control_placing)
                        .id("night-light-temperature".into())
                        .into_element()
                    )
                    .padding([0, 8]),
                    note(schedule),
                ],
                vec![settings("display/night_light")],
            )
        }
        QuickAction::PowerMode => {
            let Some(mode) = &shell.system.power_mode else {
                return Some(detail_panel(
                    shell,
                    column![note(
                        tr("shell-power-modes-are-not-available-on-this-computer").into()
                    )],
                    Vec::new(),
                ));
            };
            let mut body = column![];
            for profile in &mode.available {
                body = body.push(option_row(
                    shell,
                    format!("power-mode-{}", profile.key()),
                    profile.icon(),
                    profile.label().into(),
                    Some(profile.description().into()),
                    *profile == mode.active,
                    writes,
                    Message::SystemAction(Action::PowerMode(*profile)),
                ));
            }
            if !shell.system.system_writes {
                body = body.push(note(
                    tr("shell-this-preview-shows-your-computer-s-power-mode-change-it-there")
                        .into(),
                ));
            }
            detail_panel(shell, body, vec![settings("power")])
        }
        QuickAction::Keyboard => {
            let mut body = column![];
            if let Some(light) = shell.keyboard_light.value {
                body = body.push(
                    container(
                        light
                            .slider(Message::KeyboardLight)
                            .label(tr("shell-keyboard-backlight"))
                            .show_value(true)
                            .enabled(!shell.control_placing)
                            .id("keyboard-backlight".into())
                            .into_element(),
                    )
                    .padding([0, 8]),
                );
            }
            match keyboard(shell) {
                Some(keyboard) => {
                    for (index, code) in keyboard.layouts.iter().enumerate() {
                        let active = index == keyboard.active;
                        body = body.push(option_row(
                            shell,
                            format!("keyboard-layout-{index}"),
                            "keyboard",
                            code.to_uppercase(),
                            (active && !keyboard.keymap.is_empty())
                                .then(|| keyboard.keymap.clone()),
                            active,
                            true,
                            Message::SwitchLayout(Some(index)),
                        ));
                    }
                }
                None => {
                    body = body.push(note(
                        tr("shell-the-keyboard-layout-is-not-known-yet").into(),
                    ));
                }
            }
            if enzimos_shell::input_method::available() {
                let on = shell.desired_settings.input_method.unwrap_or(false);
                body = body.push(
                    container(
                        enzui_widgets::toggle::enz_toggle(
                            on,
                            enzimos_shell::i18n::current().text("shell-input-method"),
                            move |value| Message::QuickSetting(Change::InputMethod(value)),
                        )
                        .id("keyboard-input-method".into())
                        .into_element(),
                    )
                    .padding([6, 8]),
                );
            }
            detail_panel(shell, body, vec![settings("keyboard")])
        }
        QuickAction::Drives => {
            let mut body = column![];
            match shell.system.drives.as_deref() {
                None | Some([]) => {
                    body = body.push(note(tr("shell-no-removable-drives-are-connected").into()));
                }
                Some(drives) => {
                    for (index, drive) in drives.iter().enumerate() {
                        let writes = writes && !drive.ejecting;
                        let action: Element<'_, Message> = match &drive.mount {
                            Some(mount) => enz_toolbar_icon(
                                "folder-open",
                                Message::Drive(enzimos_shell::drives::Event::Open(mount.clone())),
                            )
                            .aria_label(tr!("shell-open-3", "arg0" => drive.label.clone()))
                            .tooltip("")
                            .id(format!("drive-open-{index}").into())
                            .into_element(),
                            None => enz_button(
                                tr("shell-mount"),
                                Message::SystemAction(Action::Mount(drive.clone())),
                            )
                            .kind(ButtonKind::Quiet)
                            .size(enzui_widgets::button::ButtonSize::Sm)
                            .enabled(writes)
                            .id(format!("drive-mount-{index}").into())
                            .into_element(),
                        };
                        body = body.push(
                            container(
                                row![
                                    enz_icon("usb").size(18.0).into_element(),
                                    column![
                                        enz_text(drive.label.clone())
                                            .size_px(font)
                                            .single_line_elided()
                                            .into_element(),
                                        enz_text(drive.mount.as_ref().map_or_else(
                                            || {
                                                tr(if drive.ejecting {
                                                    "shell-drive-do-not-unplug-yet"
                                                } else {
                                                    "shell-not-mounted"
                                                })
                                                .to_owned()
                                            },
                                            |mount| mount.display().to_string()
                                        ))
                                        .size_px((font - 2.0).max(10.0))
                                        .muted_on(p.surface_alt)
                                        .single_line_elided()
                                        .into_element(),
                                    ]
                                    .spacing(1)
                                    .width(Length::Fill),
                                    action,
                                    enz_toolbar_icon(
                                        "arrow-up-from-line",
                                        Message::SystemAction(Action::Eject(drive.clone()))
                                    )
                                    .aria_label(enzimos_shell::tr!("shell-a11y-eject", "arg0" => enzimos_shell::i18n::argument(&(drive.label))))
                                    .tooltip(enzimos_shell::i18n::tr("shell-eject"))
                                    .enabled(writes)
                                    .id(format!("drive-eject-{index}").into())
                                    .into_element(),
                                ]
                                .spacing(10)
                                .align_y(iced::Alignment::Center),
                            )
                            .padding([6, 8]),
                        );
                    }
                }
            }
            if !shell.system.system_writes {
                body = body.push(note(
                    tr("shell-this-preview-lists-your-computer-s-drives-eject-them-there").into(),
                ));
            }
            detail_panel(shell, body, Vec::new())
        }
        _ => return None,
    })
}

fn device_row<'a>(
    shell: &Shell,
    id: String,
    icon: &'static str,
    label: String,
    selected: bool,
    enabled: bool,
    message: Message,
) -> Element<'a, Message> {
    let p = shell.window_tokens(shell.control_center).palette;
    let font = f32::from(shell.metrics.text);
    let ink = if enabled || selected {
        p.text
    } else {
        p.text_muted_on(p.surface_alt)
    };
    let check: Element<'a, Message> = if selected {
        enz_icon("check").size(14.0).tint(p.accent).into_element()
    } else {
        iced::widget::space().width(14).into()
    };
    let content = row![
        enz_icon(icon).size(16.0).tint(ink).into_element(),
        container(
            enz_text(label)
                .size_px((font - 1.0).max(10.0))
                .color(ink)
                .single_line_elided()
                .into_element()
        )
        .width(Length::Fill),
        check
    ]
    .spacing(8)
    .align_y(iced::Alignment::Center);
    enz_clickable(
        container(content).padding([4, 8]).width(Length::Fill),
        message,
    )
    .width(Length::Fill)
    .radius(8.0)
    .enabled(enabled && !selected && !shell.control_placing)
    .id(id.into())
    .into_element()
}

fn app_audio_row<'a>(
    shell: &'a Shell,
    app: &'a enzimos_shell::privacy::AppAudio,
) -> Element<'a, Message> {
    let p = shell.window_tokens(shell.control_center).palette;
    let font = f32::from(shell.metrics.text);
    let identity = app
        .ids
        .iter()
        .map(|id| enzimos_shell::search::catalogue::app_identity(id))
        .find(|(_, icon)| icon.is_some());
    let name = identity
        .as_ref()
        .and_then(|(name, _)| name.clone())
        .unwrap_or_else(|| app.name.clone());
    let glyph: Element<'a, Message> = match identity.and_then(|(_, icon)| icon) {
        Some(path) => enzimos_shell::icon_theme::source(&path).into_element(20.0),
        None => enz_icon("app-window")
            .size(18.0)
            .tint(p.text_muted)
            .into_element(),
    };
    let percent = shell.app_audio.draft(&app.key).unwrap_or(app.percent);
    let key = app.key.clone();
    let mute_key = app.key.clone();
    // The app's icon mutes it; a muted app shows a struck speaker instead.
    let icon: Element<'a, Message> = if app.muted {
        enz_icon("volume-x")
            .size(18.0)
            .tint(p.text_muted)
            .into_element()
    } else {
        glyph
    };
    let mute = enz_clickable(
        container(icon).center_x(28).center_y(28),
        Message::AppMute(mute_key, !app.muted),
    )
    .radius(8.0)
    .enabled(!shell.control_placing)
    .aria_label(if app.muted {
        tr!("shell-unmute-app", "arg0" => name.clone())
    } else {
        tr!("shell-mute-app", "arg0" => name.clone())
    })
    .id(format!("app-audio-mute-{}", app.key).into())
    .into_element();
    let slider = enzui_widgets::slider::enz_slider(0.0..=100.0, f32::from(percent), move |value| {
        Message::AppVolume(key.clone(), value)
    })
    .step(1.0)
    .step_marks(false)
    .show_value(false)
    .track_height(12.0)
    .thumb_width(12.0)
    .thumb_height(12.0)
    .tokens(control_tile::pill_slider(&p))
    .aria_label(&tr!("shell-volume-for-app", "arg0" => name.clone()))
    .enabled(!shell.control_placing)
    .id(format!("app-audio-volume-{}", app.key).into())
    .into_element();
    let ink = if app.muted {
        p.text_muted_on(p.surface_alt)
    } else {
        p.text
    };
    row![
        mute,
        column![
            enz_text(name)
                .size_px((font - 2.0).max(10.0))
                .color(ink)
                .single_line_elided()
                .into_element(),
            slider,
        ]
        .spacing(2)
        .width(Length::Fill),
        container(
            enz_text(format!("{percent}%"))
                .size_px((font - 2.0).max(10.0))
                .muted_on(p.surface_alt)
                .into_element()
        )
        .width(36)
        .align_x(iced::Alignment::End),
    ]
    .spacing(8)
    // The right inset keeps the level clear of the list's scrollbar.
    .padding(iced::Padding {
        top: 2.0,
        bottom: 2.0,
        left: 8.0,
        right: 14.0,
    })
    .align_y(iced::Alignment::Center)
    .into()
}

/// The sound details' height for its current devices and apps.
pub(super) fn audio_detail_height(shell: &Shell) -> f32 {
    let devices = match &shell.audio_devices {
        Some(Ok(devices)) => devices.nodes.len().max(1),
        _ => 1,
    };
    let apps = shell.privacy.apps.len();
    let sections = if apps > 0 { 3.0 } else { 2.0 };
    let height = control_tile::DETAIL_HEADER
        + 28.0
        + sections * 30.0
        + devices.max(2) as f32 * 32.0
        + apps as f32 * 52.0;
    height.clamp(
        200.0 + control_tile::DETAIL_HEADER,
        control_tile::open_height(QuickAction::Volume),
    )
}

fn audio_devices(shell: &Shell) -> Element<'_, Message> {
    use enzimos_shell::audio_devices::Kind;
    let p = shell.window_tokens(shell.control_center).palette;
    let note = |text: String| -> Element<'_, Message> {
        container(
            enz_text(text)
                .size_px(enzui_theme::text_scale::effective().apply_px(12.0))
                .muted_on(p.surface_alt)
                .wrap(true)
                .into_element(),
        )
        .padding([4, 8])
        .into()
    };
    // PipeWire's graph keeps the list current; only a system without it reads
    // the devices on request.
    let refresh =
        (shell.privacy.audio_devices.is_none() && shell.audio_devices.is_some()).then(|| {
            enz_toolbar_icon("refresh-cw", Message::RefreshAudioDevices)
                .tokens(shell.window_icon_tokens(shell.control_center))
                .size(26.0, 14.0)
                .aria_label(tr("shell-refresh"))
                .tooltip("")
                .id("audio-devices-refresh".into())
                .into_element()
        });
    let mut body = column![];
    match &shell.audio_devices {
        None => body = body.push(note(tr("shell-checking-audio-devices").into())),
        Some(Err(error)) => body = body.push(note(error.clone())),
        Some(Ok(devices)) => {
            let mut refresh = refresh;
            for (kind, title, icon) in [
                (Kind::Output, tr("shell-output"), "speaker"),
                (Kind::Input, tr("shell-input"), "mic"),
            ] {
                let label = section_label(shell, title);
                body = body.push(match refresh.take() {
                    Some(button) => row![container(label).width(Length::Fill), button]
                        .align_y(iced::Alignment::Center)
                        .into(),
                    None => label,
                });
                let nodes: Vec<_> = devices.nodes.iter().filter(|d| d.kind == kind).collect();
                if nodes.is_empty() {
                    body = body.push(note(tr("shell-no-devices-available").into()));
                }
                for device in nodes {
                    body = body.push(device_row(
                        shell,
                        format!("audio-device-{}", device.serial),
                        icon,
                        device.label.clone(),
                        devices.selected(device),
                        !shell.system_queue.busy(Lane::Audio),
                        Message::SystemAction(Action::AudioDevice(device.clone())),
                    ));
                }
            }
        }
    }
    if !shell.privacy.apps.is_empty() {
        body = body.push(section_label(shell, tr("shell-apps")));
        for app in &shell.privacy.apps {
            body = body.push(app_audio_row(shell, app));
        }
    }
    detail_panel(shell, body, Vec::new())
}
/// Whether an app list or menu has taken the place of the controls.
pub(crate) fn tray_page_shown(shell: &Shell) -> bool {
    shell.tray.open()
        && !shell.accessibility_menu
        && !shell.power_menu
        && shell.confirm.is_none()
}
pub(crate) fn view(shell: &Shell) -> Element<'_, Message> {
    let p = shell.window_tokens(shell.control_center).palette;
    let font = f32::from(shell.metrics.text);
    let radius = f32::from(shell.metrics.radius);
    let (left_inset, right_inset) = shell.control_attachment.insets(radius);
    let lock_ready =
        shell.system.available(QuickAction::Lock) && !shell.system_queue.busy(Lane::Lock);
    let header_actions = !shell.accessibility_menu;
    let header_glyph = f32::from(shell.metrics.icon);
    let header_control = header_glyph + 14.0;
    let header_fill = shell
        .window_tokens(shell.control_center)
        .palette
        .surface_alt;
    fn round<'a>(
        button: Element<'a, Message>,
        fill: iced::Color,
        size: f32,
    ) -> Element<'a, Message> {
        container(button)
            .style(move |_| container::Style {
                background: Some(fill.into()),
                border: iced::Border {
                    radius: (size / 2.0).into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    }
    let header_button = |button| {
        let size = enzui_theme::text_scale::ui_px(header_control);
        round(button, header_fill, size)
    };
    let leading = if shell.accessibility_menu {
        row![
            enz_text(enzimos_shell::i18n::tr("shell-accessibility"))
                .size_px(font + 2.0)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .into_element(),
        ]
    } else if shell.power_menu {
        row![
            header_button(
                enz_toolbar_icon("arrow-left", Message::CancelConfirm)
                    .tokens(shell.window_icon_tokens(shell.control_center))
                    .size(header_control, header_glyph)
                    .aria_label(tr("shell-back-to-controls"))
                    .tooltip("")
                    .id("control-back".into())
                    .into_element()
            ),
            enz_text(enzimos_shell::i18n::tr("shell-power"))
                .size_px(font + 2.0)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .into_element(),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center)
    } else {
        row![]
    };
    let settings_button = || {
        header_button(
            enz_toolbar_icon("settings", Message::ControlSettings)
                .tokens(shell.window_icon_tokens(shell.control_center))
                .size(header_control, header_glyph)
                .aria_label(tr("shell-open-settings"))
                .tooltip("")
                .id("control-settings".into())
                .into_element(),
        )
    };
    let main_view = !shell.accessibility_menu && !shell.power_menu;
    let leading = if main_view && !header_actions {
        row![settings_button()]
    } else {
        leading
    };
    let mut header = row![leading, iced::widget::space().width(Length::Fill)]
        .spacing(8)
        .align_y(iced::Alignment::Center);
    if header_actions && !shell.power_menu {
        if main_view {
            header = header.push(settings_button());
        }
        header = header
            .push(header_button(
                enz_toolbar_icon("lock-keyhole", Message::SystemAction(Action::Lock))
                    .tokens(shell.window_icon_tokens(shell.control_center))
                    .size(header_control, header_glyph)
                    .aria_label(tr("shell-lock-screen"))
                    .tooltip("")
                    .id("control-lock".into())
                    .enabled(lock_ready)
                    .into_element(),
            ))
            .push(header_button(
                enz_toolbar_icon("power", Message::ShowPower)
                    .tokens(shell.window_icon_tokens(shell.control_center))
                    .size(header_control, header_glyph)
                    .aria_label(tr("shell-power-menu"))
                    .tooltip("")
                    .id("control-power".into())
                    .active(shell.power_menu)
                    .into_element(),
            ));
    }
    let tray_page = tray_page_shown(shell)
        .then(|| shell.tray_page())
        .flatten();
    let mut body = column![].spacing(12);
    let mut actions_row = None;
    if main_view && shell.confirm.is_none() {
        actions_row = tray_page.is_none().then_some(header);
    } else {
        body = body.push(header);
    }
    if let Some(action) = &shell.confirm {
        let (title, detail) = match action {
            Action::Wifi(false) => (
                tr("shell-turn-wi-fi-off"),
                tr("shell-wireless-connections-including-remote-access-may-disconnect"),
            ),
            Action::PowerOff => (
                tr("shell-power-off-this-computer"),
                tr("shell-all-applications-will-close-save-your-work-before-continuing"),
            ),
            Action::Restart => (
                tr("shell-restart-this-computer"),
                tr("shell-all-applications-will-close-save-your-work-before-continuing"),
            ),
            Action::LogOut => (
                tr("shell-log-out"),
                tr("shell-all-applications-will-close-and-you-return-to-the-sign-in-screen"),
            ),
            _ => (
                tr("shell-apply-this-change"),
                tr("shell-this-changes-a-system-setting"),
            ),
        };
        body = body
            .push(enz_text(title).size_px(font + 5.0).into_element())
            .push(enz_text(detail).size_px(font).into_element());
        let locks = shell.confirm_inhibitors.as_deref().unwrap_or_default();
        for lock in locks {
            let who = if lock.who.is_empty() {
                tr("shell-an-app")
            } else {
                lock.who.as_str()
            };
            let line = if lock.why.is_empty() {
                who.to_owned()
            } else {
                format!("{who}: {}", lock.why)
            };
            body = body.push(
                row![
                    enz_icon("triangle-alert")
                        .size(f32::from(shell.metrics.icon))
                        .tint_theme_accent()
                        .into_element(),
                    enz_text(line).size_px(font).into_element()
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
            );
        }
        let blocked = !locks.is_empty();
        if let Some((pending, at)) = &shell.confirm_deadline
            && pending == action
            && !blocked
            && shell.confirm_inhibitors.is_some()
        {
            let seconds = at
                .saturating_duration_since(std::time::Instant::now())
                .as_secs();
            let verb = match action {
                Action::PowerOff => tr("shell-powering-off"),
                Action::Restart => tr("shell-restarting"),
                _ => tr("shell-logging-out"),
            };
            body = body.push(
                enz_text(
                    tr!("shell-in-s", "arg0" => verb.to_owned(), "arg1" => format!("{:}", seconds)),
                )
                .size_px(font)
                .into_element(),
            );
        }
        let (label, go) = match action {
            Action::PowerOff if blocked => (tr("shell-power-off-anyway"), Action::PowerOffAnyway),
            Action::Restart if blocked => (tr("shell-restart-anyway"), Action::RestartAnyway),
            Action::LogOut if blocked => (tr("shell-log-out-anyway"), Action::LogOut),
            other => (tr("shell-confirm"), other.clone()),
        };
        body = body.push(
            row![
                enz_button(label, Message::SystemAction(go))
                    .enabled(!shell.system_queue.busy(Lane::Power))
                    .into_element(),
                enz_button(tr("shell-cancel"), Message::CancelConfirm)
                    .kind(ButtonKind::Quiet)
                    .into_element()
            ]
            .spacing(10),
        );
    } else if shell.power_menu {
        let enabled = shell.system.power && !shell.system_queue.busy(Lane::Power);
        let theme = shell.window_tokens(shell.control_center);
        let tile = |icon: &'static str,
                    label: &'static str,
                    id: &'static str,
                    press: Message,
                    enabled: bool,
                    height: f32| {
            container(enzimos_shell::control_tile::action_tile(
                icon, label, press, id, &theme, enabled, font,
            ))
            .width(Length::Fill)
            .height(height)
            .into()
        };
        let gap = enzimos_shell::control_layout::GAP;
        let small = 84.0;
        let mut entries = column![
            iced::widget::Row::from_vec(vec![
                tile(
                    "lock-keyhole",
                    enzimos_shell::i18n::tr("shell-lock"),
                    "power-lock",
                    Message::SystemAction(Action::Lock),
                    lock_ready,
                    small
                ),
                tile(
                    "moon",
                    enzimos_shell::i18n::tr("shell-suspend"),
                    "power-suspend",
                    Message::SystemAction(Action::Suspend),
                    enabled,
                    small
                ),
                tile(
                    "log-out",
                    tr("shell-log-out-2"),
                    "power-log-out",
                    Message::Confirm(Action::LogOut),
                    enabled,
                    small
                ),
            ])
            .spacing(gap),
            iced::widget::Row::from_vec({
                let mut row = vec![
                    tile(
                        "rotate-cw",
                        enzimos_shell::i18n::tr("shell-restart"),
                        "power-restart",
                        Message::Confirm(Action::Restart),
                        enabled,
                        small,
                    ),
                    tile(
                        "power",
                        tr("shell-power-off-3"),
                        "power-off",
                        Message::Confirm(Action::PowerOff),
                        enabled,
                        small,
                    ),
                ];
                // Only where the OS can open a greeter beside this session.
                if shell.switch_user {
                    row.insert(
                        0,
                        tile(
                            "users",
                            tr("shell-switch-user"),
                            "power-switch-user",
                            Message::SwitchUser,
                            enabled,
                            small,
                        ),
                    );
                }
                row
            })
            .spacing(gap),
        ]
        .spacing(gap);
        if !shell.system.power {
            entries = entries.push(
                enz_text(tr(
                    "shell-power-actions-are-disabled-in-this-nested-preview",
                ))
                .size_px((font - 1.0).max(10.0))
                .muted_on(p.surface)
                .wrap(true)
                .into_element(),
            );
        }
        body = body.push(entries);
    } else if shell.accessibility_menu {
        body = body.push(shell.accessibility_menu());
    } else if let Some(page) = tray_page {
        body = body.push(page);
    } else {
        body = body.push(controls(shell));
        if let Some(list) = privacy_list(shell) {
            body = body.push(list);
        }
        let tray = shell.tray_button();
        if let Some(actions) = actions_row.take() {
            let mut foot = row![].spacing(8).align_y(iced::Alignment::Center);
            if let Some(battery) = &shell.system.battery {
                foot = foot.push(if tray.is_some() {
                    enzui_widgets::tooltip::enz_tooltip(
                        battery_line(shell, battery, format!("{}%", battery.percent)),
                        battery_summary(battery),
                        iced::widget::tooltip::Position::Top,
                    )
                } else {
                    battery_line(shell, battery, battery_summary(battery))
                });
            }
            if let Some(tray) = tray {
                foot = foot.push(tray);
            }
            body = body.push(foot.push(actions));
        }
    }
    if let Some(actions) = actions_row {
        body = body.push(actions);
    }
    if let Some(notice) = shell.setup_errors.message() {
        body = body.push(enz_text(notice).size_px(font).wrap(true).into_element());
    }
    if shell.system.platform.as_ref().is_some_and(|platform| {
        !platform.system1 && (platform.enzimos || platform.system1_advertised)
    }) {
        body = body.push(
            enz_text(if shell.system.drives.is_none() {
                tr("shell-drives-unavailable-now")
            } else {
                tr("shell-the-enzimos-system-service-is-not-available")
            })
            .size_px(font)
            .wrap(true)
            .into_element(),
        );
    }
    let body = container(body.width(Length::Fill)).id("control-body-extent");
    // An app's menu scrolls by itself, below the way back.
    let body: Element<'_, Message> = if tray_page_shown(shell) {
        container(body)
            .padding(enzimos_shell::panel_style::INSET)
            .into()
    } else {
        enz_scroll_view(body)
            .inset(enzimos_shell::panel_style::INSET)
            .scrollbar_tokens(shell.tokens().scrollbar)
            .backdrop(p.surface)
            .into_element()
    };
    let content = iced::widget::mouse_area(
        container(body)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .on_press(Message::RegionInterior);
    let bottom = shell.bar == enzimos_shell::settings::BarEdge::Bottom;
    let island = matches!(
        shell.control_attachment,
        enzimos_shell::reveal::Attachment::Island { .. }
    );
    let join = shell.control_attachment.join(radius);
    let panel = container(content)
        .padding(iced::Padding {
            left: left_inset,
            right: right_inset,
            top: if island {
                if bottom { 0.0 } else { join }
            } else if bottom {
                radius
            } else {
                0.0
            },
            bottom: if island {
                if bottom { join } else { 0.0 }
            } else if bottom {
                0.0
            } else {
                radius
            },
        })
        .width(Length::Fill)
        .height(Length::Fill);
    // Mounted on every frame, open or not, so opening a menu keeps the
    // panel's scroll position.
    enz_optional_point_context_menu_host(
        panel,
        shell
            .control_menu
            .as_ref()
            .map(|menu| (&menu.model, &menu.state)),
        Message::ControlMenu,
    )
    .label(tr("shell-control-options"))
    .into_element()
}

pub(super) struct TileMenu {
    action: QuickAction,
    model: MenuModel,
    state: ContextMenuState,
}

impl TileMenu {
    pub(super) fn rows(shell: &Shell, action: QuickAction) -> Option<MenuModel> {
        let check = |on: bool| {
            if on {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            }
        };
        match action {
            QuickAction::Tiling => {
                let snapshot = shell.snapshot.as_ref()?;
                let default = shell.desired_settings.tiling.unwrap_or(false);
                let own = shell
                    .desired_settings
                    .desktop_tiling
                    .get(&snapshot.workspace)
                    .copied();
                Some(MenuModel::new(vec![
                    MenuEntryModel::command("desktop-tile", tr("shell-tile-this-desktop"))
                        .icon("panels-top-left")
                        .check(check(snapshot.tiling)),
                    MenuEntryModel::command("desktop-float", tr("shell-float-this-desktop"))
                        .icon("app-window")
                        .check(check(!snapshot.tiling)),
                    MenuEntryModel::command("desktop-default", tr("shell-follow-the-default-here"))
                        .description(if default {
                            tr("shell-the-default-tiles")
                        } else {
                            tr("shell-the-default-floats")
                        })
                        .enabled(own.is_some()),
                    MenuEntryModel::separator("default-rule"),
                    MenuEntryModel::command("default-tile", tr("shell-tile-all-desktops"))
                        .description(tr("shell-by-default-desktops-set-here-keep-their-own"))
                        .check(check(default)),
                    MenuEntryModel::command("default-float", tr("shell-float-all-desktops"))
                        .description(tr("shell-by-default-desktops-set-here-keep-their-own"))
                        .check(check(!default)),
                ]))
            }
            _ => None,
        }
    }

    pub(super) fn message(shell: &Shell, action: QuickAction, id: &EntryId) -> Option<Message> {
        let rows = Self::rows(shell, action)?;
        if !rows
            .entry(id)
            .is_some_and(enzui_core::menu_model::MenuEntryModel::is_enabled)
        {
            return None;
        }
        match (action, id.as_str()) {
            (QuickAction::Tiling, "desktop-tile") => Some(Message::Tiling(true)),
            (QuickAction::Tiling, "desktop-float") => Some(Message::Tiling(false)),
            (QuickAction::Tiling, "desktop-default") => Some(Message::TilingFollowDefault),
            (QuickAction::Tiling, "default-tile") => Some(Message::TilingDefault(true)),
            (QuickAction::Tiling, "default-float") => Some(Message::TilingDefault(false)),
            _ => None,
        }
    }

    pub(super) fn open(shell: &Shell, action: QuickAction, at: iced::Point) -> Option<Self> {
        let model = Self::rows(shell, action).filter(MenuModel::has_focusable)?;
        let mut state = ContextMenuState::closed();
        state.open(InvocationKind::Pointer(MenuPoint::new(at.x, at.y)));
        Some(Self {
            action,
            model,
            state,
        })
    }
}

impl Shell {
    pub(crate) fn control_menu_event(&mut self, event: ContextMenuEvent) -> iced::Task<Message> {
        let Some(menu) = self.control_menu.as_mut() else {
            return iced::Task::none();
        };
        let action = menu.action;
        let activated = apply_event(&mut menu.model, &mut menu.state, &event);
        if !menu.state.is_open() {
            self.control_menu = None;
        }
        match activated.and_then(|id| TileMenu::message(self, action, &id)) {
            Some(message) => self.update(message),
            None => iced::Task::none(),
        }
    }
}

#[cfg(test)]
#[test]
fn a_click_opens_an_area_and_a_held_press_switches_it() {
    let mut shell = crate::shell_tests::controls_shell();
    shell.control_visible = true;
    shell.system.system_writes = true;
    shell.system.bluetooth = Some(true);
    shell.system.network.wifi_present = true;
    shell.system.network.wifi_enabled = Some(true);
    for shape in [Shape::Compact, Shape::Pill, Shape::Triple, Shape::Wide] {
        for action in [QuickAction::Network, QuickAction::Bluetooth] {
            std::sync::Arc::make_mut(&mut shell.desired_settings.controls).set_shape(action, shape);
            assert!(info(&shell, action).opens);
        }
        assert!(matches!(
            held(&shell, QuickAction::Network),
            Some(Message::Confirm(Action::Wifi(false)))
        ));
        assert!(matches!(
            held(&shell, QuickAction::Bluetooth),
            Some(Message::SystemAction(Action::Bluetooth(false)))
        ));
    }
    assert!(!info(&shell, QuickAction::Tiling).opens);
    let _ = shell.update(Message::ControlDetails(Some(QuickAction::Bluetooth)));
    assert!(shell.control_details_open);
    let _ = shell.update(Message::SystemAction(Action::Bluetooth(false)));
    assert!(shell.control_details_open);
    assert!(switch(&shell, QuickAction::Bluetooth).unwrap().busy);
    assert!(held(&shell, QuickAction::Bluetooth).is_none());
}
