use super::{Message, SettingsApp};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzimos_shell::{
    desktop_preferences::OptionKey,
    settings::{BarEdge, Change, Metric, SidebarEdge},
    settings_catalog::{self, Category, SearchDestination},
    shell_style::{IslandOption, ShellStyle},
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    icon::enz_icon,
    pressable::{PressableStyle, enz_pressable},
    scroll_view::enz_scroll_view,
    text::{TextSize, enz_text},
};
use iced::{
    Element, Length,
    widget::{Column, Space, column, container, row},
};

const FRAME_SIZES: [Metric; 4] = [Metric::Frame, Metric::Radius, Metric::Bar, Metric::Rail];

impl SettingsApp {
    fn metric_fields<'a>(&'a self, metrics: &[Metric]) -> Element<'a, Message> {
        let mut fields = column![].spacing(2);
        for &metric in metrics {
            let key = settings_catalog::find(&format!("sizing/{}", metric.key()))
                .expect("the settings catalog contains each built-in setting")
                .route;
            let (min, max) = metric.bounds();
            fields = fields.push(self.number_setting(
                key,
                self.settings.metrics.get(metric).into(),
                min.into(),
                max.into(),
                " px",
                move |value| Message::Change(Change::Metric(metric, value as u16)),
            ));
        }
        fields.into()
    }
    fn text_size_setting(&self) -> Element<'_, Message> {
        use enzimos_shell::settings::TextStep;
        let selected = TextStep::nearest(self.settings.metrics.text);
        self.choice_setting(
            "sizing/text_size",
            selected.description(),
            TextStep::ALL
                .into_iter()
                .map(|step| {
                    (
                        step.description().into(),
                        Message::Change(Change::Metric(Metric::Text, step.px())),
                    )
                })
                .collect(),
        )
    }
    fn inspected_shell_style(&self) -> ShellStyle {
        match self.highlighted {
            Some(key) if key.starts_with("appearance/islands_") => ShellStyle::Islands,
            Some(
                "sizing/frame_width"
                | "sizing/corner_radius"
                | "sizing/bar_height"
                | "sizing/sidebar_width",
            ) => ShellStyle::Frame,
            _ => self.settings.shell_style,
        }
    }
    fn appearance_page<'a>(&'a self, body: Column<'a, Message>) -> Column<'a, Message> {
        let tab = self.tab(Category::Appearance).unwrap_or_default();
        let mut content = column![].spacing(32);
        match tab {
            "appearance/theme" => {
                content = content.push(self.theme_settings());
                if self.wallpaper.supported {
                    content = content.push(
                        self.section_card_for("wallpaper/source", self.wallpaper_settings())
                            .title(tr("shell-wallpaper"))
                            .description(tr("shell-choose-the-background-for-this-desktop"))
                            .into_element(),
                    );
                }
            }
            "appearance/corners" => content = content.push(self.shape_settings()),
            "sizing/text_size" => {
                content = content
                    .push(
                        self.section_card_for(
                            "sizing/text_size",
                            column![
                                self.text_size_setting(),
                                self.icon_theme_setting(),
                                self.metric_fields(&[Metric::Icon]),
                                self.typography_preview(),
                            ]
                            .spacing(2),
                        )
                        .title(tr("shell-text-icons"))
                        .description(tr(
                            "shell-scales-every-text-size-the-desktop-draws-from-captions-to-headings",
                        ))
                        .into_element(),
                    )
                    .push(
                        self.section_card_for("fonts/ui", self.font_settings())
                            .title(tr("shell-fonts"))
                            .description(tr(
                                "shell-typefaces-and-weight-shared-by-the-desktop-and-enzui-applications",
                            ))
                            .into_element(),
                    );
            }
            "appearance/app_style" => content = content.push(self.app_style_settings()),
            _ => content = content.push(self.lock_clock_settings()),
        }
        body.push(
            column![
                self.tab_bar(Category::Appearance),
                enzui_widgets::keyed_column::keyed_column(vec![(tab.to_owned(), content.into())]),
            ]
            .spacing(24),
        )
    }
    /// The sizes of `style` in one line, for the folded card.
    fn shell_sizes(&self, style: ShellStyle) -> String {
        let sizes: Vec<(String, u16)> = match style {
            ShellStyle::Frame => FRAME_SIZES
                .map(|metric| {
                    (
                        format!("sizing/{}", metric.key()),
                        self.settings.metrics.get(metric),
                    )
                })
                .into(),
            ShellStyle::Islands => IslandOption::ALL
                .into_iter()
                .map(|key| {
                    (
                        format!("appearance/islands_{}", key.key()),
                        self.settings.islands.get(key),
                    )
                })
                .chain([(
                    "appearance/islands_fullscreen_padding".into(),
                    self.settings.sidebar_behavior.fullscreen_padding,
                )])
                .collect(),
        };
        sizes
            .into_iter()
            .filter_map(|(route, size)| {
                Some(format!(
                    "{} {size}\u{a0}px",
                    settings_catalog::find(&route)?.title()
                ))
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
    fn shell_settings(&self) -> Element<'_, Message> {
        let inspected = self.inspected_shell_style();
        let details = match inspected {
            ShellStyle::Frame => self.metric_fields(&FRAME_SIZES),
            ShellStyle::Islands => {
                let mut fields = column![self.switch_setting(
                    "appearance/islands_joined_bar",
                    self.settings.islands.joined_bar,
                    |joined| Message::Change(Change::IslandsJoinedBar(joined)),
                )]
                .spacing(2);
                for key in IslandOption::ALL {
                    let route =
                        settings_catalog::find(&format!("appearance/islands_{}", key.key()))
                            .expect("the settings catalog contains each built-in setting")
                            .route;
                    let (min, max) = key.bounds();
                    fields = fields.push(self.number_setting(
                        route,
                        self.settings.islands.get(key).into(),
                        min.into(),
                        max.into(),
                        " px",
                        move |value| Message::Change(Change::Island(key, value as u16)),
                    ));
                }
                fields = fields.push(self.number_setting(
                    "appearance/islands_fullscreen_padding",
                    self.settings.sidebar_behavior.fullscreen_padding.into(),
                    0,
                    enzimos_shell::sidebar_preferences::Preferences::MAX_PADDING.into(),
                    " px",
                    |value| Message::Change(Change::FullscreenPadding(value as u16)),
                ));
                fields.into()
            }
        };
        let explanation = if inspected != self.settings.shell_style {
            tr("shell-inactive-style-settings-select-this-style-above-to-apply-them")
        } else if inspected == ShellStyle::Frame {
            tr("shell-a-continuous-desktop-frame-with-joined-panels-sizes-are-logical-pixels")
        } else if self.settings.islands.joined_bar {
            tr("shell-one-connected-floating-bar-with-clear-space-around-it-sizes-are-logical-pixe")
        } else {
            tr("shell-separate-floating-pills-with-clear-space-around-them-sizes-are-logical-pixel")
        };
        let mut style = column![self.shell_style_choices()].spacing(8);
        if !self.islands_supported {
            style = style.push(
                container(
                    enz_text(tr("shell-islands-requires-a-newly-prepared-native-shell-existing-desktops-are-not-res"))
                        .size(TextSize::Caption)
                        .muted_on(self.tokens().palette.surface),
                )
                .padding([0, 12]),
            );
        }
        let (sizes_route, sizes_title) = match inspected {
            ShellStyle::Frame => ("sizing/frame_width", tr("shell-frame-size")),
            ShellStyle::Islands => ("appearance/islands_height", tr("shell-islands-size")),
        };
        let open = self.shell_sizes_open;
        let mut sizes = column![
            crate::settings_app::settings_row(sizes_title)
                .icon("ruler")
                .subtitle(if open {
                    explanation.to_owned()
                } else {
                    format!("{explanation}\n{}", self.shell_sizes(inspected))
                })
                .subtitle_wrap(true)
                .disclosure(open, Message::ShellSizes(!open))
                .id("shell-sizes".into())
                .into_element()
        ]
        .spacing(2);
        if open {
            let reset = row![
                Space::new().width(Length::Fill),
                enz_button(
                    enzimos_shell::tr!("shell-reset-2", "arg0" => enzimos_shell::i18n::argument(&(inspected.label()))),
                    Message::Change(if inspected == ShellStyle::Frame {
                        Change::ResetFrameSizing
                    } else {
                        Change::ResetIslandSizing
                    }),
                )
                .id("shell-style-reset".into())
                .kind(ButtonKind::Quiet)
                .icon("rotate-ccw")
                .enabled(!self.closing)
                .into_element(),
            ];
            sizes = sizes
                .push(details)
                .push(container(reset).padding(iced::Padding::ZERO.top(12.0)));
        }
        column![
            self.section_card_for("appearance/shell_style", style)
                .title(tr("shell-shell-style"))
                .description(tr(
                    "shell-choose-the-desktop-s-shape-illustrations-use-your-current-sizing"
                ))
                .into_element(),
            self.section_card_for("shell/chrome_color", self.chrome_settings())
                .title(tr("shell-color-shadows"))
                .into_element(),
            self.section_card_for(sizes_route, sizes).into_element(),
        ]
        .spacing(32)
        .into()
    }
    fn chrome_settings(&self) -> Element<'_, Message> {
        use enzimos_shell::chrome_style::{
            Change as ChromeChange, ChromeColor, GLASS_BENDING, GLASS_BENDING_DEFAULT, GLASS_BLUR,
            GLASS_HIGHLIGHT, GLASS_HIGHLIGHT_DEFAULT, GLASS_TINT, OPACITY,
        };
        let islands = self.settings.shell_style == ShellStyle::Islands;
        let (bar_shadow_max, panel_shadow_max) = if islands {
            (
                enzimos_shell::desktop_frame::ISLAND_SHADOW_MAX,
                enzimos_shell::reveal::ISLAND_PANEL_SHADOW_MAX,
            )
        } else {
            (4, 4)
        };
        let style = self.settings.chrome;
        let change = |value: ChromeChange| Message::Change(Change::Chrome(value));
        let color = self.choice_setting(
            "shell/chrome_color",
            style.color.label(),
            [
                ChromeColor::Theme,
                ChromeColor::Accent,
                ChromeColor::Custom(style.custom_color()),
            ]
            .into_iter()
            .map(|color| (color.label().into(), change(ChromeChange::Color(color))))
            .collect(),
        );
        let custom = {
            let route = "shell/chrome_custom";
            let entry = settings_catalog::find(route)
                .expect("the settings catalog contains each built-in setting");
            let color = enzimos_shell::theme_palette::rgb(style.custom_color());
            let edit = super::theme_settings::edit(super::theme_settings::Edit::ChromeCustom);
            self.mark_setting(
                route,
                crate::settings_app::settings_row(entry.title())
                    .icon(settings_catalog::icon(route).unwrap_or(""))
                    .id_prefix(format!("control-{route}"))
                    .control(
                        row![
                            enz_text(enzimos_shell::theme_palette::hex(color))
                                .tone(enzui_widgets::text::TextTone::Muted)
                                .into_element(),
                            enzui_widgets::color_swatch::enz_color_swatch(color, edit)
                                .size(26.0)
                                .radius(13.0)
                                .aria_label(entry.title())
                                .id_prefix("shell-chrome-custom")
                                .enabled(self.controls_live())
                                .into_element(),
                        ]
                        .spacing(10)
                        .align_y(iced::Alignment::Center),
                    )
                    .into_element(),
            )
        };
        let material = self.choice_setting(
            "shell/material",
            if self.settings.panel_glass == 0 {
                tr("shell-material-solid")
            } else {
                tr("shell-frosted-glass-2")
            },
            vec![
                (
                    tr("shell-material-solid").into(),
                    Message::Change(Change::PanelGlass(0)),
                ),
                (
                    tr("shell-frosted-glass-2").into(),
                    Message::Change(Change::PanelGlass(1)),
                ),
            ],
        );
        let glass = islands && self.settings.panel_glass != 0;
        let own = enzimos_shell::reveal::chrome_material(self.settings.panel_glass).map(|material| {
            enzimos_shell::surface_input::shell_material(material, self.settings.light)
        });
        let percent = |value: f32, (min, max): (u8, u8)| {
            ((value * 100.0).round() as i32).clamp(i32::from(min), i32::from(max))
        };
        let opacity = self.number_setting(
            "shell/chrome_opacity",
            style.opacity.into(),
            OPACITY.0.into(),
            OPACITY.1.into(),
            "%",
            move |value| change(ChromeChange::Opacity(value as u8)),
        );
        let tint = self.number_setting(
            "shell/glass_tint",
            style.glass_tint.map_or_else(
                || percent(own.map_or(0.45, |own| own.tint_opacity), GLASS_TINT),
                i32::from,
            ),
            GLASS_TINT.0.into(),
            GLASS_TINT.1.into(),
            "%",
            move |value| change(ChromeChange::GlassTint(Some(value as u8))),
        );
        let blur = self.number_setting(
            "shell/glass_blur",
            style.glass_blur.map_or_else(
                || {
                    (own.map_or(0.0, |own| own.blur_sigma).round() as i32)
                        .clamp(GLASS_BLUR.0.into(), GLASS_BLUR.1.into())
                },
                i32::from,
            ),
            GLASS_BLUR.0.into(),
            GLASS_BLUR.1.into(),
            "px",
            move |value| change(ChromeChange::GlassBlur(Some(value as u8))),
        );
        let bending = self.number_setting(
            "shell/glass_bending",
            style.glass_bending.unwrap_or(GLASS_BENDING_DEFAULT).into(),
            GLASS_BENDING.0.into(),
            GLASS_BENDING.1.into(),
            "%",
            move |value| change(ChromeChange::GlassBending(Some(value as u8))),
        );
        let highlight = self.number_setting(
            "shell/glass_highlight",
            style
                .glass_highlight
                .unwrap_or(GLASS_HIGHLIGHT_DEFAULT)
                .into(),
            GLASS_HIGHLIGHT.0.into(),
            GLASS_HIGHLIGHT.1.into(),
            "%",
            move |value| change(ChromeChange::GlassHighlight(Some(value as u8))),
        );
        column![color]
            .push(matches!(style.color, ChromeColor::Custom(_)).then_some(custom))
            .push(islands.then_some(material))
            .push((!glass).then_some(opacity))
            .push(glass.then_some(tint))
            .push(glass.then_some(blur))
            .push(glass.then_some(bending))
            .push(glass.then_some(highlight))
            .push(
                self.choice_setting(
                    "shell/bar_shadow",
                    enzimos_shell::reveal::shadow_level(
                        self.settings.bar_shadow.min(bar_shadow_max),
                    ),
                    (0..=bar_shadow_max)
                        .map(|level| {
                            (
                                enzimos_shell::reveal::shadow_level(level).into(),
                                Message::Change(Change::BarShadow(level)),
                            )
                        })
                        .collect(),
                ),
            )
            .push(
                self.choice_setting(
                    "shell/panel_shadow",
                    enzimos_shell::reveal::shadow_level(
                        self.settings.panel_shadow.min(panel_shadow_max),
                    ),
                    (0..=panel_shadow_max)
                        .map(|level| {
                            (
                                enzimos_shell::reveal::shadow_level(level).into(),
                                Message::Change(Change::PanelShadow(level)),
                            )
                        })
                        .collect(),
                ),
            )
            .spacing(2)
            .into()
    }
    fn bar_settings(&self, enabled: bool) -> Element<'_, Message> {
        let placement = column![
            self.placement_preview(),
            self.choice_setting(
                "shell/bar",
                self.settings.bar.label(),
                BarEdge::ALL
                    .into_iter()
                    .map(|edge| (edge.label().into(), Message::Change(Change::Bar(edge))))
                    .collect(),
            ),
            self.switch_setting(
                "shell/activity_status",
                self.settings.activity_status,
                |enabled| { Message::Change(Change::ActivityStatus(enabled)) }
            ),
        ]
        .spacing(2);
        let sidebar = column![
            self.switch_setting(
                "shell/sidebar_enabled",
                self.settings.sidebar_enabled,
                |enabled| { Message::Change(Change::SidebarEnabled(enabled)) }
            ),
            self.dependent(self.settings.sidebar_enabled, || self.choice_setting(
                "shell/sidebar",
                self.settings.sidebar.label(),
                SidebarEdge::ALL
                    .into_iter()
                    .map(|edge| (edge.label().into(), Message::Change(Change::Sidebar(edge))))
                    .collect(),
            )),
            self.dependent(self.settings.sidebar_enabled, || self.choice_setting(
                "shell/sidebar_pin_scope",
                self.settings.sidebar_pin_scope.label(),
                enzimos_shell::sidebar_preferences::PinScope::ALL
                    .into_iter()
                    .map(|scope| (
                        scope.label().into(),
                        Message::Change(Change::SidebarPinScope(scope))
                    ))
                    .collect(),
            )),
        ]
        .spacing(2);
        let sidebar = if self.inspected_shell_style() == ShellStyle::Islands {
            sidebar.push(self.dependent(self.settings.sidebar_enabled, || {
                self.choice_setting(
                    "appearance/islands_sidebar_behavior",
                    self.settings.sidebar_behavior.visibility.label(),
                    enzimos_shell::sidebar_preferences::Visibility::ALL
                        .into_iter()
                        .map(|mode| {
                            (
                                mode.label().into(),
                                Message::Change(Change::SidebarVisibility(mode)),
                            )
                        })
                        .collect(),
                )
            }))
        } else {
            sidebar
        };
        let mut content = column![
            self.section_card_for("shell/bar", placement)
                .title(tr("shell-placement"))
                .into_element()
        ]
        .spacing(32);
        if self.layout_preview {
            content = content.push(
                self.section_card_for(
                    "bar-layout/items",
                    // No highlight: it shows through the editor only in patches.
                    self.anchor_setting(
                        "bar-layout/items",
                        enzimos_shell::settings_layout::view(
                            &self.settings.layout,
                            self.settings.assistant_bar_button(),
                            &self.plugins.names(),
                            self.tokens(),
                            enabled && !self.resetting_layout,
                            !self.busy && !self.plugins.busy(),
                            &self.layout_drag,
                            Message::Layout,
                        ),
                    ),
                )
                .title(tr("shell-bar-contents"))
                .description(tr(
                    "shell-drag-items-to-arrange-the-bar-or-into-the-tray-below-it-to-hide-them",
                ))
                .into_element(),
            );
        }
        content
            .push(
                self.section_card_for("shell/sidebar_enabled", sidebar)
                    .title(tr("shell-sidebar"))
                    .description(tr("shell-sidebar-description"))
                    .into_element(),
            )
            .push(
                self.section_card(self.assistant_window_line())
                    .title(tr("shell-ai-assistant"))
                    .into_element(),
            )
            .into()
    }
    /// The line that leads to the settings of the Assistant window.
    pub(super) fn assistant_window_line(&self) -> Element<'_, Message> {
        super::settings_row(tr("ai-window-title"))
            .icon("panel-right")
            .action(
                tr(if self.settings.assistant_shown(self.assistant_ai) {
                    "shell-on"
                } else {
                    "shell-off"
                }),
                Message::Section("ai/assistant-window"),
            )
            .id("ai-assistant-window-open".into())
            .into_element()
    }

    /// Settings › AI › Chat › Assistant window.
    pub(super) fn assistant_window_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Message>,
    ) -> iced::widget::Column<'a, Message> {
        let on = self.settings.assistant_shown(self.assistant_ai);
        let needs_ai = (!self.assistant_ai).then(|| {
            super::settings_row(tr("ai-window-needs-ai"))
                .subtitle(tr("ai-window-needs-ai-detail"))
                .subtitle_wrap(true)
                .icon("cpu")
                .control(
                    enz_button(tr("shell-set-up"), Message::Page(Category::Ai))
                        .kind(ButtonKind::Accent)
                        .id("assistant-set-up-ai".into())
                        .into_element(),
                )
                .into_element()
        });
        let corner_button = on
            && self.settings.assistant_entry() == enzimos_shell::settings::AssistantEntry::Corner;
        let rows = column![
            self.dependent(self.assistant_ai, || self.switch_setting(
                "shell/assistant_enabled",
                on,
                |enabled| { Message::Change(Change::AssistantEnabled(enabled)) }
            )),
            self.dependent(on, || self.choice_setting(
                "shell/assistant_entry",
                self.settings
                    .assistant_entry()
                    .label(self.settings.shell_style),
                enzimos_shell::settings::AssistantEntry::ALL
                    .into_iter()
                    .map(|entry| (
                        entry.label(self.settings.shell_style).into(),
                        Message::Change(Change::AssistantEntry(entry))
                    ))
                    .collect(),
            )),
            self.dependent(corner_button, || self.switch_setting(
                "shell/assistant_autohide",
                self.settings.assistant_autohide,
                |hide| Message::Change(Change::AssistantAutohide(hide)),
            )),
            self.dependent(corner_button, || self.choice_setting(
                "shell/assistant_corner",
                self.settings.assistant_corner.label(),
                enzimos_shell::settings::AssistantCorner::ALL
                    .into_iter()
                    .map(|corner| (
                        corner.label().into(),
                        Message::Change(Change::AssistantCorner(corner))
                    ))
                    .collect(),
            )),
            self.dependent(on, || self.choice_setting(
                "shell/assistant_place",
                self.settings.assistant_place.label(),
                enzimos_shell::settings::AssistantPlace::ALL
                    .into_iter()
                    .map(|place| (
                        place.label().into(),
                        Message::Change(Change::AssistantPlace(place))
                    ))
                    .collect(),
            )),
            // Islands have no frame edge for a full-height panel to meet.
            self.dependent(
                on && self.settings.assistant_place
                        == enzimos_shell::settings::AssistantPlace::Corner
                    && self.settings.shell_style == enzimos_shell::shell_style::ShellStyle::Frame,
                || self.switch_setting(
                    "shell/assistant_full_height",
                    self.settings.assistant_full_height,
                    |full| Message::Change(Change::AssistantFullHeight(full))
                )
            ),
            self.dependent(on, || self
                .switch_setting_noted(
                    "ai/assistant-close",
                    self.settings.assistant_close_on_blur,
                    tr("shell-assistant-pinned-exception"),
                    |enabled| Message::Change(Change::AssistantCloseOnBlur(enabled)),
                )),
        ]
        .spacing(2);
        let rows = column![needs_ai, rows].spacing(2);
        body.push(
            self.section_card_for("ai/assistant-window", rows)
                .description(tr(
                    "shell-opens-the-ai-assistant-from-a-button-in-the-bar-or-a-screen-corner",
                ))
                .into_element(),
        )
    }

    fn dock_card(&self) -> Option<Element<'_, Message>> {
        let card = self
            .section_card_for("dock/enabled", self.dock_settings()?)
            .title(tr("shell-dock"));
        Some(if self.dock_route_shown("visibility") {
            card.description(tr("shell-dock-visibility-description"))
                .into_element()
        } else {
            card.into_element()
        })
    }
    fn shell_page<'a>(&'a self, body: Column<'a, Message>, enabled: bool) -> Column<'a, Message> {
        let tab = self.tab(Category::Shell).unwrap_or_default();
        let content = match tab {
            "shell/bar" => Some(self.bar_settings(enabled)),
            "dock/enabled" => self.dock_card(),
            "controls/network" => Some(
                self.section_card_for("controls/network", self.control_editor())
                    .title(tr("shell-quick-controls"))
                    .description(tr("shell-arrange-the-controls-shown-in-control-center"))
                    .into_element(),
            ),
            "plugins/installed" => Some(
                self.section_card_for("plugins/installed", self.plugins_view())
                    .title(tr("shell-plugins"))
                    .description(tr("shell-extensions-that-add-bar-items-and-search-results"))
                    .into_element(),
            ),
            _ => Some(self.shell_settings()),
        };
        body.push(
            column![
                self.tab_bar(Category::Shell),
                enzui_widgets::keyed_column::keyed_column(vec![(
                    tab.to_owned(),
                    column![].push(content).into(),
                )]),
            ]
            .spacing(24),
        )
    }
    // Keyed by catalog route so Windows and Input split one compositor
    // preference set without either page hardcoding the other's rows.
    pub(super) fn compositor_rows(
        &self,
    ) -> std::collections::HashMap<&'static str, Element<'_, Message>> {
        OptionKey::ALL
            .into_iter()
            .map(|key| (Self::compositor_route(key), self.compositor_row(key)))
            .collect()
    }
    fn compositor_route(key: OptionKey) -> &'static str {
        let category = match key {
            OptionKey::StickyKeys
            | OptionKey::SlowKeys
            | OptionKey::BounceKeys
            | OptionKey::ColorFilter => "accessibility",
            _ => "windows",
        };
        settings_catalog::find(&format!("{category}/{}", key.key()))
            .expect("the settings catalog contains each built-in setting")
            .route
    }
    pub(super) fn compositor_row(&self, key: OptionKey) -> Element<'_, Message> {
        let entry = settings_catalog::find(Self::compositor_route(key))
            .expect("the settings catalog contains each built-in setting");
        let value = self.settings.compositor.value(key);
        if key == OptionKey::AnimationRate && !self.motion_supported {
            self.mark_setting(entry.route, crate::settings_app::settings_row(tr("shell-animation-speed"))
                .icon(settings_catalog::icon(entry.route).unwrap_or(""))
                .subtitle(tr("shell-requires-a-current-managed-desktop-this-session-will-not-be-restarted"))
                .subtitle_wrap(true)
                .control(enz_text(format!("{value}%")).into_element())
                .enabled(false).into_element())
        } else if key == OptionKey::AnimationStyle {
            self.choice_setting(
                entry.route,
                enzimos_shell::motion::style_label(value as u8),
                (0..=3)
                    .map(|style| {
                        (
                            enzimos_shell::motion::style_label(style).into(),
                            Message::Change(Change::Compositor(key, i32::from(style))),
                        )
                    })
                    .collect(),
            )
        } else if key == OptionKey::BorderColor {
            use enzimos_shell::desktop_preferences::BorderColor;
            self.choice_setting(
                entry.route,
                BorderColor::from_value(value).label(),
                BorderColor::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, color)| {
                        (
                            color.label().into(),
                            Message::Change(Change::Compositor(key, index as i32)),
                        )
                    })
                    .collect(),
            )
        } else if key == OptionKey::BorderCustom {
            let color = enzimos_shell::theme_palette::rgb(value as u32);
            let edit = super::theme_settings::edit(super::theme_settings::Edit::BorderCustom);
            self.mark_setting(
                entry.route,
                crate::settings_app::settings_row(entry.title())
                    .icon(settings_catalog::icon(entry.route).unwrap_or(""))
                    .id_prefix(format!("control-{}", entry.route))
                    .control(
                        row![
                            enz_text(enzimos_shell::theme_palette::hex(color))
                                .tone(enzui_widgets::text::TextTone::Muted)
                                .into_element(),
                            enzui_widgets::color_swatch::enz_color_swatch(color, edit)
                                .size(26.0)
                                .radius(13.0)
                                .aria_label(entry.title())
                                .id_prefix("windows-border-custom")
                                .enabled(self.controls_live())
                                .into_element(),
                        ]
                        .spacing(10)
                        .align_y(iced::Alignment::Center),
                    )
                    .into_element(),
            )
        } else if key == OptionKey::CapsLock {
            use enzimos_shell::desktop_preferences::CapsLock;
            self.choice_setting(
                entry.route,
                CapsLock::from_value(value).label(),
                CapsLock::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, mode)| {
                        (
                            mode.label().into(),
                            Message::Change(Change::Compositor(key, index as i32)),
                        )
                    })
                    .collect(),
            )
        } else if key == OptionKey::ComposeKey {
            use enzimos_shell::desktop_preferences::ComposeKey;
            self.choice_setting(
                entry.route,
                ComposeKey::from_value(value).label(),
                ComposeKey::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, choice)| {
                        (
                            choice.label().into(),
                            Message::Change(Change::Compositor(key, index as i32)),
                        )
                    })
                    .collect(),
            )
        } else if key == OptionKey::SuperKey {
            use enzimos_shell::desktop_preferences::SuperKey;
            self.choice_setting(
                entry.route,
                SuperKey::from_value(value).label(),
                SuperKey::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, choice)| {
                        (
                            choice.label().into(),
                            Message::Change(Change::Compositor(key, index as i32)),
                        )
                    })
                    .collect(),
            )
        } else if key == OptionKey::LayoutSwitch {
            use enzimos_shell::desktop_preferences::LayoutSwitch;
            self.choice_setting(
                entry.route,
                LayoutSwitch::from_value(value).label(),
                LayoutSwitch::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, mode)| {
                        (
                            mode.label().into(),
                            Message::Change(Change::Compositor(key, index as i32)),
                        )
                    })
                    .collect(),
            )
        } else if key == OptionKey::LeftHanded {
            self.choice_setting(
                entry.route,
                if value != 0 {
                    tr("shell-right")
                } else {
                    tr("shell-left")
                },
                vec![
                    (
                        tr("shell-left").into(),
                        Message::Change(Change::Compositor(key, 0)),
                    ),
                    (
                        tr("shell-right").into(),
                        Message::Change(Change::Compositor(key, 1)),
                    ),
                ],
            )
        } else if key.toggle() {
            self.switch_setting(entry.route, value != 0, move |value| {
                Message::Change(Change::Compositor(key, i32::from(value)))
            })
        } else {
            let (min, max) = key.bounds();
            self.number_setting(
                entry.route,
                value,
                min,
                max,
                match key {
                    // An offset from the device's default speed, not a share of the maximum.
                    OptionKey::PointerSpeed => "",
                    OptionKey::AnimationRate
                    | OptionKey::ScrollSpeed
                    | OptionKey::BorderOpacity
                    | OptionKey::InactiveBorderOpacity
                    | OptionKey::Zoom => "%",
                    OptionKey::RepeatDelay => " ms",
                    OptionKey::RepeatRate => " /s",
                    _ => " px",
                },
                move |value| Message::Change(Change::Compositor(key, value)),
            )
        }
    }
    pub(super) fn desktop_status_note(&self) -> Option<Element<'_, Message>> {
        self.desktop_status.as_ref().map(|error| {
            enz_text(tr!("shell-saved-but-could-not-apply-retrying", "arg0" => error.clone()))
                .into_element()
        })
    }
    fn windows_page<'a>(&'a self, body: Column<'a, Message>) -> Column<'a, Message> {
        let mut rows = self.compositor_rows();
        let mut take = |route: &'static str| {
            rows.remove(route)
                .expect("the settings catalog contains each built-in setting")
        };
        let layout = column![
            self.layout_choices(),
            take("windows/gaps_inner"),
            take("windows/gaps_outer"),
        ]
        .spacing(2);
        let appearance = column![
            self.window_appearance_preview(),
            take("windows/border_size"),
            take("windows/border_color"),
        ]
        .push({
            let custom = take("windows/border_custom");
            (enzimos_shell::desktop_preferences::BorderColor::from_value(
                self.settings.compositor.border_color.into(),
            ) == enzimos_shell::desktop_preferences::BorderColor::Custom)
                .then_some(custom)
        })
        .push(
            column![
                take("windows/border_opacity"),
                take("windows/border_inactive_opacity"),
                take("windows/rounding"),
                take("windows/animations"),
                take("windows/animation_rate"),
                take("windows/animation_style"),
            ]
            .spacing(2),
        )
        .spacing(2);
        let behavior = column![
            take("windows/focus_pointer"),
            take("windows/switcher_all_desktops"),
        ]
        .spacing(2);
        let body = body
            .push(
                self.section_card_for("windows/tiling", layout)
                    .title(tr("shell-tiling-gaps"))
                    .description(tr("shell-gaps-apply-per-window-edge-in-logical-pixels"))
                    .into_element(),
            )
            .push(
                self.section_card_for("windows/border_size", appearance)
                    .title(tr("shell-appearance-motion"))
                    .description(tr("shell-borders-and-corners-drawn-around-application-windows-and-how-they-animate-sp"))
                    .into_element(),
            )
            .push(
                self.section_card_for("windows/focus_pointer", behavior)
                    .title(tr("shell-behavior"))
                    .into_element(),
            );
        match self.desktop_status_note() {
            Some(note) => body.push(note),
            None => body,
        }
    }
    pub(super) fn matching_search_groups(&self) -> Vec<settings_catalog::SearchGroup> {
        if self.filter.trim().is_empty() {
            return Vec::new();
        }
        settings_catalog::search_groups(&self.filter, |category, entry| {
            self.category_available(category)
                && (self.layout_preview || category != Category::Notifications)
                && entry.is_none_or(|entry| {
                    (self.layout_preview || !matches!(entry.page(), "plugins" | "bar-layout"))
                        && (entry.page() != "wallpaper" || self.wallpaper.supported)
                        && (entry.route != "appearance/theme_file" || self.theme_file_shown())
                        && entry
                            .route
                            .strip_prefix("dock/")
                            .is_none_or(|route| self.dock_route_shown(route))
                        && self.route_shown(entry)
                })
        })
    }
    pub(super) fn first_search_destination(&self) -> Option<SearchDestination> {
        self.matching_search_groups()
            .into_iter()
            .next()
            .map(|group| group.destination)
    }
    fn search_results(&self, groups: &[settings_catalog::SearchGroup]) -> Column<'_, Message> {
        const PREVIEW_CONTROLS: usize = 2;
        let mut results = column![
            enz_text(tr("shell-search-results"))
                .size(TextSize::Title2)
                .heading(enzui_core::semantics::HeadingLevel::Page)
                .into_element()
        ]
        .spacing(10);
        if groups.is_empty() {
            return results.push(
                enzui_widgets::status_page::enz_status_page(
                    tr!("shell-no-settings-match", "query" => self.filter.trim().to_owned()),
                )
                .icon("search")
                .description(tr("shell-no-settings-match-hint"))
                .primary_action(
                    enzui_core::Action::new("clear-search", Message::Filter(String::new()))
                        .with_label(tr("shell-clear-settings-search")),
                )
                .primary_action_emphasis(enzui_widgets::action_emphasis::ActionEmphasis::Neutral)
                .id_prefix("settings-search-empty")
                .into_element(),
            );
        }

        let palette = self.tokens().palette;
        let cards = groups.iter().map(|group| {
            let route = group.destination.route();
            let (open, breadcrumb, label) = match group.destination {
                SearchDestination::Page(page) => (
                    Message::Page(page),
                    None,
                    tr!("shell-search-open-page", "page" => group.title.to_owned()),
                ),
                SearchDestination::Section(route) => (
                    Message::RevealSection(route),
                    Some(group.category.title()),
                    tr!("shell-search-open-section", "section" => group.title.to_owned(),
                        "page" => group.category.title().to_owned()),
                ),
            };
            let mut heading = column![
                enz_text(group.title)
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .into_element()
            ].spacing(2);
            if let Some(breadcrumb) = breadcrumb {
                heading = heading.push(
                    enz_text(breadcrumb).size(TextSize::Caption).muted_on(palette.surface).into_element()
                );
            }
            let header = row![
                enz_icon(group.category.icon()).size(18.0).into_element(),
                heading.width(Length::Fill),
                enz_icon("chevron-right").size(16.0).into_element(),
            ]
            .align_y(iced::Alignment::Center)
            .spacing(10);
            let header = enz_pressable(
                container(header).width(Length::Fill).padding([8, 10]).into(),
                open,
            )
            .style(PressableStyle::Row)
            .aria_label(label)
            .id(format!("find-group-{route}").into())
            .into_element();

            let control_row = |entry: settings_catalog::Entry| {
                enz_pressable(
                    container(enz_text(entry.title()).into_element())
                        .width(Length::Fill)
                        .padding([6, 10])
                        .into(),
                    Message::Reveal(entry.route),
                )
                .style(PressableStyle::Row)
                .id(format!("find-setting-{}", entry.route).into())
                .aria_label(entry.title())
                .into_element()
            };
            // The heading already opens a setting that shares its name.
            let shown: Vec<_> = group
                .controls
                .iter()
                .copied()
                .filter(|entry| entry.title() != group.title)
                .collect();
            let mut controls = column![].spacing(2).extend(
                shown.iter().take(PREVIEW_CONTROLS).copied().map(control_row)
            );
            let hidden = shown.len().saturating_sub(PREVIEW_CONTROLS);
            if hidden > 0 {
                let expanded = self.expanded_search_groups.contains(route);
                let (label, accessibility, chevron) = if expanded {
                    (
                        tr("shell-show-less").to_owned(),
                        tr!("shell-search-show-fewer", "group" => group.title.to_owned()),
                        "chevron-up",
                    )
                } else {
                    let count = hidden.to_string();
                    (
                        tr!("shell-show-more-2", "arg0" => count.clone()),
                        tr!("shell-search-show-more", "count" => count, "group" => group.title.to_owned()),
                        "chevron-down",
                    )
                };
                let disclosure = row![
                    enz_text(label).size(TextSize::Caption).muted_on(palette.surface).into_element(),
                    enz_icon(chevron).size(14.0).into_element(),
                ]
                .align_y(iced::Alignment::Center)
                .spacing(6);
                controls = controls.push(
                    enz_pressable(
                        container(disclosure).padding([7, 10]).into(),
                        Message::ToggleSearchGroup(route),
                    )
                    .style(PressableStyle::Row)
                    .aria_label(accessibility)
                    .id(format!("find-more-{route}").into())
                    .into_element(),
                );
                if expanded {
                    controls = controls.extend(
                        shown.iter().copied().skip(PREVIEW_CONTROLS).map(control_row)
                    );
                }
            }
            let card = enzui_widgets::card::enz_card(column![
                header,
                container(controls).padding(iced::Padding::ZERO.left(28.0)),
            ])
            .padding(6)
            .into_element();
            // The preview buttons are positional. Rebuild the card if their
            // destinations change while a pointer or keyboard press is active.
            let mut key = route.to_owned();
            for entry in shown.iter().take(PREVIEW_CONTROLS) {
                key.push('\0');
                key.push_str(entry.route);
            }
            (key, card)
        }).collect();
        results = results.push(enzui_widgets::keyed_column::keyed_column(cards).spacing(10.0));
        results
    }
    pub(super) fn settings_page(
        &self,
        groups: &[settings_catalog::SearchGroup],
    ) -> Element<'_, Message> {
        let enabled = !self.closing;
        let mut body = column![].spacing(32);
        if self.opening {
            body = body.push(enz_text(tr("shell-reading")).into_element());
        } else if !self.filter.trim().is_empty() {
            body = self.search_results(groups);
        } else {
            body = self.page_body(self.page, body, enabled);
        }
        let scroll = enz_scroll_view(
            container(enzui_widgets::keyed_column::keyed_column(vec![(
                format!(
                    "{:?}:{}:{}",
                    self.page,
                    self.subpage().unwrap_or_default(),
                    !self.filter.trim().is_empty()
                ),
                body.into(),
            )]))
            .padding(24)
            .width(Length::Fill),
        )
        .id("settings-scroll".into())
        .scrollbar_tokens(self.tokens().scrollbar)
        .on_vertical_scroll(|_| Message::PageScrolled)
        .initial_offset(iced::widget::scrollable::AbsoluteOffset {
            x: 0.0,
            y: self.navigation.scroll.get().y,
        })
        .publish_translation(self.navigation.scroll.clone())
        .backdrop(self.tokens().palette.background)
        .into_element();
        enzui_widgets::keyed_column::keyed_column(vec![(
            self.navigation.scroll_generation.to_string(),
            scroll,
        )])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// `page` as it opens, laid out ahead of navigation so its desktop
    /// previews are rasterized before it appears. Only pages that draw those
    /// previews are worth the extra layout.
    pub(super) fn prewarmed_page(&self, page: Category) -> Option<Element<'_, Message>> {
        if page == self.page
            || !self.filter.trim().is_empty()
            || !matches!(
                page,
                Category::Appearance
                    | Category::Shell
                    | Category::Windows
                    | Category::Notifications
            )
        {
            return None;
        }
        let body = self.page_body(page, column![].spacing(32), !self.closing);
        let scroll = enz_scroll_view(
            container(enzui_widgets::keyed_column::keyed_column(vec![(
                format!("{page:?}:"),
                body.into(),
            )]))
            .padding(24)
            .width(Length::Fill),
        )
        .id("settings-prewarm".into())
        .scrollbar_tokens(self.tokens().scrollbar)
        .backdrop(self.tokens().palette.background)
        .into_element();
        Some(
            enzui_widgets::keyed_column::keyed_column(vec![(String::new(), scroll)])
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }

    fn page_body<'a>(
        &'a self,
        page: Category,
        mut body: Column<'a, Message>,
        enabled: bool,
    ) -> Column<'a, Message> {
        let subpage = self
            .subpage()
            .filter(|_| page == self.page)
            .and_then(settings_catalog::find_section);
        let title = enz_text(subpage.map_or_else(|| page.title(), |section| tr(section.label)))
            .size(TextSize::Title1)
            .heading(enzui_core::semantics::HeadingLevel::Page)
            .into_element();
        body = body.push(if subpage.is_some() {
            row![
                enzui_widgets::toolbar_icon::enz_toolbar_icon(
                    "navigation.back",
                    Message::LeaveSubpage,
                )
                .aria_label(tr!("shell-back-to", "page" => page.title().to_owned()))
                .id("settings-subpage-back".into())
                .enabled(enabled)
                .into_element(),
                title,
            ]
            .align_y(iced::Alignment::Center)
            .spacing(6)
            .into()
        } else {
            title
        });
        if page != Category::PrivacySecurity && self.disk_unlock_fell_back() {
            body = body.push(
                column![
                    enz_text(tr("shell-disk-unlock-fallback")).into_element(),
                    enz_button(
                        tr("shell-disk-unlock"),
                        Message::Reveal("privacy-security/disk-unlock")
                    )
                    .kind(ButtonKind::Secondary)
                    .into_element(),
                ]
                .spacing(8),
            );
        }
        let body = match page {
            Category::Appearance => self.appearance_page(body),
            Category::Users => {
                let mut body = body.push(self.users_page());
                if let Some(card) = self.fingerprint_card() {
                    body = body.push(card);
                }
                if let Some(card) = self.face_card() {
                    body = body.push(card);
                }
                self.family_cards(body)
            }
            Category::Shell => self.shell_page(body, enabled),
            Category::Windows => self.windows_page(body),
            Category::Search => body.push(self.quick_search_settings()),
            Category::Notifications => body.push(self.notification_settings()),
            Category::Capture => self.capture_page(body),
            _ => self.system_page(body),
        };
        match self.related_settings(page) {
            Some(links) => body.push(links),
            None => body,
        }
    }
}
