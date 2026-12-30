use super::{AppMessage as Message, Message as Plugin, SettingsApp, message, runtime_available};
use enzimos_shell::{
    dock::{Material, Style, Visibility},
    i18n::tr,
    settings_catalog::find_section,
};
use enzui_widgets::{
    card::enz_card,
    enz_text,
    keyboard_capture::keyboard_capture,
    pressable::{PressableStyle, enz_pressable},
    responsive::enz_responsive,
    toggle::enz_toggle,
};
use iced::{
    Alignment, Border, Color, Element, Length, Padding,
    keyboard::{Key, key::Named},
    widget::{Space, column, container, row},
};
type El<'a> = Element<'a, Message>;

pub(super) fn icon(key: &str) -> &'static str {
    match key {
        "icon_size" => "maximize-2",
        "spacing" => "unfold-horizontal",
        "radius" => "square-round-corner",
        "margin" => "move-vertical",
        "material" => "layers",
        "position" => "panel-bottom",
        "visibility" => "eye-off",
        "indicator" => "ellipsis",
        "current_desktop" => "layout-panel-top",
        "hover_previews" => "picture-in-picture",
        "overview" => "layers-2",
        "applications" => "layout-grid",
        _ => "app-window",
    }
}

impl SettingsApp {
    pub(in crate::settings_app) fn dock_settings(&self) -> Option<El<'_>> {
        let (record, package) = self.plugins.dock()?;
        let rows = |keys: &[&str]| self.plugin_config_rows(record, package, !self.closing, Some(keys));
        let heading = |label| {
            enz_text(tr(label))
                .size_px(self.text_px(17.0))
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .into_element()
        };
        fn card(body: El<'_>) -> El<'_> {
            enz_card(body).padding([8, 16]).into_element()
        }
        if let Some(route) = self.subpage() {
            let back = enzui_widgets::toolbar_icon::enz_toolbar_icon(
                "navigation.back",
                Message::LeaveSubpage,
            )
            .aria_label(tr("shell-back"))
            .id("settings-subpage-back".into())
            .into_element();
            let title = if route == "dock/material"
                && self.plugins.dock_joins_frame(record, &self.settings)
            {
                "shell-style"
            } else {
                find_section(route)?.label
            };
            let header = row![back, heading(title)]
                .spacing(6)
                .align_y(Alignment::Center);
            let mut page = column![header].spacing(20);
            page = match route {
                "dock/show_running" => page
                    .push(
                        self.section_card(rows(&["show_running", "current_desktop", "hover_previews"]))
                            .title(tr("shell-apps"))
                            .into_element(),
                    )
                    .push(
                        self.section_card(rows(&["overview", "applications"]))
                            .title(tr("dock-buttons"))
                            .into_element(),
                    ),
                "dock/material" => page.push(card(
                    rows(&["material", "indicator", "active_background", "highlight_radius"]).into(),
                )),
                "dock/visibility" => page.push(card(rows(&["visibility"]).into())),
                "dock/position" => page.push(card(rows(&["position"]).into())),
                _ => return None,
            };
            return Some(page.into());
        }
        let on = self.plugins.dock_enabled(record);
        let id = record.id().to_owned();
        let toggle = enz_toggle(on, "", move |value| message(Plugin::Enable(id.clone(), value)))
            .enabled(!self.closing && (on || runtime_available()))
            .aria_label(tr("dock-show"))
            .id("control-dock/enabled".into())
            .into_element();
        let head = row![
            heading("shell-style"),
            Space::new().width(Length::Fill),
            enz_text(tr("dock-show")).into_element(),
            toggle
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let mut page = column![self.mark_setting("dock/enabled", head)].spacing(12);
        let config = |key| self.plugins.config(record, key);
        let link = |key, route, label, value| {
            crate::settings_app::settings_row(tr(label))
                .icon(icon(key))
                .action(value, Message::Section(route))
                .id(format!("open-{route}").into())
                .into_element()
        };
        let position = self.plugins.dock_position(record, self.settings.bar);
        let mut behavior = column![link(
            "position",
            "dock/position",
            "shell-position",
            position.label()
        )]
        .spacing(4);
        if position.shows_setting("style", false) {
            let style = serde_json::from_value(config("style")).unwrap_or_default();
            let material = serde_json::from_value::<Material>(config("material")).unwrap_or_default();
            let visibility = serde_json::from_value::<Visibility>(config("visibility")).unwrap_or_default();
            page = page
                .push(self.mark_setting("dock/style", self.dock_shapes(style)))
                .push(card(
                    rows(&["icon_size", "spacing", "radius", "margin"]).into(),
                ))
                .push(card(
                    if self.plugins.dock_joins_frame(record, &self.settings) {
                        rows(&["indicator", "active_background", "highlight_radius"]).into()
                    } else {
                        link(
                            "material",
                            "dock/material",
                            "dock-background",
                            material.label(),
                        )
                    },
                ));
            let hide = match visibility {
                Visibility::Never => tr("shell-never"),
                Visibility::Desktop => tr("shell-automatic"),
                _ => visibility.label(),
            };
            behavior = behavior.push(link("visibility", "dock/visibility", "dock-hide", hide));
        }
        behavior = behavior.push(link(
            "show_running",
            "dock/show_running",
            "dock-app-buttons",
            tr("dock-pinned-open"),
        ));
        Some(
            column![
                page,
                self.section_card(behavior)
                    .title(tr("shell-behavior"))
                    .into_element()
            ]
            .spacing(18)
            .into(),
        )
    }

    fn dock_shapes(&self, selected: Style) -> El<'_> {
        enz_responsive(move |size| {
            let cols = if size.width > 640.0 { 4 } else { 2 };
            let mut grid = column![].spacing(12);
            for (r, group) in Style::ALL.chunks(cols).enumerate() {
                let mut line = row![].spacing(12);
                for (c, &style) in group.iter().enumerate() {
                    let label = match style {
                        Style::Desktop => tr("shell-automatic"),
                        Style::Island => tr("shell-floating"),
                        Style::Panel => tr("dock-along-edge"),
                        Style::Minimal => style.label(),
                    };
                    let drawing = container(shape_drawing(style.key(), self.tokens().palette))
                        .height(62)
                        .width(Length::Fill)
                        .clip(true);
                    let button = enz_pressable(
                        column![
                            drawing,
                            enz_text(label).size_px(self.text_px(13.0)).into_element()
                        ]
                        .spacing(10)
                        .align_x(Alignment::Center)
                        .width(Length::Fill)
                        .into(),
                        message(Plugin::DockShape(style.key())),
                    )
                    .style(PressableStyle::Card)
                    .selected(selected == style)
                    .selectable(true)
                    .padding(10)
                    .width(Length::Fill)
                    .aria_label(label)
                    .id(format!("dock-shape-{}", style.key()).into())
                    .into_element();
                    let index = r * cols + c;
                    let tile = keyboard_capture(button, move |key, modifiers| {
                        if !modifiers.is_empty() {
                            return None;
                        }
                        let n = Style::ALL.len();
                        let step = cols.min(n - 1);
                        let next = match key {
                            Key::Named(Named::ArrowRight) => index + 1,
                            Key::Named(Named::ArrowLeft) => index + n - 1,
                            Key::Named(Named::ArrowDown) => index + if cols == n { 1 } else { step },
                            Key::Named(Named::ArrowUp) => index + n - if cols == n { 1 } else { step },
                            _ => return None,
                        };
                        Some(message(Plugin::DockShape(Style::ALL[next % n].key())))
                    });
                    line = line.push(container(tile).width(Length::FillPortion(1)));
                }
                grid = grid.push(line);
            }
            grid
        })
        .height(Length::Shrink)
        .into()
    }
}
fn block<'a>(width: impl Into<Length>, height: f32, color: Color, radius: f32) -> El<'a> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
fn shape_drawing<'a>(shape: &str, palette: enzui_theme::Palette) -> El<'a> {
    let icon = |color| block(12.0, 12.0, color, 3.5);
    let icons = row![
        icon(Color::from_rgb8(0x3B, 0x82, 0xF6)),
        icon(Color::from_rgb8(0xF5, 0x9E, 0x0B)),
        icon(Color::from_rgb8(0x22, 0xA5, 0x5E)),
        icon(Color::from_rgb8(0xEF, 0x44, 0x44)),
    ]
    .spacing(6);
    let surface = palette.surface_elevated;
    let edge = palette.border_strong;
    let holder = |radius: iced::border::Radius, padding: Padding, width: Length| {
        move |icons: iced::widget::Row<'a, Message>| -> El<'a> {
            container(icons)
                .width(width)
                .align_x(Alignment::Center)
                .padding(padding)
                .style(move |_| container::Style {
                    background: Some(surface.into()),
                    border: Border {
                        radius,
                        width: 1.0,
                        color: edge,
                    },
                    ..Default::default()
                })
                .into()
        }
    };
    let (dock, bottom): (El<'a>, f32) = match shape {
        "island" => (
            holder(999.0.into(), Padding::from([5, 10]), Length::Shrink)(icons),
            7.0,
        ),
        "panel" => (
            holder(0.0.into(), Padding::from([5, 10]), Length::Fill)(icons),
            0.0,
        ),
        "minimal" => (icons.into(), 9.0),
        _ => {
            let pill = |width: f32| block(width, 7.0, surface, 999.0);
            let bar = row![
                pill(20.0),
                Space::new().width(Length::Fill),
                pill(26.0),
                Space::new().width(Length::Fill),
                pill(20.0),
            ]
            .padding([5, 6]);
            let dock = holder(999.0.into(), Padding::from([5, 10]), Length::Shrink)(icons);
            let both = column![bar, Space::new().height(Length::Fill), dock].align_x(Alignment::Center);
            (both.into(), 7.0)
        }
    };
    let ground = if palette.is_dark() {
        Color::from_rgb8(0x35, 0x66, 0xA8)
    } else {
        Color::from_rgb8(0xB4, 0xD0, 0xFA)
    };
    container(dock)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(Padding::ZERO.bottom(bottom))
        .clip(true)
        .style(move |_| container::Style {
            background: Some(ground.into()),
            border: Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
