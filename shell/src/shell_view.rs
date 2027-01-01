use super::{Message, Shell};
use crate::{control_center, region, sidebar_view, theme_cache, workspace_view};
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::tr;
use enzimos_shell::{desktop_frame, settings::BarEdge};
use enzui_theme::{EnzTheme, SpaceToken};
use enzui_widgets::{
    clickable::enz_clickable,
    icon::enz_icon,
    responsive_grid::{CellFn, enz_responsive_grid},
    search_field::enz_search_field,
    text::{TextSize, enz_text},
    toolbar_icon::enz_toolbar_icon,
    toolbar_row::enz_toolbar_row,
};
use iced::widget::{column, container, row};
use iced::{Color, Element, Length, Subscription, Task, window};
use std::time::Duration;

impl Shell {
    fn keyboard_light_subscription(&self) -> Subscription<Message> {
        if self.control_details_open
            && self.control_details == Some(enzimos_shell::settings::QuickAction::Keyboard)
        {
            enzimos_shell::keyboard_light::subscription().map(Message::KeyboardLight)
        } else {
            Subscription::none()
        }
    }
    pub(crate) fn subscription(&self) -> Subscription<Message> {
        let _watch = crate::shell_watchdog::enter("subscription");
        Subscription::batch([
            enzimos_shell::tray::subscription()
                .map(|event| Message::Tray(crate::shell_tray::TrayMessage::Event(event))),
            self.tick_subscription(),
            self.keyboard_light_subscription(),
            crate::shell_clock::time_zone_subscription(),
            if self.hdr_safety.pending || self.desired_settings.compositor.hdr_trial.is_some() {
                iced::time::every(Duration::from_secs(1)).map(|_| Message::CheckHdr)
            } else if self.desired_settings.compositor.hdr_enabled.is_empty() {
                Subscription::none()
            } else {
                iced::time::every(Duration::from_secs(5)).map(|_| Message::CheckHdr)
            },
            self.overview_frame_subscription(),
            if self.shortcut_overlay.window.is_some() {
                enzimos_shell::shortcut_map::key_labels_subscription().map(|keys| {
                    Message::ShortcutOverlay(crate::shortcut_overlay::Message::KeyLabels(keys))
                })
            } else {
                Subscription::none()
            },
            if self.osk.shown() {
                enzimos_shell::shortcut_map::key_labels_subscription()
                    .map(|keys| Message::Osk(crate::shell_osk::OskMessage::Layout(keys)))
            } else {
                Subscription::none()
            },
            if self.control_frames > 0 {
                iced::event::listen_raw(|event, _, id| match event {
                    iced::Event::Window(window::Event::RedrawRequested(_)) => {
                        Some(Message::ControlsFrame(id))
                    }
                    _ => None,
                })
            } else {
                Subscription::none()
            },
            self.sharing_subscription(),
            self.settings_tick_subscription(),
            enzimos_shell::backup_notices::subscription().map(|()| Message::BackupCheck),
            enzimos_shell::backup_activity::subscription().map(|()| {
                Message::Activity(crate::shell_activity::ActivityMessage::Settled("hard-drive"))
            }),
            enzimos_shell::ai_calibration_activity::subscription().map(|()| Message::BackupCheck),
            enzimos_shell::app_update_failures::subscription().map(|()| Message::BackupCheck),
            enzimos_shell::live_update_activity::subscription().map(|()| {
                Message::Activity(crate::shell_activity::ActivityMessage::Settled("refresh-cw"))
            }),
            enzimos_shell::desktop_glass::luminance_changes().map(|()| Message::GlassBackdrop(false)),
            window::events().map(|(id, event)| Message::Window(id, event)),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, status, id| match (event, status) {
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                            ..
                        }),
                        iced::event::Status::Ignored,
                    ) => Some(Message::Escape(id)),
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab),
                            ..
                        }),
                        _,
                    ) => Some(crate::assistant::message(crate::assistant::Message::Tab(id))),
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                            key:
                                key @ iced::keyboard::Key::Named(
                                    iced::keyboard::key::Named::ArrowUp
                                    | iced::keyboard::key::Named::ArrowDown
                                    | iced::keyboard::key::Named::ArrowLeft
                                    | iced::keyboard::key::Named::ArrowRight,
                                ),
                            ..
                        }),
                        // Arrow keys select emoji even when the field also moves its text cursor.
                        _,
                    ) => Some(Message::EmojiKey(id, key)),
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                            key: key @ iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter),
                            ..
                        }),
                        iced::event::Status::Ignored,
                    ) => Some(Message::EmojiKey(id, key)),
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                            key,
                            physical_key,
                            modifiers,
                            ..
                        }),
                        iced::event::Status::Ignored,
                    ) => crate::shell_capture::text_shortcut(&key, physical_key, modifiers)
                        .map(|c| Message::CaptureShortcut(id, c)),
                    _ => None,
                },
            ),
            self.plugin_subscription(),
            self.clipboard_panel_subscription(),
            self.clipboard_picker_subscription(),
            self.notification_subscription(),
            enzimos_shell::alarms::subscription().map(|notice| {
                Message::Notification(crate::notification_panel::Message::Alarm(notice))
            }),
            self.dictation_subscription(),
            crate::desktop_update::subscription(),
            self.assistant_subscription(),
            enzimos_shell::network_connectivity::subscription().map(Message::Connectivity),
            if self.desired_settings.controller_notifications {
                enzimos_shell::controllers::subscription()
                    .with(self.controllers_generation)
                    .map(|(generation, list)| Message::Controllers(generation, list))
            } else {
                Subscription::none()
            },
            self.activity_subscription(),
            self.command_subscription(),
            self.media_subscription(),
            self.light_bar_subscription(),
            self.search_subscription(),
            self.dock_subscription(),
            enzimos_shell::workspaces::config_reloads(self.compositor.event_socket())
                .map(|()| Message::CompositorConfigReloaded),
            enzimos_shell::screen_capture::subscription(self.compositor.event_socket())
                .map(Message::CompositorCapture),
            self.private_preview_subscription(),
            self.compositor
                .desktop_changes()
                .map(|()| Message::DesktopChanged),
            self.compositor
                .windows_feed()
                .map(|()| Message::RegionInterior),
            self.settings_watch
                .as_ref()
                .map_or_else(Subscription::none, |watch| {
                    watch.subscription().map(|_| Message::SettingsChanged)
                }),
            self.session_subscription(),
            self.spread_subscription(),
        ])
    }

    fn session_subscription(&self) -> Subscription<Message> {
        self.session_subscription_for(
            enzimos_shell::desktop_session::mode(),
            enzimos_shell::desktop_session::remote(),
        )
    }

    pub(crate) fn session_subscription_for(
        &self,
        mode: enzimos_shell::desktop_session::Mode,
        remote: bool,
    ) -> Subscription<Message> {
        let session = &self.desired_settings.session;
        let idle = enzimos_shell::idle::subscription(self.idle_config())
            .map(|(config, event)| Message::Idle(config, event));
        let recording = if self.recording.is_some() {
            iced::time::every(Duration::from_secs(1)).map(|_| Message::RecordingTick)
        } else {
            Subscription::none()
        };
        let phones = enzimos_shell::phone_link::views()
            .map(|views| Message::Live(crate::shell_activity::LiveMessage::Phones(views)));
        // Previews require idle opt-in to avoid host inhibitors; remote sessions have no idle
        // seat.
        if mode.nested() || remote {
            let idle = if std::env::var("ENZUI_PREVIEW_IDLE").as_deref() == Ok("1") {
                idle
            } else {
                Subscription::none()
            };
            // A preview reads the lid from the system bus it is given.
            let dock = if std::env::var("ENZUI_PREVIEW_LID").as_deref() == Ok("1") {
                enzimos_shell::power_policy::dock_subscription().map(Message::PowerPolicy)
            } else {
                Subscription::none()
            };
            let stay_awake =
                if std::env::var("ENZUI_PREVIEW_STAY_AWAKE_INHIBIT").as_deref() == Ok("1") {
                    enzimos_shell::stay_awake::subscription(self.stay_awake_active())
                        .map(Message::PowerPolicy)
                } else {
                    Subscription::none()
                };
            let phones = if remote { Subscription::none() } else { phones };
            return Subscription::batch([idle, dock, stay_awake, recording, phones]);
        }
        // Plugged-in drives belong to the person at the computer: only an
        // installed login mounts them.
        let drives = if mode == enzimos_shell::desktop_session::Mode::Installed {
            enzimos_shell::drives::subscription().map(Message::Drive)
        } else {
            Subscription::none()
        };
        Subscription::batch([
            idle,
            if mode == enzimos_shell::desktop_session::Mode::Installed {
                enzimos_shell::idle_inhibit::subscription().map(Message::IdleInhibited)
            } else {
                Subscription::none()
            },
            enzimos_shell::power_policy::subscription(session.lid).map(Message::PowerPolicy),
            enzimos_shell::power_policy::dock_subscription().map(Message::PowerPolicy),
            enzimos_shell::stay_awake::subscription(self.stay_awake_active())
                .map(Message::PowerPolicy),
            enzimos_shell::thermal::subscription().map(Message::ThermalWarningFailed),
            drives,
            enzimos_shell::privacy::subscription().map(Message::Privacy),
            phones,
            recording,
        ])
    }

    pub(crate) fn init_stay_awake(
        store: Option<&enzimos_shell::settings::Store>,
        path: Option<&std::path::Path>,
    ) -> (bool, bool, bool, Option<String>) {
        match store.and_then(|store| store.load().ok()) {
            Some(settings)
                if settings.shows(enzimos_shell::settings::QuickAction::StayAwake) =>
            {
                let active = path.is_some_and(|p| {
                    enzimos_shell::stay_awake::load_for_boot(
                        p,
                        enzimos_shell::stay_awake::boot_id().as_deref(),
                    )
                });
                (active, false, false, None)
            }
            Some(_) => {
                if let Some(p) = path
                    && let Err(error) = enzimos_shell::stay_awake::save_for_boot(p, false, None)
                {
                    eprintln!("enzimos-shell: stay awake state: {error}");
                    return (false, false, true, Some(error));
                }
                (false, false, false, None)
            }
            // Defer restoring any same-boot marker until settings confirm visibility.
            None => (false, true, false, None),
        }
    }

    pub(crate) fn stay_awake_active(&self) -> bool {
        self.stay_awake
            && self
                .desired_settings
                .shows(enzimos_shell::settings::QuickAction::StayAwake)
    }

    pub(crate) fn set_stay_awake(&mut self, enabled: bool) {
        self.stay_awake = enabled;
        if enabled {
            self.stay_awake_deferred = false;
            self.stay_awake_cleanup_pending = false;
        }
        if let Some(path) = self.stay_awake_path.as_deref() {
            match enzimos_shell::stay_awake::save_for_boot(
                path,
                enabled,
                enzimos_shell::stay_awake::boot_id().as_deref(),
            ) {
                Ok(()) => {
                    if !enabled {
                        self.stay_awake_cleanup_pending = false;
                    }
                }
                Err(error) => {
                    eprintln!("enzimos-shell: stay awake state: {error}");
                    if !enabled {
                        self.stay_awake_cleanup_pending = true;
                        self.notice = Some(error);
                    }
                }
            }
        }
    }

    pub(crate) fn reconcile_stay_awake(&mut self) {
        let visible = self
            .desired_settings
            .shows(enzimos_shell::settings::QuickAction::StayAwake);
        if !visible {
            self.stay_awake_deferred = false;
            if self.stay_awake
                || self.stay_awake_cleanup_pending
                || self
                    .stay_awake_path
                    .as_deref()
                    .is_some_and(std::path::Path::exists)
            {
                self.set_stay_awake(false);
            }
            return;
        }
        if self.stay_awake_cleanup_pending {
            self.set_stay_awake(false);
            if self.stay_awake_cleanup_pending {
                return;
            }
        }
        if self.stay_awake_deferred {
            self.stay_awake_deferred = false;
            self.stay_awake = self.stay_awake_path.as_deref().is_some_and(|p| {
                enzimos_shell::stay_awake::load_for_boot(
                    p,
                    enzimos_shell::stay_awake::boot_id().as_deref(),
                )
            });
        }
    }

    pub(crate) fn idle_config(&self) -> enzimos_shell::idle::Config {
        if !self.idle_inhibition_ready || self.idle_inhibited || self.stay_awake_active() {
            enzimos_shell::idle::Config::default()
        } else {
            enzimos_shell::idle::Config::from_preferences(
                &self.desired_settings.session,
                self.system
                    .battery
                    .as_ref()
                    .is_some_and(|b| !b.external_power),
            )
        }
    }

    pub(crate) fn icon_tokens(&self) -> enzui_widgets::toolbar_icon::ToolbarIconTokens {
        self.window_icon_tokens(None)
    }

    pub(crate) fn window_icon_tokens(
        &self,
        id: Option<window::Id>,
    ) -> enzui_widgets::toolbar_icon::ToolbarIconTokens {
        let mut tokens = enzui_widgets::toolbar_icon::ToolbarIconTokens::from_palette(
            &self.window_tokens(id).palette,
        );
        tokens.icon_size = f32::from(self.metrics.icon);
        tokens.slot_height = f32::from(self.metrics.icon_slot());
        tokens.button_size = tokens.slot_height - 4.0;
        tokens
    }

    pub(crate) fn tokens(&self) -> EnzTheme {
        let rate = self.desired_settings.compositor.animation_rate;
        self.theme_cache.tokens(
            &self.theme_inputs(),
            theme_cache::Overlay {
                plugin: self.plugin.theme_claim(),
                animation_rate: rate,
            },
            || self.resolve_base(),
            |base| {
                let mut theme = self
                    .plugin
                    .theme_tokens(base)
                    .unwrap_or_else(|| base.clone());
                enzimos_shell::motion::scale(&mut theme, rate);
                theme
            },
        )
    }

    fn theme_inputs(&self) -> theme_cache::Inputs<'_> {
        theme_cache::Inputs {
            document: &self.theme_document,
            light: self.light,
            scheme: self.desired_settings.theme_scheme.as_deref(),
            chrome: self.desired_settings.chrome,
            fonts: &self.desired_settings.fonts,
            text_scale: self.metrics.text_scale(),
        }
    }

    pub(crate) fn themed_surface(&self) -> Option<[u8; 3]> {
        enzimos_shell::panel_style::themed_surface(
            self.desired_settings.theme_scheme.as_deref(),
            &self.theme_document,
            self.light,
        )
    }

    /// The chrome's colour when the person chose one (the accent or their
    /// own), opaque.
    pub(crate) fn chrome_color(&self) -> Option<Color> {
        self.theme_cache
            .chrome(&self.theme_inputs(), || self.resolve_base())
    }

    fn resolve_chrome_color(&self) -> Option<Color> {
        use enzimos_shell::chrome_style::ChromeColor;
        let color = self.desired_settings.chrome.color;
        let accent = if color == ChromeColor::Accent {
            self.theme_tokens_in(self.light, None).palette.accent
        } else {
            Color::TRANSPARENT
        };
        color.tint(self.light, accent)
    }

    /// Whether the chrome is light: the theme's mode, or that of the
    /// chrome's own colour, so its text reads (a black frame on a light
    /// theme takes the dark palette).
    pub(crate) fn chrome_light(&self) -> bool {
        self.chrome_color()
            .map_or(self.light, enzimos_shell::chrome_style::is_light)
    }

    pub(crate) fn app_theme(&self) -> EnzTheme {
        use enzui_core::theme_file::ModePreference;
        let light = match self.theme_document.mode_preference() {
            ModePreference::Light => true,
            ModePreference::Dark => false,
            ModePreference::System => self.light,
        };
        let mode = if light {
            enzui_theme::EnzThemeMode::Light
        } else {
            enzui_theme::EnzThemeMode::Dark
        };
        let mut theme = if light {
            EnzTheme::light()
        } else {
            EnzTheme::dark()
        };
        self.theme_document.apply(&mut theme, mode);
        self.desired_settings
            .fonts
            .apply_to_theme(&mut theme, &self.theme_document, mode);
        theme
    }

    pub(crate) fn base_tokens(&self) -> EnzTheme {
        self.theme_cache
            .base(&self.theme_inputs(), || self.resolve_base())
            .theme
    }

    fn resolve_base(&self) -> theme_cache::Base {
        let chrome = self.resolve_chrome_color();
        let light = chrome.map_or(self.light, enzimos_shell::chrome_style::is_light);
        let mut theme = self.theme_tokens_in(light, chrome);
        theme.palette.surface.a = f32::from(self.desired_settings.chrome.opacity) / 100.0;
        theme_cache::Base { chrome, theme }
    }

    fn theme_tokens_in(&self, light: bool, chrome: Option<Color>) -> EnzTheme {
        let mut theme = if light {
            EnzTheme::light()
        } else {
            EnzTheme::dark()
        };
        self.theme_document.apply(
            &mut theme,
            if light {
                enzui_theme::EnzThemeMode::Light
            } else {
                enzui_theme::EnzThemeMode::Dark
            },
        );
        let mode = if light {
            enzui_theme::EnzThemeMode::Light
        } else {
            enzui_theme::EnzThemeMode::Dark
        };
        if light && self.theme_document.get("palette.text", mode).is_none() {
            theme.palette.text = Color::from_rgb8(0x33, 0x33, 0x38);
        }
        if light
            && self
                .theme_document
                .get("palette.text_muted", mode)
                .is_none()
        {
            theme.palette.text_muted = Color::from_rgb8(0x6B, 0x6B, 0x72);
        }
        // The bar and frame keep the frame's own grey unless the shared
        // theme gives the desktop a surface of its own.
        if let Some(color) = chrome {
            theme.palette.surface = color;
        } else {
            match self.themed_surface() {
                None => {
                    let [r, g, b] = desktop_frame::color(light);
                    theme.palette.surface = Color::from_rgb8(r, g, b);
                }
                // Use the light scheme's page tint for both frame and panels.
                Some([r, g, b]) if light => {
                    theme.palette.surface = Color::from_rgb8(r, g, b);
                }
                Some(_) => {}
            }
        }
        self.desired_settings.fonts.apply_to_theme(
            &mut theme,
            &self.theme_document,
            if light {
                enzui_theme::EnzThemeMode::Light
            } else {
                enzui_theme::EnzThemeMode::Dark
            },
        );
        // At the default weight, shell text is one step heavier than app body
        // text; a weight the person chose in Settings is kept as chosen.
        if self.desired_settings.fonts.weight == enzimos_shell::font_settings::Weight::Regular {
            theme.typography.weight_regular = theme.typography.weight_regular.max(500);
            theme.typography.weight_medium = theme.typography.weight_medium.max(560);
        }
        enzimos_shell::settings::apply_text_scale(&mut theme, self.metrics.text_scale());
        theme
    }

    pub(crate) fn theme(&self, id: window::Id) -> iced::Theme {
        let mut theme = self.tokens();
        if self.search.window == Some(id) {
            if self.desired_settings.compositor.animation_style == 0 {
                enzimos_shell::motion::search_timing(
                    &mut theme,
                    self.desired_settings.compositor.animation_rate,
                    self.search.preferences.animations,
                );
            } else if !self.search.preferences.animations {
                theme.motion.reduced_motion = true;
            }
        }
        let theme = theme.iced_theme();
        match self
            .glass_style(id)
            .filter(|_| self.glass_surface(id).is_some())
        {
            Some(style) => enzimos_shell::glass_ink::look(&theme, style, self.window_ink(id)).0,
            None => theme,
        }
    }
    pub(crate) fn style(&self, _: &iced::Theme) -> iced::theme::Style {
        iced::theme::Style {
            background_color: Color::TRANSPARENT,
            text_color: self.tokens().palette.text,
        }
    }
    pub(crate) fn title(&self, id: window::Id) -> String {
        if id == self.panel {
            tr("shell-enzimos-desktop")
        } else if Some(id) == self.shortcut_overlay.window {
            tr("shell-keyboard-shortcuts")
        } else if self.owns_switcher(id) {
            tr("shell-switch-windows")
        } else if Some(id) == self.overview {
            tr("shell-desktops")
        } else if Some(id) == self.control_center {
            tr("shell-control-center-2")
        } else if self.search.window == Some(id) {
            tr("shell-quick-search")
        } else if self.notification.owns_window(id) {
            tr("shell-notifications")
        } else if self.plugin.owns_window(id) {
            tr("shell-plugin-panel-2")
        } else if self.dictation.owns(id) {
            tr("shell-dictation")
        } else if self.assistant.owns(id) {
            tr("shell-assistant")
        } else {
            tr("shell-applications")
        }
        .into()
    }

    pub(crate) fn view(&self, id: window::Id) -> Element<'_, Message> {
        let _watch = crate::shell_watchdog::enter("view");
        i18n::localizer().view(|| self.localized_view(id))
    }
    fn localized_view(&self, id: window::Id) -> Element<'_, Message> {
        if Some(id) == self.shortcut_overlay.window {
            return self.shortcuts_overlay_view();
        }
        if self.dock.window == Some(id) {
            return self.dock_view();
        }
        if self.search.window == Some(id) {
            return self.quick_search_view();
        }
        if let Some(view) = self.notification_view(id) {
            return view;
        }
        if let Some(view) = self.assistant_view(id) {
            return view;
        }
        if let Some(view) = self.dictation_view(id) {
            return view;
        }
        if let Some(view) = self.osd_view(id) {
            return view;
        }
        if let Some(view) = self.private_preview_view(id) {
            return view;
        }
        if let Some(view) = self.switcher_view(id) {
            return view;
        }
        if let Some(view) = self.spread_view(id) {
            return view;
        }
        if let Some(view) = self.writing_view(id) {
            return view;
        }
        if let Some(view) = self.clipboard_picker_view(id) {
            return view;
        }
        if let Some(view) = self.emoji_view(id) {
            return view;
        }
        if let Some(view) = self.remove_app_view(id) {
            return view;
        }
        if let Some(view) = self.capture_view(id) {
            return view;
        }
        if let Some(view) = self.osk_view(id) {
            return view;
        }
        if let Some(view) = self.plugin_view(id) {
            return view;
        }
        if Some(id) == self.sidebar_rail {
            self.sidebar.as_ref().map_or_else(
                || iced::widget::space().into(),
                |state| sidebar_view::rail(self, state),
            )
        } else if Some(id) == self.sidebar_pane {
            self.sidebar.as_ref().map_or_else(
                || iced::widget::space().into(),
                |state| sidebar_view::pane(self, state),
            )
        } else if id == self.panel {
            self.panel_view()
        } else if self.secondary_bars.values().any(|bar| bar.id == id) {
            let surface = self.tokens().palette.surface;
            container(iced::widget::responsive(move |size| {
                self.bar_contents(size.width, false)
            }))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(surface.into()),
                ..Default::default()
            })
            .into()
        } else if Some(id) == self.overview {
            let island = matches!(
                self.overview_attachment,
                enzimos_shell::reveal::Attachment::Island { .. }
            );
            if island {
                region::popup(
                    workspace_view::overview(self),
                    self.popup(
                        id,
                        self.overview_visible,
                        self.overview_attachment,
                        Message::OverviewHidden(id),
                    ),
                )
            } else {
                region::view(
                    workspace_view::overview(self),
                    self.overview_visible,
                    if self.bar == BarEdge::Bottom {
                        enzui_widgets::motion::SlideDirection::Down
                    } else {
                        enzui_widgets::motion::SlideDirection::Up
                    },
                    Message::OverviewHidden(id),
                    &self.tokens().iced_theme(),
                    enzimos_shell::reveal::Reveal {
                        shape_input: false,
                        open_input: false,
                        column: None,
                        shape: enzimos_shell::reveal::Shape::Overview {
                            left: self.desktop_edges().0 as f32,
                            right: self.desktop_edges().1 as f32,
                            bottom: self.bar == BarEdge::Bottom,
                        },
                        radius: f32::from(self.metrics.radius),
                        color: self.tokens().palette.surface,
                    },
                    self.surface_inputs.get(&id).cloned(),
                    enzimos_shell::motion::expressive(
                        self.desired_settings.compositor.animation_style,
                    ),
                )
            }
        } else if Some(id) == self.control_center {
            let mut popup = self.popup(
                id,
                self.control_visible || self.control_warming,
                self.control_attachment,
                Message::ControlsHidden(id),
            );
            if self.control_warming {
                popup.input = None;
            }
            let content = region::popup(control_center::view(self), popup);
            // Changing the wrapper starts the parked motion at zero; keyed
            // columns preserve child state when their child count is unchanged.
            if self.control_warming {
                container(content)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            } else {
                content
            }
        } else if Some(id) == self.launcher {
            match self.launcher_geometry.as_ref() {
                Some(geometry) => region::popup(
                    self.launcher_view(),
                    self.popup(
                        id,
                        self.launcher_visible,
                        geometry.attachment,
                        Message::LauncherHidden(id),
                    ),
                ),
                None => self.launcher_view(),
            }
        } else {
            iced::widget::space().into()
        }
    }

    pub(crate) fn popup(
        &self,
        id: iced::window::Id,
        visible: bool,
        attachment: enzimos_shell::reveal::Attachment,
        hidden: Message,
    ) -> region::Popup {
        region::Popup {
            visible,
            bottom: self.bar == BarEdge::Bottom,
            hidden,
            theme: self.tokens().iced_theme(),
            attachment,
            radius: f32::from(self.metrics.radius),
            color: self.glass_tint(id, self.tokens().palette.surface),
            expressive: enzimos_shell::motion::expressive(
                self.desired_settings.compositor.animation_style,
            ),
            input: self.surface_inputs.get(&id).cloned(),
            shadow: self.panel_shadow(),
            glass: self.panel_glass(),
        }
    }

    pub(crate) fn chrome_glass(&self) -> Option<enzui_theme::MaterialStyle> {
        enzimos_shell::reveal::chrome_material(self.desired_settings.panel_glass)
    }

    pub(crate) fn glass_style(&self, id: window::Id) -> Option<enzui_theme::MaterialStyle> {
        if Some(id) == self.dock.window {
            return self.dock_material();
        }
        let chrome = id == self.panel
            || Some(id) == self.sidebar_rail
            || self.assistant.owns_trigger(id)
            || self.owns_osd(id);
        if chrome {
            self.chrome_glass()
        } else {
            self.panel_glass()
        }
        .filter(|_| self.metrics.islands.is_some())
    }

    fn glass_surface(&self, id: window::Id) -> Option<&enzimos_shell::surface_input::SurfaceInput> {
        let input = if id == self.panel {
            self.bar_glass.as_ref()
        } else {
            self.glass_windows
                .get(&id)
                .or_else(|| self.surface_inputs.get(&id))
        };
        // The Assistant button has no glass while it hides, but appears in it.
        let coming = self.assistant.owns_trigger(id);
        input.filter(|input| input.has_glass() || coming && input.glass_supported())
    }

    pub(crate) fn window_ink(&self, id: window::Id) -> Option<f32> {
        let style = self.glass_style(id)?;
        self.glass_surface(id)?;
        // An explicit chrome color disables adaptive tint and uses its matching palette.
        if self.chrome_color().is_some() {
            return None;
        }
        enzimos_shell::glass_ink::ink(style, self.glass_inks.get(&id))
    }

    pub(crate) fn window_tokens(&self, id: Option<window::Id>) -> EnzTheme {
        let tokens = self.tokens();
        match (
            id.and_then(|id| self.glass_style(id)),
            id.and_then(|id| self.glass_surface(id).map(|_| id)),
        ) {
            (Some(style), Some(id)) => {
                enzimos_shell::glass_ink::tokens(&tokens, style, self.window_ink(id))
            }
            _ => tokens,
        }
    }

    pub(crate) fn glass_tint(&self, id: window::Id, fallback: Color) -> Color {
        if let Some(color) = self
            .chrome_color()
            .filter(|_| self.glass_style(id).is_some())
        {
            return color;
        }
        match (self.glass_style(id), self.window_ink(id)) {
            (Some(style), Some(ink)) => {
                enzimos_shell::glass_ink::look(&self.tokens().iced_theme(), style, Some(ink)).1
            }
            _ => fallback,
        }
    }

    // Moves every glass window's ink toward its backdrop, ticking while one
    // settles, waits out a switch or crossfades, and redraws when one moved.
    pub(crate) fn glass_backdrop(&mut self, tick: bool) -> Task<Message> {
        if tick {
            self.glass_ink_ticking = false;
        }
        let now = std::time::Instant::now();
        let ids: Vec<window::Id> = std::iter::once(self.panel)
            .chain(self.glass_windows.keys().copied())
            .chain(self.surface_inputs.keys().copied())
            .collect();
        let (mut more, mut moved) = (false, false);
        let mut live = std::collections::HashSet::new();
        for id in ids {
            let Some(luminance) = self
                .glass_surface(id)
                .map(enzimos_shell::surface_input::SurfaceInput::average_luminance)
            else {
                continue;
            };
            live.insert(id);
            let ink = self.glass_inks.entry(id).or_default();
            let before = ink.ink();
            more |= ink.advance(now, luminance);
            moved |= ink.ink() != before;
        }
        self.glass_inks.retain(|id, _| live.contains(id));
        let mut tasks = Vec::new();
        if moved {
            tasks.push(iced_runtime::task::effect(iced_runtime::Action::Window(
                iced_runtime::window::Action::RedrawAll,
            )));
            tasks.push(self.refresh_bar_glass());
        }
        if more && !self.glass_ink_ticking {
            self.glass_ink_ticking = true;
            tasks.push(Task::perform(
                tokio::time::sleep(Duration::from_millis(16)),
                |()| Message::GlassBackdrop(true),
            ));
        }
        Task::batch(tasks)
    }

    pub(crate) fn transient_glass<'a>(
        &self,
        id: window::Id,
        body: impl Into<Element<'a, Message>>,
        radius: f32,
    ) -> Element<'a, Message> {
        self.transient_glass_lifted(id, body, radius, 0.0)
    }

    /// [`Self::transient_glass`] with a panel shadow in the `room` the window
    /// leaves around the pane, so it reads as the foremost layer over a window
    /// of the same colour.
    pub(crate) fn transient_glass_lifted<'a>(
        &self,
        id: window::Id,
        body: impl Into<Element<'a, Message>>,
        radius: f32,
        room: f32,
    ) -> Element<'a, Message> {
        let palette = self.tokens().palette;
        let level = if room > 0.0 {
            self.panel_shadow_level()
        } else {
            0
        };
        let lit =
            0.2126 * palette.surface.r + 0.7152 * palette.surface.g + 0.0722 * palette.surface.b
                > 0.5;
        let glass = enzimos_shell::desktop_glass::WindowGlass {
            input: self.glass_windows.get(&id).cloned(),
            style: self.glass_style(id),
            tint: palette.surface,
            light_ink: self.window_ink(id),
            reduced_motion: self.tokens().motion.reduced_motion,
            shadow: enzimos_shell::reveal::glass_shadow(level, palette.surface, false),
            pending: self.glass_binding.contains(&id),
        };
        let mut pane = enzimos_shell::desktop_glass::glass_pane(body)
            .radius(radius)
            .fallback(palette.surface)
            .outline(palette.border);
        if level > 0 {
            pane = pane.shadow(iced::Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if lit { 0.18 } else { 0.45 }),
                offset: iced::Vector::new(0.0, 4.0),
                blur_radius: (room - 4.0).max(0.0),
            });
        }
        let pane: Element<'a, Message> = if room > 0.0 {
            container(pane).padding(room).into()
        } else {
            pane.into()
        };
        enzimos_shell::desktop_glass::window_glass(pane, &glass)
    }

    pub(crate) fn bind_transient_glass(&mut self, id: window::Id) -> Task<Message> {
        if self.metrics.islands.is_none() || self.panel_glass().is_none() {
            return Task::none();
        }
        self.glass_binding.insert(id);
        enzimos_shell::desktop_glass::bind(id, self.surface_globals.clone())
            .map(move |result| Message::GlassBound(id, result))
    }

    pub(crate) fn glass_bound(
        &mut self,
        id: window::Id,
        result: Result<enzimos_shell::surface_input::SurfaceInput, String>,
    ) -> Task<Message> {
        self.glass_binding.remove(&id);
        match result {
            Ok(input)
                if self.owns_osd(id)
                    || self.owns_switcher(id)
                    || self.emoji.owns(id)
                    || self.writing.owns(id)
                    || self.clipboard.picker.owns(id)
                    || self.osk.owns(id) =>
            {
                self.surface_globals.get_or_insert_with(|| input.globals());
                self.glass_windows.insert(id, input);
            }
            Ok(_) => {}
            Err(error) => eprintln!("enzimos-shell glass: {error}"),
        }
        Task::none()
    }

    pub(crate) fn panel_glass(&self) -> Option<enzui_theme::MaterialStyle> {
        let materials = &enzimos_shell::reveal::PANEL_MATERIALS;
        materials[usize::from(self.desired_settings.panel_glass).min(materials.len() - 1)].1
    }

    // The popovers' shadow level: as Settings chose it, short of the large
    // one round a floating island panel, which its window has no room for.
    fn panel_shadow_level(&self) -> u8 {
        if self.metrics.islands.is_some() {
            self.desired_settings
                .panel_shadow
                .min(enzimos_shell::reveal::ISLAND_PANEL_SHADOW_MAX)
        } else {
            self.desired_settings.panel_shadow
        }
    }

    pub(crate) fn panel_shadow(&self) -> enzimos_shell::reveal::PanelShadow {
        enzimos_shell::reveal::PanelShadow {
            room: true,
            level: self.panel_shadow_level(),
        }
    }

    pub(crate) fn popover_window(
        &self,
        geometry: &enzimos_shell::compositor::ControlGeometry,
    ) -> iced::Size {
        let m = enzimos_shell::reveal::margins(self.bar == BarEdge::Bottom, geometry.attachment);
        iced::Size::new(
            geometry.width + m.left + m.right,
            geometry.height + m.top + m.bottom,
        )
    }

    pub(crate) fn applications_button(&self) -> Element<'_, Message> {
        enzimos_shell::bar_item::trigger(
            enz_clickable(
                row![
                    enzimos_shell::brand::mark(f32::from(self.metrics.icon) + 2.0).into_element(),
                    enz_text(tr("shell-apps"))
                        .size_px(f32::from(self.metrics.text))
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .into_element(),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
                Message::ShowLauncher,
            ),
            self.metrics,
        )
        .aria_label(tr("shell-applications"))
        .id("applications".into())
        .into_element()
    }

    pub(crate) fn recording_indicator(&self) -> Option<Element<'_, Message>> {
        let recording = self.recording.as_ref()?;
        let elapsed = enzimos_shell::recording::elapsed_text(recording.started.elapsed());
        let content = row![
            crate::shell_activity::recording_dot(self.tokens().palette.destructive),
            enz_text(elapsed.clone())
                .size_px(f32::from(self.metrics.text))
                .weight_rung(enzui_theme::WeightRung::Medium)
                .tabular_figures(true)
                .into_element()
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        Some(
            enzimos_shell::bar_item::trigger(
                enz_clickable(content, Message::StopRecording),
                self.metrics,
            )
            .aria_label(tr!("shell-recording-the-screen-stop-recording", "arg0" => elapsed))
            .id("stop-recording".into())
            .into_element(),
        )
    }

    /// Whether the bar layout shows the Control Center item, which carries the
    /// recording control and the privacy dots.
    fn controls_placed(&self) -> bool {
        enzimos_shell::bar_layout::Section::ALL.iter().any(|section| {
            self.desired_settings
                .layout
                .items(*section)
                .iter()
                .any(|item| item.enabled() && item.id() == "builtin.controls")
        })
    }

    // Recording and privacy indicators stay on the bar when a custom layout
    // leaves out the Control Center item.
    fn capture_status_shown(&self) -> bool {
        !self.controls_placed()
            && (self.privacy.any()
                || self.recording.is_some()
                    && !enzimos_shell::desktop_session::mode().managed())
    }

    fn capture_status(&self) -> Option<Element<'_, Message>> {
        if !self.capture_status_shown() {
            return None;
        }
        let mut status = row![].spacing(8).align_y(iced::Alignment::Center);
        if !enzimos_shell::desktop_session::mode().managed()
            && let Some(recording) = self.recording_indicator()
        {
            status = status.push(recording);
        }
        if let Some(dots) = control_center::privacy_dots(self) {
            status = status.push(
                enzimos_shell::bar_item::trigger(
                    enz_clickable(dots, Message::ToggleControls),
                    self.metrics,
                )
                .aria_label(self.privacy.describe())
                // Control Center opens from the trigger with this id, which
                // the fallback stands in for.
                .id("control-center".into())
                .into_element(),
            );
        }
        Some(status.into())
    }

    pub(crate) fn read_sharing_grant() -> Option<enzimos_shell::remote_access::SharingGrant> {
        if enzimos_shell::desktop_session::mode() != enzimos_shell::desktop_session::Mode::Installed
            || enzimos_shell::desktop_session::remote()
        {
            return None;
        }
        enzimos_shell::remote_access::sharing_grant()
    }

    fn sharing_indicator(&self) -> Option<Element<'_, Message>> {
        let access = self
            .remote_sharing
            .filter(|_| self.desired_settings.sharing_indicator)?;
        let dot = crate::shell_activity::recording_dot(self.tokens().palette.destructive);
        let content = row![
            dot,
            enz_text(enzimos_shell::i18n::tr("shell-sharing"))
                .size_px(f32::from(self.metrics.text))
                .into_element()
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        let permission = match access {
            enzimos_shell::remote_access::SharingGrant::ViewOnly => {
                tr("shell-viewers-can-watch-this-desktop")
            }
            enzimos_shell::remote_access::SharingGrant::Control => {
                tr("shell-viewers-can-watch-and-control-this-desktop")
            }
        };
        Some(enzimos_shell::bar_item::trigger(enz_clickable(content, Message::SettingsPage("remote/sharing")), self.metrics)
            .aria_label(tr!("shell-desktop-sharing-enabled-open-remote-access-to-stop-sharing", "arg0" => permission.to_owned()))
            .id("desktop-sharing-enabled".into()).into_element())
    }

    /// Whether a bar layout item takes a place on the bar. The Assistant button
    /// follows the Assistant's entry choice instead of the item's visibility.
    fn bar_item_shown(&self, id: &str, enabled: bool) -> bool {
        if id == enzimos_shell::bar_layout::ASSISTANT {
            self.desired_settings.assistant_bar_button()
        } else {
            enabled
        }
    }

    pub(crate) fn bar_island_keys(&self) -> Vec<String> {
        use enzimos_shell::bar_layout::Section;
        Section::ALL
            .iter()
            .flat_map(|section| self.desired_settings.layout.items(*section))
            .filter(|item| self.bar_item_shown(item.id(), item.enabled()))
            .flat_map(|item| {
                let menu = (item.id() == "builtin.controls"
                    && self.desired_settings.accessibility_menu)
                    .then(|| "builtin.accessibility".to_owned());
                let keyboard = (item.id() == "builtin.controls"
                    && self.desired_settings.osk_button)
                    .then(|| "builtin.osk".to_owned());
                menu.into_iter()
                    .chain(keyboard)
                    .chain([item.id().to_owned()])
            })
            .chain(
                self.live_apart()
                    .then(|| "builtin.activity".to_owned()),
            )
            .chain(
                self.remote_sharing
                    .filter(|_| self.desired_settings.sharing_indicator)
                    .map(|_| "builtin.sharing".to_owned()),
            )
            .chain(
                self.capture_status_shown()
                    .then(|| "builtin.capture-status".to_owned()),
            )
            .collect()
    }

    pub(crate) fn bar_item(&self, id: &str, primary: bool, width: f32) -> Option<Element<'_, Message>> {
        if self
            .dock
            .surface_element
            .as_ref()
            .is_some_and(|(owner, element)| {
                element == id
                    && self
                        .plugin
                        .live
                        .get(&owner.id)
                        .is_some_and(|live| live.owner == *owner && live.authority.is_active())
            })
        {
            return if primary
                && self.dock_active()
                && self.dock.preferences.position == enzimos_shell::dock::Position::Bar
                && !self.dock.entries.is_empty()
            {
                let side_padding = self
                    .metrics
                    .islands
                    .filter(|style| !style.joined_bar)
                    .map_or(0, |style| style.padding);
                Some(
                    container(self.dock_icons(crate::dock_ui::Origin::Bar, false))
                        .padding([0, side_padding])
                        .center_y(f32::from(self.metrics.bar))
                        .into(),
                )
            } else {
                None
            };
        }
        match id {
            "builtin.applications" => Some(self.applications_button()),
            "builtin.notifications" if enzimos_shell::desktop_session::mode().managed() => {
                Some(self.notification_bell())
            }
            "builtin.notifications" => None,
            "builtin.clipboard" => enzimos_shell::desktop_session::mode()
                .managed()
                .then(|| self.clipboard_bar_item(primary)),
            "builtin.desktops" => Some(workspace_view::indicator(self)),
            "builtin.controls" => {
                let mut corner = row![].spacing(8).align_y(iced::Alignment::Center);
                // The clock shows it in a desktop with a panel for it.
                if !enzimos_shell::desktop_session::mode().managed()
                    && let Some(recording) = self.recording_indicator()
                {
                    corner = corner.push(recording);
                }
                Some(corner.push(control_center::status_button(self)).into())
            }
            "builtin.clock" if enzimos_shell::desktop_session::mode().managed() => {
                Some(self.live_clock(width))
            }
            "builtin.clock" => Some(
                container(
                    enz_text(&self.clock)
                        .size_px(f32::from(self.metrics.text))
                        .weight_rung(enzui_theme::WeightRung::Medium)
                        .into_element(),
                )
                .padding([
                    0,
                    self.metrics
                        .islands
                        .map_or(0, |_| self.metrics.bar_padding(10)),
                ])
                .into(),
            ),
            _ => self.plugin_bar(id, primary),
        }
    }

    fn osk_item(&self) -> Element<'_, Message> {
        enzimos_shell::bar_item::trigger(
            enz_clickable(
                enz_icon("keyboard")
                    .size(f32::from(self.metrics.icon))
                    .into_element(),
                Message::ToggleOsk,
            ),
            self.metrics,
        )
        .aria_label(if self.osk.shown() {
            tr("shell-hide-on-screen-keyboard")
        } else {
            tr("shell-show-on-screen-keyboard")
        })
        .id("on-screen-keyboard".into())
        .into_element()
    }

    pub(crate) fn bar_zone(
        &self,
        section: enzimos_shell::bar_layout::Section,
        width: f32,
        primary: bool,
    ) -> Option<Element<'_, Message>> {
        let phone = self.phone_in(section);
        let middle = section == enzimos_shell::bar_layout::Section::Middle;
        let end = section == enzimos_shell::bar_layout::Section::End;
        let activity = end
            .then(|| self.live_item(width))
            .flatten()
            .map(|view| ("builtin.activity", view));
        let sharing = middle
            .then(|| self.sharing_indicator())
            .flatten()
            .map(|view| ("builtin.sharing", view));
        let capture = (section == enzimos_shell::bar_layout::Section::End)
            .then(|| self.capture_status())
            .flatten()
            .map(|view| ("builtin.capture-status", view));
        let items: Vec<_> = activity
            .into_iter()
            .chain(
                self.desired_settings
                    .layout
                    .items(section)
                    .iter()
                    .filter(|i| self.bar_item_shown(i.id(), i.enabled()))
                    .flat_map(|i| {
                        let menu = (i.id() == "builtin.controls"
                            && self.desired_settings.accessibility_menu)
                            .then(|| ("builtin.accessibility", self.accessibility_item()));
                        let keyboard = (i.id() == "builtin.controls"
                            && self.desired_settings.osk_button)
                            .then(|| ("builtin.osk", self.osk_item()));
                        let view = if i.id() == enzimos_shell::bar_layout::ASSISTANT {
                            Some(self.assistant_item(section, width, primary))
                        } else {
                            self.bar_item(i.id(), primary, width)
                        };
                        menu.into_iter()
                            .chain(keyboard)
                            .chain(view.map(|view| (i.id(), view)))
                    }),
            )
            .chain(sharing)
            .chain(capture)
            .map(|(id, view)| {
                let mut island = container(view)
                    .id(iced::advanced::widget::Id::from(format!("bar-island-{id}")))
                    .height(f32::from(self.metrics.bar))
                    .align_y(iced::Alignment::Center);
                if phone && matches!(id, "builtin.activity" | "builtin.clock") {
                    island = island.width(Length::Fluid(
                        iced::advanced::graphics::core::length::Constraint::Max,
                    ));
                }
                match self.metrics.islands {
                    Some(style) if !style.joined_bar && (!primary || !self.bar_glass_on) => {
                        let surface = self.tokens().palette.surface;
                        let radius = self.metrics.island_radius();
                        island
                            .style(move |_| container::Style {
                                background: Some(surface.into()),
                                border: iced::Border {
                                    radius: radius.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            })
                            .into()
                    }
                    // Keep the rim visible when wallpaper and island have similar tones.
                    Some(style) if !style.joined_bar => {
                        let radius = self.metrics.island_radius();
                        let rim = if self.light {
                            Color::from_rgba(0.0, 0.0, 0.0, 0.08)
                        } else {
                            Color::from_rgba(1.0, 1.0, 1.0, 0.06)
                        };
                        island
                            .style(move |_| container::Style {
                                border: iced::Border {
                                    radius: radius.into(),
                                    width: 1.0,
                                    color: rim,
                                },
                                ..Default::default()
                            })
                            .into()
                    }
                    _ => island.into(),
                }
            })
            .collect();
        (!items.is_empty()).then(|| {
            let mut zone = row(items);
            if phone {
                zone = zone.width(Length::Fit);
            }
            zone.spacing(
                self.metrics
                    .islands
                    .filter(|style| !style.joined_bar)
                    .map_or(18.0, |style| f32::from(style.gap)),
            )
            .height(f32::from(self.metrics.bar))
            .align_y(iced::Alignment::Center)
            .into()
        })
    }

    /// The width a side of the bar may take: a third, or all that a lone clock leaves.
    pub(crate) fn bar_side_room(&self, width: f32) -> f32 {
        const CLOCK: f32 = 240.0;
        let lone_clock = self.sharing_indicator().is_none()
            && self
                .desired_settings
                .layout
                .items(enzimos_shell::bar_layout::Section::Middle)
                .iter()
                .filter(|item| self.bar_item_shown(item.id(), item.enabled()))
                .all(|item| {
                    item.id() == "builtin.clock"
                        || (item.id() != enzimos_shell::bar_layout::ASSISTANT
                            && self.bar_item(item.id(), true, width).is_none())
                });
        // Without the ends and the gaps between the sections.
        let third = (width - 40.0).max(0.0) / 3.0;
        if lone_clock {
            third.max((width - CLOCK) / 2.0)
        } else {
            third
        }
    }

    pub(crate) fn bar_contents(&self, width: f32, primary: bool) -> Element<'_, Message> {
        use enzimos_shell::bar_layout::Section;
        use enzui_widgets::scroll_view::{Axis, enz_scroll_view};
        let items = Section::ALL.map(|section| (section, self.bar_zone(section, width, primary)));
        let count = items
            .iter()
            .filter(|(_, item)| item.is_some())
            .count()
            .max(1) as f32;
        let spacing = enzui_theme::SpacingScale::default();
        let separate = self.metrics.islands.filter(|style| !style.joined_bar);
        let inset = if separate.is_some() {
            enzui_theme::SpaceToken::None
        } else {
            enzui_theme::SpaceToken::Md
        };
        let gap = separate.map_or(enzui_theme::SpaceToken::Sm, |style| {
            enzui_theme::SpaceToken::Custom(f32::from(style.gap))
        });
        let separators = if separate.is_some() { count - 1.0 } else { 2.0 };
        let available = (width - 2.0 * inset.resolve(&spacing) - separators * gap.resolve(&spacing))
            .max(0.0);
        let limit = (available / count).max(28.0);
        let phone_end = self.phone_in(Section::End);
        let phone_elsewhere = self.phone_in(Section::Start) || self.phone_in(Section::Middle);
        let mut zones = enz_toolbar_row()
            .center_absolute(true)
            .inset(inset)
            .zone_spacing(gap)
            .spacing_scale(spacing)
            .height(f32::from(self.metrics.bar));
        for (section, item) in items {
            if let Some(item) = item {
                let has_dock = primary
                    && self.dock_active()
                    && self.dock.preferences.position == enzimos_shell::dock::Position::Bar
                    && self.dock.surface_element.as_ref().is_some_and(|(_, dock)| {
                        self.desired_settings
                            .layout
                            .items(section)
                            .iter()
                            .any(|item| item.enabled() && item.id() == dock)
                    });
                // The row keeps the middle to what the sides leave.
                let phone = self.phone_in(section);
                let zone_limit = if section == Section::Middle {
                    width
                } else if phone_end {
                    // Stop and the status icons can need more than half a narrow
                    // bar. Keep a third for the other side and move the middle as needed.
                    if section == Section::End {
                        available * 2.0 / 3.0
                    } else {
                        available / 3.0
                    }
                } else if phone_elsewhere && (phone || section == Section::End) {
                    available / 2.0
                } else {
                    limit.max(self.bar_side_room(width))
                };
                // Measure the fixed icons before the phone name. A horizontal
                // scroller would give the name unlimited room.
                let scroll = if phone {
                    item
                } else {
                    enz_scroll_view(item)
                        .axis(Axis::Horizontal)
                        .width(Length::Shrink)
                        .height(f32::from(self.metrics.bar))
                        .id(format!("bar-scroll-{}", section.key()).into())
                        .backdrop(self.tokens().palette.surface)
                        .into_element()
                };
                let scroll = if has_dock {
                    crate::plugin_applications::dock_scroll::dock_scroll(
                        scroll,
                        self.dock.bar_scroll.clone(),
                        true,
                    )
                } else {
                    scroll
                };
                let view = container(scroll)
                    .width(Length::Shrink.max(zone_limit))
                    .into();
                zones = match section {
                    Section::Start => zones.start(view),
                    Section::Middle => zones.center(view),
                    Section::End => zones.end(view),
                };
            }
        }
        zones.into_element()
    }
    pub(crate) fn panel_view(&self) -> Element<'_, Message> {
        let palette = self.window_tokens(Some(self.panel)).palette;
        let zones = iced::widget::responsive(move |size| self.bar_contents(size.width, true))
            .height(f32::from(self.metrics.bar));
        let zones = enzimos_shell::bar_geometry::observe(
            zones.into(),
            self.bar_island_keys(),
            self.bar_applied_epoch,
            Message::BarGeometry,
        );
        let islands = self.metrics.islands;
        let radius = self.metrics.island_radius();
        let continuous = islands.is_none_or(|style| style.joined_bar);
        let bar_bounds = iced::Rectangle::new(
            iced::Point::new(islands.map_or(0.0, |style| f32::from(style.side_gap)), 0.0),
            self.bar_size,
        );
        let bar_bounds = iced::Rectangle {
            width: (bar_bounds.width - 2.0 * bar_bounds.x).max(0.0),
            ..bar_bounds
        };
        let joined_glass = self.bar_glass_on && islands.is_some_and(|style| style.joined_bar);
        let rim = if self.light {
            Color::from_rgba(0.0, 0.0, 0.0, 0.08)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.06)
        };
        let bar = container(zones)
            .padding([
                0,
                if islands.is_some_and(|style| !style.joined_bar) {
                    0
                } else {
                    12
                },
            ])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: (continuous && !joined_glass).then_some(palette.surface.into()),
                border: iced::Border {
                    radius: if islands.is_some() { radius } else { 0.0 }.into(),
                    width: if joined_glass { 1.0 } else { 0.0 },
                    color: rim,
                },
                ..Default::default()
            });
        let bar = container(bar)
            .padding([0.0, islands.map_or(0.0, |style| f32::from(style.side_gap))])
            .width(Length::Fill)
            .height(Length::Fill);
        let regions = if continuous && self.bar_geometry.is_some() && bar_bounds.width > 0.0 {
            vec![(bar_bounds, radius)]
        } else {
            self.bar_geometry
                .as_ref()
                .map_or_else(Vec::new, |(_, geometry)| {
                    geometry
                        .islands
                        .iter()
                        .map(|island| (island.clip, radius))
                        .collect()
                })
        };
        let bar = enzimos_shell::desktop_glass::fixed_glass(
            bar.into(),
            enzimos_shell::desktop_glass::WindowGlass {
                input: self.bar_glass.clone(),
                style: self.chrome_glass().filter(|_| self.bar_glass_on),
                tint: self.glass_tint(self.panel, self.tokens().palette.surface),
                light_ink: self.window_ink(self.panel),
                reduced_motion: self.tokens().motion.reduced_motion,
                shadow: enzimos_shell::desktop_frame::bar_glass_shadow(
                    self.desired_settings.bar_shadow,
                    self.light,
                    self.bar == BarEdge::Bottom,
                ),
                pending: self.bar_glass_pending,
            },
            regions,
        );
        iced::widget::mouse_area(enzui_widgets::motion::motion(
            bar,
            self.chrome_shown(),
            enzui_widgets::motion::MotionEffect::Fade,
        ))
        .on_press(Message::DismissBarRegions)
        .on_right_press(Message::DismissRegions)
        .on_middle_press(Message::DismissRegions)
        .into()
    }

    pub(crate) fn launcher_view(&self) -> Element<'_, Message> {
        let palette = self.window_tokens(self.launcher).palette;
        let heading = row![
            enz_text(tr("shell-applications"))
                .size(TextSize::Title2)
                .into_element(),
            iced::widget::space().width(Length::Fill),
            enz_toolbar_icon("x", Message::HideLauncher)
                .tokens(self.window_icon_tokens(self.launcher))
                .aria_label(tr("shell-close-launcher"))
                .tooltip("")
                .id("close-launcher".into())
                .into_element(),
        ]
        .align_y(iced::Alignment::Center);
        let filtered: Vec<_> = self
            .launcher_apps
            .iter()
            .filter(|app| app.matches(&self.query))
            .collect();
        let mut search = enz_search_field(&self.query, Message::Search)
            .placeholder(tr("shell-search-apps"))
            .id("launcher-search")
            .width(Length::Fill);
        if let Some(app) = filtered.first() {
            search = search.on_submit(Message::Launch(app.target.clone()));
        }
        let cells: Vec<CellFn<'_, Message>> = filtered
            .into_iter()
            .map(|entry| {
                let icon_path = entry.icon.as_deref();
                let enabled = !self.launching;
                Box::new(move || {
                    let icon: Element<'_, Message> = match icon_path {
                        Some(path) => {
                            container(enzimos_shell::icon_theme::source(path).into_element(64.0))
                                .center(64)
                                .into()
                        }
                        None => {
                            let icon_name = if entry.fallback_icon.is_empty() {
                                "grid-2x2"
                            } else {
                                entry.fallback_icon.as_str()
                            };
                            container(
                                enz_icon(icon_name)
                                    .size(32.0)
                                    .tint(palette.text)
                                    .into_element(),
                            )
                            .center(64)
                            .style(move |_| container::Style {
                                background: Some(palette.surface_elevated.into()),
                                border: iced::Border {
                                    radius: 14.0.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            })
                            .into()
                        }
                    };
                    let mut content = column![
                        icon,
                        enz_text(entry.name.as_str())
                            .size_px(enzui_theme::text_scale::effective().apply_px(14.0))
                            .into_element(),
                    ]
                    .spacing(6)
                    .align_x(iced::Alignment::Center);
                    if !entry.description.is_empty() {
                        content = content.push(
                            enz_text(entry.description.as_str())
                                .size_px(enzui_theme::text_scale::effective().apply_px(11.0))
                                .muted_on(palette.surface)
                                .into_element(),
                        );
                    }
                    enz_clickable(content, Message::Launch(entry.target.clone()))
                        .aria_label(tr!("shell-open-3", "arg0" => entry.name.clone()))
                        .description(entry.description.as_str())
                        .id(format!("app-{}", entry.id).into())
                        .enabled(enabled)
                        .width(Length::Fill)
                        .height(144)
                        .padding(8)
                        .radius(12.0)
                        .border_width(0.0)
                        .align_x(iced::Alignment::Center)
                        .into_element()
                }) as CellFn<'_, Message>
            })
            .collect();
        let mut body = column![heading, search.into_element()].spacing(22);
        if cells.is_empty() {
            body = body.push(enz_text(tr("shell-no-matching-applications")).into_element());
        } else {
            body = body.push(
                iced::widget::scrollable(
                    enz_responsive_grid(cells)
                        .columns_wide(3)
                        .columns_medium(3)
                        .columns_narrow(3)
                        .columns_compact(2)
                        .gap(SpaceToken::Md)
                        .into_element(),
                )
                .height(Length::Fill),
            );
        }
        if let Some(error) = &self.error {
            body = body.push(enz_text(error).into_element());
        }
        let island = self.launcher_geometry.is_some();
        container(body)
            .padding(28)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: (!island).then_some(palette.surface.into()),
                ..Default::default()
            })
            .into()
    }
}
