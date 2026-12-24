use super::*;
use enzimos_shell::i18n::tr;
use enzui_core::theme_file::integration::ThemeEvent;

impl SettingsApp {
    /// Shows the part of a page a route lives in when the page builds it only
    /// for the current choice, such as the wallpaper kind.
    pub(super) fn show_route_section(&mut self, route: &str) {
        use enzimos_shell::desktop_preferences::WallpaperKind;
        self.show_shortcut(route);
        if route.starts_with("sizing/")
            || route.starts_with("appearance/islands_")
                && route != "appearance/islands_sidebar_behavior"
        {
            self.shell_sizes_open = true;
        }
        if ["ai/context", "ai/add-model", "ai/speed"].contains(&route) {
            self.local_ai.open_advanced("ai/models");
        }
        if route == "ai/commands" {
            self.local_ai.open_advanced("ai/permissions");
        }
        if route == "wallpaper/color" {
            self.wallpaper.reveal_color_editor();
        }
        let shown = self
            .wallpaper
            .view_kind
            .unwrap_or_else(|| self.settings.wallpaper.resolved().kind);
        if matches!(
            route,
            "wallpaper/live"
                | "wallpaper/motion"
                | "wallpaper/pause_idle"
                | "wallpaper/hide_clock"
                | "wallpaper/hide_date"
        ) {
            self.wallpaper.view_kind = Some(WallpaperKind::Live);
        } else if route == "wallpaper/fit"
            && matches!(shown, WallpaperKind::Color | WallpaperKind::Live)
        {
            self.wallpaper.view_kind = Some(WallpaperKind::Image);
        }
    }
    // Suppress redraws when periodic reads leave both stored and visible state unchanged.
    pub(super) fn update(&mut self, message: Message) -> Task<Message> {
        let poll = match &message {
            // A display change's countdown is the only thing the tick moves on screen.
            Message::Tick if !self.display_confirm_pending() => Some(("tick", String::new())),
            Message::FilesChanged => Some(("tick", String::new())),
            Message::Loaded(_, result) => Some(("settings", format!("{result:?}"))),
            Message::DesktopStatus(status) => Some(("desktop", format!("{status:?}"))),
            Message::Wallpaper(wallpaper_settings::Message::Status(status)) => {
                Some(("wallpaper", format!("{status:?}")))
            }
            Message::Plugin(plugins_settings::Message::Read(result)) => Some((
                "plugins",
                result
                    .as_ref()
                    .map_or_else(Clone::clone, plugins_settings::Data::fingerprint),
            )),
            Message::Controls(control_editor::Message::Snapshot(system)) => {
                Some(("controls", format!("{system:?}")))
            }
            Message::System(system_pages::Message::Loaded(reading)) => {
                Some(("system", format!("{reading:?}")))
            }
            _ => None,
        };
        let previous = self.highlighted;
        let (shown, forms) = ((self.page, self.shown_part()), self.open_forms());
        let task = self.update_message(message);
        if (self.page, self.shown_part()) != shown {
            self.local_ai.close_account_forms();
        }
        let mut task = Task::batch([task, self.settle_forms(shown, &forms), self.settle_chat()]);
        if self.highlighted != previous {
            self.highlight = navigation::Highlight::Pending;
        }
        if self.wallpaper.light != self.settings.light {
            // A bundled still's preview follows the appearance to its other variant.
            let before = self.wallpaper.displayed(&self.settings.wallpaper);
            self.wallpaper.light = self.settings.light;
            if self.page == super::Page::Appearance && !self.closing {
                task = Task::batch([
                    task,
                    self.wallpaper
                        .refresh_preview(&self.settings.wallpaper, before, false),
                ]);
            }
        }
        let capture = if !self.shortcuts_tab() || self.closing {
            self.cancel_shortcut_capture()
        } else {
            Task::none()
        };
        let task = Task::batch([task, capture, self.sync_microphone()]);
        let Some((kind, answer)) = poll else {
            return task;
        };
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (
            answer,
            &self.error,
            &self.wallpaper.status,
            &self.desktop_status,
            self.page,
        )
            .hash(&mut hasher);
        let shown = hasher.finish();
        if self.polls.insert(kind, shown) == Some(shown) || kind == "tick" {
            Task::batch([task, window::invalidate(window::Invalidation::none())])
        } else {
            task
        }
    }

    pub(super) fn update_message(&mut self, message: Message) -> Task<Message> {
        if matches!(
            &message,
            Message::Change(_)
                | Message::Theme(_)
                | Message::ThemePrepared(_, _)
                | Message::AppStyle(_)
                | Message::System(
                    system_pages::Message::Request(_)
                        | system_pages::Message::SetDisplay(_)
                        | system_pages::Message::SelectDisplay(_)
                )
        ) {
            self.menu = None;
        }
        let saved = match &message {
            Message::Saved(result) => Some(result.as_ref().err().cloned()),
            _ => None,
        };
        let applied = match &message {
            Message::System(system_pages::Message::Applied(result)) => self.agent_applied(result),
            _ => Task::none(),
        };
        let task = match message {
            Message::FileChooser(message) => self.file_chooser_message(message),
            Message::Startup(message) => self.startup_message(message),
            Message::Center(event) => self.center_event(event),
            Message::ApplicationWake => self.application_wake(),
            Message::BackgroundTaskRefused(error) => {
                eprintln!("enzimos-settings: windowless task refused: {error}");
                Task::none()
            }
            Message::AgentClock(reading) => self.agent_clock_read(*reading),
            Message::AgentApproved(id, result, authority) => {
                self.agent_approved(id, result, authority)
            }
            Message::AgentCommitted(id, result) => self.agent_committed(id, result),
            Message::DesktopToolResult(call, result) => {
                self.desktop_tool_result(call, result);
                Task::none()
            }
            Message::AgentDeadline => self.agent_deadline(),
            Message::Controls(message) => self.controls_message(message),
            Message::Numeric(message) => self.numeric_message(message),
            Message::System(message) => self.system_message(message),
            Message::Users(message) => self.users_message(message),
            Message::Background(message) => self.background_message(message),
            Message::OpenDevTools => self.open_dev_tools(),
            Message::DevToolsToken(epoch, window, token) => {
                self.dev_tools_token(epoch, window, token)
            }
            Message::Opened(id) => {
                if self.window.is_some_and(|current| current != id) {
                    return Task::none();
                }
                if self.window != Some(id) {
                    self.dev_tools_launch.cancel(false);
                }
                self.window = Some(id);
                self.chrome.bind(id);
                Task::batch([
                    self.chrome
                        .update(enzui_widgets::app_shell::ShellWindowEvent::Observed(id))
                        .map(Message::WindowState),
                    window::size(id).map(move |size| Message::WindowResized(id, size)),
                    self.activate_pending_launches(id),
                ])
            }
            Message::WindowResized(id, size) => {
                if self.window == Some(id)
                    && size.width.is_finite()
                    && size.height.is_finite()
                    && size.width >= 240.0
                    && size.height >= 240.0
                    && !self.chrome.fullscreen()
                {
                    self.window_size = Some(size);
                }
                if self.window == Some(id)
                    && size.height.is_finite()
                    && size.height > 0.0
                    && self.viewport_height != size.height
                {
                    self.viewport_height = size.height;
                    Task::none()
                } else {
                    window::invalidate(window::Invalidation::none())
                }
            }
            Message::Category(category, expanded) if !self.closing => {
                if expanded {
                    self.update(Message::Page(category))
                } else {
                    self.navigation.expanded = None;
                    Task::none()
                }
            }
            Message::Category(_, _) => Task::none(),
            Message::ShellSizes(open) => {
                self.shell_sizes_open = open;
                Task::none()
            }
            Message::Collapse => {
                self.navigation.expanded = None;
                Task::none()
            }
            Message::Section(route) => {
                self.sandbox_leave();
                self.developer_leave();
                self.remote_leave();
                self.phone_leave();
                self.servers_leave();
                self.dev_tools_launch.cancel(false);
                self.section(route)
            }
            Message::PageScrolled => {
                let task = if self.closing {
                    Task::none()
                } else {
                    self.observe_scrolled_section()
                };
                Task::batch([task, window::invalidate(window::Invalidation::none())])
            }
            Message::SectionObserved(revision, route) => {
                if revision == self.navigation.spy_revision
                    && self.filter.trim().is_empty()
                    && !self.navigation.moving()
                    && let Some((route, offset)) = route.filter(|(route, _)| {
                        self.sections(self.page)
                            .iter()
                            .any(|section| section.route == *route)
                    })
                    && let Some(route) = self.navigation.observed(route, offset)
                    && self.navigation.selected != Some(route)
                {
                    self.navigation.selected = Some(route);
                    Task::none()
                } else {
                    window::invalidate(window::Invalidation::none())
                }
            }
            Message::SectionLocated(epoch, position) => {
                let ms = self.tokens().motion.ms(enzui_theme::MotionToken::Normal) * 1.5;
                self.navigation.located(
                    epoch,
                    position,
                    Duration::from_secs_f32((ms / 1000.0).clamp(0.0, 2.0)),
                );
                Task::none()
            }
            Message::InterruptScroll(reason) => {
                // Re-locate the target after reflow unless the user has scrolled away.
                let relocate = matches!(reason, navigation::Interruption::Resize)
                    && self.highlighted.is_some()
                    && (self.navigation.moving() || self.navigation.resting());
                self.navigation.interrupt_scroll(reason);
                let dismiss = matches!(reason, navigation::Interruption::User)
                    && self.highlighted.is_some()
                    && self.highlight.opacity() > 0.0;
                if matches!(reason, navigation::Interruption::User) {
                    self.reveal_pending = false;
                    self.restore_view = None;
                    self.highlight = navigation::Highlight::Hidden;
                } else if relocate {
                    self.reveal_pending = true;
                }
                if relocate || dismiss {
                    Task::none()
                } else {
                    window::invalidate(window::Invalidation::none())
                }
            }
            Message::Escape => {
                let terminal = self.update_message(Message::Assistant(
                    super::assistant_settings::Message::Terminal(
                        enzimos_shell::agent_harness::terminal::Action::Cancel,
                    ),
                ));
                return Task::batch([terminal, self.escape_form()]);
            }
            Message::FindSetting => return iced::widget::operation::focus(SEARCH_FIELD),
            Message::Traverse(direction, window) => {
                return self.traverse_focus(direction, window);
            }
            Message::ToggleSearchGroup(route) => {
                if !self.expanded_search_groups.remove(route) {
                    self.expanded_search_groups.insert(route);
                }
                Task::none()
            }
            Message::Filter(value) => {
                if self.filter.trim().is_empty() && !value.trim().is_empty() {
                    self.navigation.pre_filter = Some(self.current_location());
                } else if value.trim().is_empty() {
                    self.navigation.pre_filter = None;
                }
                self.file_chooser_leave();
                self.users_leave();
                self.sandbox_leave();
                self.developer_leave();
                self.remote_leave();
                self.phone_leave();
                self.servers_leave();
                self.backup_setup_leave();
                self.dev_tools_launch.cancel(false);
                // Reuse the keyed search cards while refining a query at the top.
                // Replacing the scroll tree also drops every shaped paragraph.
                if self.filter.trim().is_empty()
                    || value.trim().is_empty()
                    || self.navigation.scroll.get().y != 0.0
                {
                    self.navigation.reset_scroll();
                }
                self.navigation.cancel();
                self.navigation.selected = None;
                self.controls.navigation();
                self.numeric.cancel();
                self.nav.dismiss_overlay();
                if !self.wallpaper.busy {
                    self.image_purpose = super::ImagePurpose::Desktop;
                }
                self.filter = value.chars().take(128).collect();
                self.expanded_search_groups.clear();
                self.highlighted = None;
                self.reveal_pending = true;
                self.restore_view = None;
                self.menu = None;
                self.read_local_ai_for_search()
            }
            Message::Menu(key, open) => {
                if open && self.menu.as_ref() == Some(&key) {
                    self.menu = None;
                } else if open {
                    if key == "appearance/app_style" {
                        self.app_style.discover();
                    }
                    self.menu = Some(key);
                } else if self.menu.as_ref() == Some(&key) {
                    self.menu = None;
                }
                Task::none()
            }
            Message::Reveal(route) | Message::RevealSection(route) => {
                let section = matches!(message, Message::RevealSection(_))
                    || tabs::subpage_of(route) == Some(route);
                self.dev_tools_launch.cancel(false);
                let shown = if let Some(entry) = enzimos_shell::settings_catalog::find(route)
                    .filter(|entry| !self.route_refused(entry.route))
                {
                    self.record_history(entry.category(), Some(entry.route));
                    self.leave_page_error(entry.category());
                    self.sandbox_leave();
                    self.developer_leave();
                    self.remote_leave();
                    self.phone_leave();
                    self.servers_leave();
                    self.backup_setup_leave();
                    self.navigation.reset_scroll();
                    self.navigation.cancel();
                    self.controls.navigation();
                    self.numeric.cancel();
                    self.nav.dismiss_overlay();
                    self.users_leave();
                    self.file_chooser_leave();
                    self.startup.close();
                    if entry.category() != Page::PrivacySecurity {
                        self.disk_unlock_leave();
                    }
                    self.page = entry.category();
                    self.select_tab(entry.route);
                    self.navigation.expanded = Some(self.page);
                    self.highlight = navigation::Highlight::Pending;
                    self.highlighted = (!section).then_some(entry.route);
                    self.show_route_section(entry.route);
                    self.reveal_pending = !section;
                    self.restore_view = None;
                    let shown = if section {
                        self.go_to_section(entry.route, true)
                    } else {
                        Task::none()
                    };
                    self.filter.clear();
                    self.menu = None;
                    shown
                } else {
                    Task::none()
                };
                Task::batch([
                    shown,
                    self.read_controls(),
                    self.read_system(true),
                    self.read_users(),
                    self.read_wallpaper_gallery(),
                    self.warm_wallpaper_preview(),
                ])
            }
            Message::HighlightFrame => {
                self.highlight.advance(
                    std::time::Instant::now(),
                    self.tokens().motion.reduced_motion,
                );
                Task::none()
            }
            Message::RevealFrame => {
                let selected = self.navigation.selected;
                let navigation = self.navigation_frame();
                let focus = if let Some(id) = self.window {
                    self.numeric
                        .focus_pending
                        .take()
                        .map_or_else(Task::none, |session| {
                            let Some(editor) = self
                                .numeric
                                .editor
                                .as_ref()
                                .filter(|e| e.session == session)
                            else {
                                return Task::none();
                            };
                            let name = editor.spec.input_id();
                            Task::batch([
                                iced::widget::operation::focus(name.clone()),
                                iced_runtime::task::widget_in(
                                    id,
                                    enzui_core::focus::reveal_id(name.into()),
                                ),
                            ])
                        })
                } else {
                    Task::none()
                };
                let numeric_reveal = if let Some(id) = self.window {
                    self.numeric
                        .reveal_pending
                        .take()
                        .map_or_else(Task::none, |key| {
                            iced_runtime::task::widget_in(
                                id,
                                enzui_core::focus::reveal_id(format!("setting-{key}").into()),
                            )
                        })
                } else {
                    Task::none()
                };
                let reveal = if !self.reveal_pending || !self.reveal_ready() {
                    Task::none()
                } else if self.window.is_some() {
                    self.reveal_pending = false;
                    if let Some(route) = self.highlighted {
                        self.highlight.start(
                            std::time::Instant::now(),
                            self.tokens().motion.reduced_motion,
                        );
                        self.reveal_route(route)
                    } else if let Some(y) = self.take_restored_scroll() {
                        iced::widget::operation::scroll_to(
                            "settings-scroll",
                            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
                            iced::widget::operation::Animation::Instant,
                        )
                    } else {
                        iced::widget::operation::snap_to(
                            "settings-scroll",
                            iced::widget::scrollable::RelativeOffset::START,
                            iced::widget::operation::Animation::Instant,
                        )
                    }
                } else {
                    Task::none()
                };
                let control_focus =
                    self.controls
                        .focus_pending
                        .take()
                        .map_or_else(Task::none, |name| {
                            let reveal = self.window.map_or_else(Task::none, |id| {
                                iced_runtime::task::widget_in(
                                    id,
                                    enzui_core::focus::reveal_id(name.clone().into()),
                                )
                            });
                            Task::batch([iced::widget::operation::focus(name), reveal])
                        });
                let view = if self.navigation.selected == selected {
                    window::invalidate(window::Invalidation::none())
                } else {
                    Task::none()
                };
                Task::batch([
                    navigation,
                    focus,
                    numeric_reveal,
                    reveal,
                    control_focus,
                    view,
                ])
            }
            Message::SearchSettings(message) => self.search_settings_message(message),
            Message::Wallpaper(message) => self.wallpaper_message(message),
            Message::WallpaperFrame => {
                self.wallpaper.settle_preview();
                Task::none()
            }
            Message::PreviewAlertSound => {
                if self.controls_live() && !self.layout_preview {
                    let alerts = self.settings.notifications.policy.alerts;
                    return Task::future(async move { alerts.play() }).discard();
                }
                Task::none()
            }
            Message::PreviewNotification
                if self.layout_preview && !self.closing && !self.preview_notification_busy =>
            {
                if self.settings.notifications.policy.dnd {
                    self.error = Some(
                        tr("shell-turn-off-do-not-disturb-to-see-a-preview-notification").into(),
                    );
                    return Task::none();
                }
                self.preview_notification_busy = true;
                Task::perform(
                    notifications_settings::send_preview(),
                    Message::PreviewNotificationSent,
                )
            }
            Message::PreviewNotificationSent(result) => {
                self.preview_notification_busy = false;
                if let Err(error) = result {
                    self.error = Some(error);
                }
                Task::none()
            }
            Message::PreviewNotification => Task::none(),
            Message::DesktopStatus(status) => {
                self.desktop_status_busy = false;
                self.motion_supported = status.available;
                self.display_colors = status
                    .value
                    .as_ref()
                    .filter(|_| status.available)
                    .and_then(|value| serde_json::from_value(value["outputs"].clone()).ok())
                    .unwrap_or_default();
                self.islands_supported = status.available
                    && status
                        .value
                        .as_ref()
                        .is_some_and(|value| value["shell_style_version"] == 1);
                self.desktop_status = status.value.and_then(|value| {
                    if enzimos_shell::desktop_preferences::CompositorPreferences::from_json(Some(
                        value.get("preferences")?,
                    ))
                    .ok()?
                        != self.settings.compositor
                    {
                        return None;
                    }
                    Some(value["error"].as_str()?.chars().take(512).collect())
                });
                Task::none()
            }
            Message::Plugin(message) => self.plugin_settings_message(message),
            Message::Shortcuts(event) => self.shortcuts_message(event),
            Message::Sandbox(message) => self.sandbox_message(message),
            Message::Removal(message) => self.removal_message(message),
            Message::Assistant(message) => self.assistant_message(message),
            Message::LocalAi(message) => self.local_ai_message(message),
            Message::Noop => Task::none(),
            Message::Prewarm(page) => {
                let prewarm = (page != self.page).then_some(page);
                if prewarm == self.prewarm {
                    window::invalidate(window::Invalidation::none())
                } else {
                    self.prewarm = prewarm;
                    Task::none()
                }
            }
            Message::DismissError(error) => {
                if self.error.as_ref() == Some(&error) {
                    self.error = None;
                }
                Task::none()
            }
            Message::Page(Page::Notifications) if !self.layout_preview => Task::none(),
            Message::Page(page) if self.route_refused(page.page()) => Task::none(),
            Message::NavigateBack => self.navigate_history(false),
            Message::NavigateForward => self.navigate_history(true),
            Message::LeaveSubpage => self.leave_subpage(),
            Message::HistoryButton(forward) => self.history_button(forward),
            Message::Page(page) => {
                self.record_history(page, None);
                self.leave_page_error(page);
                self.prewarm = None;
                self.file_chooser_leave();
                self.startup.close();
                self.sandbox_leave();
                self.developer_leave();
                self.remote_leave();
                self.phone_leave();
                self.servers_leave();
                self.dev_tools_launch.cancel(false);
                if page != Page::Backups {
                    self.backup_setup_leave();
                }
                self.navigation.reset_scroll();
                self.navigation.cancel();
                self.navigation.selected = None;
                self.controls.navigation();
                self.numeric.cancel();
                self.nav.dismiss_overlay();
                if !self.wallpaper.busy {
                    self.image_purpose = super::ImagePurpose::Desktop;
                }
                self.system.layout_query = None;
                self.users_leave();
                if page != Page::PrivacySecurity {
                    self.disk_unlock_leave();
                }
                self.page = page;
                self.navigation.expanded = Some(page);
                self.filter.clear();
                self.navigation.selected = self.sections(page).first().map(|section| section.route);
                self.menu = None;
                self.highlighted = None;
                self.reveal_pending = false;
                self.restore_view = None;
                self.controls.focus_pending = None;
                Task::batch([
                    self.read_controls(),
                    self.read_wallpaper_gallery(),
                    self.warm_wallpaper_preview(),
                    self.read_system(true),
                    self.read_users(),
                ])
            }
            Message::Sidebar(nav) => {
                self.nav = nav;
                Task::none()
            }
            Message::Layout(enzimos_shell::settings_layout::Action::Reset)
                if !self.closing && self.layout_preview && !self.busy && !self.plugins.busy() =>
            {
                self.busy = true;
                self.resetting_layout = true;
                self.generation = self.generation.wrapping_add(1);
                self.error = None;
                let settings = self.store.clone();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            enzimos_shell::plugins::store::Store::for_settings(settings)?
                                .reconcile_layout(true)
                        })
                        .await
                        .map_err(|_| tr("shell-layout-reset-writer-stopped").to_owned())?
                    },
                    Message::Saved,
                )
            }
            Message::Layout(enzimos_shell::settings_layout::Action::Reset) => Task::none(),
            Message::Layout(action)
                if !self.closing && self.layout_preview && !self.resetting_layout =>
            {
                let mut layout = (*self.settings.layout).clone();
                match action.apply(&mut layout, self.settings.assistant_bar_button()) {
                    Ok(()) => self.update(Message::Change(Change::Layout {
                        expected: std::sync::Arc::clone(&self.settings.layout),
                        value: std::sync::Arc::new(layout),
                    })),
                    Err(error) => {
                        self.error = Some(error);
                        Task::none()
                    }
                }
            }
            Message::Layout(_) => Task::none(),
            Message::Change(Change::Layout { .. }) if self.resetting_layout => Task::none(),
            Message::Change(Change::ShellStyle(enzimos_shell::shell_style::ShellStyle::Islands))
                if !self.islands_supported =>
            {
                Task::none()
            }
            Message::Change(Change::Compositor(
                enzimos_shell::desktop_preferences::OptionKey::AnimationRate,
                _,
            )) if !self.motion_supported && !self.closing => {
                self.error = Some(tr("shell-animation-speed-requires-a-current-managed-desktop-this-session-will-not-be").into());
                Task::none()
            }
            Message::Change(change) if !self.closing => {
                if matches!(change, Change::Font(_)) {
                    self.font_query = None;
                }
                if let Change::Compositor(
                    enzimos_shell::desktop_preferences::OptionKey::Rounding,
                    radius,
                ) = change
                    && let Ok(radius) = u16::try_from(radius)
                {
                    if self.themes.is_some() {
                        self.theme = enzimos_shell::theme_store::Store::read(&theme_paths());
                    }
                    if let Err(error) = theme_settings::update(
                        &mut self.theme,
                        theme_settings::Action::WindowRadius(radius),
                    ) {
                        self.error = Some(error);
                        return Task::none();
                    }
                }
                if matches!(change, Change::ShellStyle(_)) {
                    self.numeric.cancel();
                    self.highlighted = None;
                    self.reveal_pending = false;
                    self.navigation.cancel();
                }
                self.generation = self.generation.wrapping_add(1);
                if let Err(error) = self.settings.preview(change.clone()) {
                    self.wallpaper.native_drop = None;
                    self.wallpaper.native_saved_path = None;
                    self.error = Some(error);
                    Task::none()
                } else {
                    if self
                        .wallpaper
                        .native_saved_path
                        .as_deref()
                        .is_some_and(|path| {
                            self.settings.wallpaper.kind
                                != enzimos_shell::desktop_preferences::WallpaperKind::Image
                                || self.settings.wallpaper.image.as_deref() != Some(path)
                        })
                    {
                        self.wallpaper.native_drop = None;
                        self.wallpaper.native_saved_path = None;
                    }
                    self.publish_text_size();
                    self.error = None;
                    if self.busy {
                        let change =
                            if let Some(index) =
                                self.pending.iter().position(|old| old.same_key(&change))
                            {
                                change.coalesce(&self.pending.remove(index).expect(
                                    "the pending index was found immediately before removal",
                                ))
                            } else {
                                change
                            };
                        self.pending.push_back(change);
                        Task::none()
                    } else {
                        self.write(change)
                    }
                }
            }
            Message::Change(_) => Task::none(),
            Message::Saved(result) => {
                self.busy = false;
                self.resetting_layout = false;
                match result {
                    Ok(mut settings) => {
                        self.opening = false;
                        // A native import is complete only once its cached image is persisted.
                        if self
                            .wallpaper
                            .native_saved_path
                            .as_deref()
                            .is_some_and(|path| {
                                if self.wallpaper.native_saved_lock {
                                    settings.session.lock_clock.background.as_deref() == Some(path)
                                } else {
                                    settings.wallpaper.kind
                                        == enzimos_shell::desktop_preferences::WallpaperKind::Image
                                        && settings.wallpaper.image.as_deref() == Some(path)
                                }
                            })
                        {
                            self.wallpaper.native_saved_path = None;
                            if let Some(drop) = self.wallpaper.native_drop.take() {
                                drop.finish();
                            }
                        } else if self.pending.is_empty()
                            && self.wallpaper.native_saved_path.is_some()
                        {
                            self.wallpaper.native_drop = None;
                            self.wallpaper.native_saved_path = None;
                        }
                        for change in &self.pending {
                            if let Err(error) = settings.preview(change.clone()) {
                                return self.update(Message::Saved(Err(error)));
                            }
                        }
                        self.settings = settings;
                        self.publish_text_size();
                        let mode = self.follow_desktop_mode();
                        let next = if let Some(next) = self.pending.pop_front() {
                            self.write(next)
                        } else if self.closing
                            && !self.plugins.busy()
                            && !self.wallpaper.pending()
                            && !self.users_pending()
                        {
                            iced::exit()
                        } else {
                            Task::none()
                        };
                        Task::batch([mode, next])
                    }
                    Err(error) => {
                        self.wallpaper.native_drop = None;
                        self.wallpaper.native_saved_path = None;
                        self.closing = false;
                        self.pending.clear();
                        self.error = Some(error);
                        self.reading = true;
                        self.read()
                    }
                }
            }
            Message::LoginSharing(message) => self.login_sharing_message(message),
            Message::Loaded(generation, result) => {
                if generation != self.generation {
                    // An edit made while the newest read was in flight outdates its
                    // snapshot; no later read will arrive to end the pending state.
                    if generation == self.read_generation && self.reading {
                        if self.busy {
                            self.reading = false;
                        } else {
                            return self.read();
                        }
                    }
                    return Task::none();
                }
                self.reading = false;
                self.opening = false;
                let mut agent = Task::none();
                if !self.busy {
                    match result {
                        Ok(settings) => {
                            self.settings = settings;
                            self.publish_text_size();
                            self.sync_wallpaper_drafts();
                            if self.reveal_pending
                                && let Some(route) = self.highlighted
                            {
                                self.show_route_section(route);
                            }
                            agent = Task::batch([
                                self.agent_settings_read(true),
                                self.follow_desktop_mode(),
                            ]);
                        }
                        Err(error) => {
                            self.error = Some(error);
                            agent = self.agent_settings_read(false);
                        }
                    }
                }
                let preview = if self.page == Page::Appearance {
                    self.warm_wallpaper_preview()
                } else {
                    Task::none()
                };
                Task::batch([agent, preview])
            }
            Message::FilesChanged if !self.busy && !self.reading => self.read_files(),
            Message::FilesChanged => Task::none(),
            Message::AssistantAi(ai) => {
                self.assistant_ai = ai;
                Task::none()
            }
            // With the folder watched, the files are read again only as a
            // safety net for a change the watch missed.
            Message::Tick
                if !self.busy
                    && !self.reading
                    && (self.files_watch.is_none()
                        || self.files_read_at.elapsed() >= Duration::from_secs(30)) =>
            {
                Task::batch([
                    self.read_files(),
                    self.system_tick(),
                    self.refresh_live_wallpaper_preview(),
                ])
            }
            Message::Tick => {
                // A windowless agent that an update replaced starts the new
                // version; the AI service refuses the old executable.
                if self.window.is_none()
                    && !self.busy
                    && enzimos_shell::system_settings::live_updates::executable_replaced()
                {
                    let error = enzimos_shell::system_settings::live_updates::restart_self();
                    eprintln!("enzimos-settings: restart into the updated version failed: {error}");
                }
                self.tick()
            }
            Message::Connectivity => self.network_changed(),
            Message::AudioChanged => self.audio_changed(),
            Message::Close | Message::Window(WindowCommand::Close) => {
                if let Some(wait) = self.finish_opt_out() {
                    return wait;
                }
                if let Some(size) = self
                    .window_size
                    .filter(|size| !super::fills_work_area(*size, super::launch_work_area()))
                {
                    super::navigation::save_window_size(size);
                }
                if self.filter.trim().is_empty()
                    && let Some(route) = self
                        .navigation
                        .selected
                        .or_else(|| self.sections(self.page).first().map(|s| s.route))
                {
                    super::navigation::save_last_view(route, self.navigation.scroll.get().y);
                }
                let displays = self.revert_display_on_close();
                self.file_chooser_leave();
                self.startup.close();
                self.sandbox_leave();
                self.developer_leave();
                self.remote_leave();
                self.phone_leave();
                self.servers_leave();
                self.dev_tools_launch.cancel(true);
                self.backup_setup_leave();
                self.navigation.cancel();
                let numeric = self
                    .numeric
                    .flush(&self.settings)
                    .map_or_else(Task::none, |change| self.update(Message::Change(change)));
                self.numeric.close();
                if !self.wallpaper.busy {
                    self.image_purpose = super::ImagePurpose::Desktop;
                }
                self.wallpaper.cancel();
                self.agent.shutdown();
                let close = if self.busy
                    || self.plugins.busy()
                    || self.wallpaper.pending()
                    || self.users_pending()
                {
                    self.closing = true;
                    Task::none()
                } else {
                    iced::exit()
                };
                match displays {
                    Some(revert) => Task::batch([numeric, revert.chain(close)]),
                    None => Task::batch([numeric, close]),
                }
            }
            Message::Window(command) => self.chrome.run_command(command),
            Message::WindowState(event) => self.chrome.update(event).map(Message::WindowState),
            Message::LockFontOpen(open) => self.lock_font_open(open),
            Message::LightBarTarget(target) => {
                self.light_bar_target = target;
                self.light_bar_editor.open = None;
                Task::none()
            }
            Message::LightBarCustom(target) => {
                self.light_bar_editor.toggle(target);
                Task::none()
            }
            Message::LightBarPreset(target, rgb) => {
                self.light_bar_editor.reset(target);
                self.update(Message::Change(Change::LightBar(target.change(rgb))))
            }
            Message::LightBarPick(target, color) => {
                let rgb = self.light_bar_editor.pick(target, color);
                if target.rgb(self.settings.light_bar) == rgb {
                    Task::none()
                } else {
                    self.update(Message::Change(Change::LightBar(target.change(rgb))))
                }
            }
            Message::LockFontMove(movement) => self.lock_font_move(movement),
            Message::LockFontSelect(family) => {
                self.menu = None;
                let change = if family == "Fredoka" {
                    enzimos_shell::session_preferences::SessionChange::LockFontReset
                } else {
                    enzimos_shell::session_preferences::SessionChange::LockFont(Some(family))
                };
                self.update(Message::Change(Change::Session(change)))
            }
            Message::LockBackgroundDropped(drop) => {
                if self.page != Page::Appearance
                    || !self.controls_live()
                    || self.wallpaper.pending()
                    || self.wallpaper.native_drop.is_some()
                    || drop.paths().len() != 1
                    || drop
                        .action()
                        .is_some_and(|action| action != enzui_widgets::file_drop::DragAction::Copy)
                {
                    return Task::none();
                }
                let Some(path) = drop.paths()[0].to_str() else {
                    return Task::none();
                };
                path.clone_into(&mut self.wallpaper.path);
                self.wallpaper.expected_digest = None;
                self.wallpaper.import_choice = None;
                self.wallpaper.native_saved_lock = true;
                self.wallpaper.native_drop = Some(drop);
                self.image_purpose = super::ImagePurpose::Lock;
                let task = self.wallpaper_import();
                if !self.wallpaper.busy {
                    self.wallpaper.native_drop = None;
                }
                task
            }
            Message::LockBackgroundChoose => self.start_image_picker(super::ImagePurpose::Lock),
            Message::FontQuery(query) => {
                self.font_query = query.map(|(slot, text)| (slot, text.chars().take(64).collect()));
                Task::none()
            }
            Message::ReduceMotion(reduced) => {
                self.theme_editor_generation = self.theme_editor_generation.wrapping_add(1);
                if self.themes.is_some() {
                    self.theme = enzimos_shell::theme_store::Store::read(&theme_paths());
                }
                if let Err(error) = theme_settings::update(
                    &mut self.theme,
                    theme_settings::Action::ReducedMotion(reduced),
                ) {
                    self.error = Some(error);
                    return Task::none();
                }
                let animations = enzimos_shell::desktop_preferences::OptionKey::Animations;
                self.update(Message::Change(enzimos_shell::settings::Change::Compositor(
                    animations,
                    i32::from(!reduced),
                )))
            }
            Message::SharedTheme(event) => {
                let Some(themes) = &mut self.themes else {
                    return Task::none();
                };
                let generation = themes.theme_generation();
                let event = match *event {
                    // The settings file decides light or dark once it is read: the
                    // portal's answer can be late or missing.
                    ThemeEvent::OsBootstrap(_) | ThemeEvent::OsChanged(_) if !self.opening => {
                        desktop_mode(self.settings.light)
                    }
                    event => event,
                };
                let task = themes
                    .update(event)
                    .map(|event| Message::SharedTheme(Box::new(event)));
                if themes.theme_generation() == generation {
                    return task;
                }
                self.app_style.refresh();
                self.theme_editor_generation = self.theme_editor_generation.wrapping_add(1);
                let generation = self.theme_editor_generation;
                let reload = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(|| {
                            enzimos_shell::theme_store::Store::read(&theme_paths())
                        })
                        .await
                        .ok()
                    },
                    move |store| {
                        store.map_or(Message::Noop, |store| {
                            Message::ThemeEditorRead(generation, Box::new(store))
                        })
                    },
                );
                // Bind glass after the rebuilt view, including when an idle window changes theme.
                let rebind = Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_millis(150)).await },
                    |()| Message::Noop,
                );
                Task::batch([task, reload, rebind])
            }
            Message::ThemeEditorRead(generation, store) => {
                if generation == self.theme_editor_generation && !self.closing {
                    self.theme = *store;
                }
                Task::none()
            }
            Message::Theme(action) => {
                self.theme_editor_generation = self.theme_editor_generation.wrapping_add(1);
                let generation = self.theme_editor_generation;
                let compositor = (matches!(&action, theme_settings::Action::Choose { .. })
                    && !self.tokens().motion.reduced_motion)
                    .then(enzimos_shell::compositor::Compositor::from_environment)
                    .and_then(Result::ok);
                Task::perform(
                    async move {
                        if let Some(compositor) = compositor {
                            compositor.appearance_transition(false).await;
                        }
                        action
                    },
                    move |action| Message::ThemePrepared(generation, action),
                )
            }
            Message::ThemePrepared(generation, _) if generation != self.theme_editor_generation => {
                Task::none()
            }
            Message::ThemePrepared(_, action) => {
                self.theme_editor_generation = self.theme_editor_generation.wrapping_add(1);
                if self.themes.is_some() {
                    self.theme = enzimos_shell::theme_store::Store::read(&theme_paths());
                }
                let chosen = match &action {
                    theme_settings::Action::Choose { before, after } => Some((*before, *after)),
                    _ => None,
                };
                let saved = match theme_settings::update(&mut self.theme, action) {
                    Ok(()) => true,
                    Err(error) => {
                        self.error = Some(error);
                        false
                    }
                };
                let mut tasks = Vec::new();
                if chosen.is_some()
                    && let Ok(compositor) = enzimos_shell::compositor::Compositor::from_environment()
                {
                    tasks.push(Task::perform(
                        async move {
                            compositor.appearance_transition(true).await;
                        },
                        |()| Message::Noop,
                    ));
                }
                if let Some((before, choices)) = chosen.filter(|_| saved) {
                    let id = choices.scheme.to_id_string();
                    if self.settings.theme_scheme.as_ref() != Some(&id) {
                        tasks.push(self.update(Message::Change(
                            enzimos_shell::settings::Change::ThemeScheme(id),
                        )));
                    }
                    if choices.corners != before.corners {
                        let rounding = enzimos_shell::desktop_preferences::OptionKey::Rounding;
                        tasks.push(self.update(Message::Change(
                            enzimos_shell::settings::Change::Compositor(
                                rounding,
                                i32::from(choices.corners.window_radius()),
                            ),
                        )));
                    }
                }
                Task::batch(tasks)
            }
            Message::ThemeEdit(edit) => self.theme_edit(edit),
            Message::AppStyle(action) => self.app_style_update(action),
        };
        self.controller_context_changed();
        let tokens = self.tokens();
        let published =
            self.themes.is_none() && enzimos_shell::font_settings::publish_text_defaults(&tokens);
        let font = enzimos_shell::font_settings::renderer_default(&tokens);
        let renderer_font =
            if self.themes.is_some() || self.renderer_font == Some(font) && !published {
                Task::none()
            } else {
                self.renderer_font = Some(font);
                iced::font::set_defaults(
                    font,
                    enzimos_shell::font_settings::renderer_text_size(&tokens),
                )
            };
        if let Some(failure) = saved {
            self.agent_saved(failure);
        }
        self.sync_night_labels();
        let follow = self.follow_wallpaper_colour();
        let background = self.background_sync();
        Task::batch([task, renderer_font, applied, follow, background])
    }
}

fn desktop_mode(light: bool) -> ThemeEvent {
    ThemeEvent::OsChanged(Box::new(if light {
        EnzTheme::light()
    } else {
        EnzTheme::dark()
    }))
}

impl SettingsApp {
    fn follow_desktop_mode(&mut self) -> Task<Message> {
        self.update_message(Message::SharedTheme(Box::new(desktop_mode(
            self.settings.light,
        ))))
    }
    fn tick(&mut self) -> Task<Message> {
        if !self.ai_page_shown() {
            self.local_ai.close_channel();
        }
        Task::batch([
            self.read_controls(),
            self.system_tick(),
            self.refresh_live_wallpaper_preview(),
        ])
    }
}
