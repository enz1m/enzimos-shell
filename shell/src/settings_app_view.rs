use super::*;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::tr;
use iced::widget::prewarm::intent;

/// Vertical padding around a sidebar section label.
const SECTION_PADDING_Y: f32 = 5.0;
impl SettingsApp {
    pub(super) fn publish_text_size(&self) {
        let before = i18n::current_label_index();
        i18n::select(self.settings.language);
        if i18n::current_label_index() != before {
            std::thread::spawn(enzimos_shell::settings_catalog::prepare_search);
        }
        i18n::select_formats(self.settings.formats);
        let factor = self.themes.as_ref().map_or_else(
            || self.settings.effective_metrics().text_scale(),
            |themes| themes.text_scale().factor(),
        );
        let (scale, _) = enzui_theme::text_scale::TextScale::admit(factor);
        enzui_theme::text_scale::publish(scale);
    }
    pub(super) fn text_px(&self, px: f32) -> f32 {
        px * self.themes.as_ref().map_or_else(
            || self.settings.effective_metrics().text_scale(),
            |themes| themes.text_scale().factor(),
        )
    }
    pub(super) fn tokens(&self) -> EnzTheme {
        let mode = self.theme_mode();
        let mut theme = self.themes.as_ref().map_or_else(
            || {
                let mut theme = if self.settings.light {
                    EnzTheme::light()
                } else {
                    EnzTheme::dark()
                };
                self.theme.document().apply(&mut theme, mode);
                self.settings
                    .fonts
                    .apply_to_theme(&mut theme, self.theme.document(), mode);
                theme
            },
            |themes| themes.theme().clone(),
        );
        if self.themes.is_none() {
            enzimos_shell::settings::apply_text_scale(
                &mut theme,
                self.settings.effective_metrics().text_scale(),
            );
        }
        theme
    }
    pub(super) fn theme(&self) -> iced::Theme {
        self.tokens().iced_theme()
    }
    /// Settings can also run without a window, for the Assistant.
    pub(super) fn ai_page_shown(&self) -> bool {
        self.page == super::Page::Ai && self.window.is_some() && !self.closing
    }
    pub(super) fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            enzimos_shell::keyboard_light::subscription().map(Message::KeyboardLight),
            if self.storage.running() {
                iced::time::every(std::time::Duration::from_millis(150))
                    .map(|_| Message::Storage(super::storage::Step::Tick))
            } else {
                Subscription::none()
            },
            if self.minimized {
                window::events().filter_map(|(_, event)| {
                    matches!(event, window::Event::Focused).then_some(Message::Restored)
                })
            } else if !self.closing && self.page == Page::Shell
                && self.tab(self.page) == Some("dock/enabled") && self.dock_route_shown("enabled")
            {
                Subscription::run(dock_page)
            } else {
                Subscription::none()
            },
            if self.assistant.config.is_some() && !self.closing {
                self.assistant
                    .terminal
                    .changes()
                    .map(|()| Message::Assistant(assistant_settings::Message::ConfigChanged))
            } else {
                Subscription::none()
            },
            iced::time::every(self.tick_period()).map(|_| Message::Tick),
            if self.ai_page_shown() {
                iced::time::every(std::time::Duration::from_secs(3))
                    .map(|_| Message::LocalAi(super::local_ai_settings::Message::RefreshStatus))
            } else {
                Subscription::none()
            },
            self.files_watch
                .as_ref()
                .map_or_else(Subscription::none, |watch| {
                    watch.subscription().map(|_| Message::FilesChanged)
                }),
            enzimos_shell::ai_readiness::changes().map(|usable| Message::AssistantAi(usable.ai)),
            window::close_requests().map(|_| Message::Close),
            window::open_events().map(Message::Opened),
            self.shortcut_capture_subscription(),
            self.search_subscription(),
            if self.page == Page::Notifications && self.settings.notifications.policy.history {
                let generation = self.settings.notifications.policy.history_generation;
                Subscription::run_with(
                    (self.store.path().to_owned(), generation, self.files_read_at),
                    |(path, generation, _)| {
                        let path = path.clone();
                        let generation = *generation;
                        iced::futures::stream::once(async move {
                            let count = tokio::task::spawn_blocking(move || {
                                let now = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH).ok()?;
                                let store = Store::at(path).ok()?;
                                Some(store.read_notification_history(now.as_millis() as u64).ok()?.len())
                            }).await.ok().flatten();
                            Message::SavedNotificationCount(generation, count)
                        })
                    },
                )
            } else {
                Subscription::none()
            },
            if self.page == Page::Keyboard {
                enzimos_shell::shortcut_map::key_labels_subscription().map(|labels| {
                    Message::Shortcuts(shortcuts_settings::Message::KeyLabels(labels))
                })
            } else {
                Subscription::none()
            },
            self.chrome.subscription().map(Message::WindowState),
            self.microphone_window_events(),
            self.themes
                .as_ref()
                .map_or_else(Subscription::none, |themes| {
                    themes
                        .subscription()
                        .map(|event| Message::SharedTheme(Box::new(event)))
                }),
            window::resize_events().map(|(id, size)| Message::WindowResized(id, size)),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, status, window| {
                    if let Some(direction) = enzui_core::focus::traversal_from_event(&event, status)
                    {
                        return Some(Message::Traverse(direction, window));
                    }
                    use iced::keyboard::{Event, Key, Modifiers, key::Named};
                    // Handle navigation shortcuts before Captured because focused text inputs
                    // capture Alt+Arrow keys on Linux even when empty.
                    if let iced::Event::Keyboard(Event::KeyPressed {
                        key: Key::Named(named),
                        modifiers,
                        ..
                    }) = &event
                    {
                        if *modifiers == Modifiers::ALT {
                            match named {
                                Named::ArrowLeft => return Some(Message::NavigateBack),
                                Named::ArrowRight => return Some(Message::NavigateForward),
                                _ => {}
                            }
                        } else if modifiers.is_empty() {
                            match named {
                                Named::BrowserBack => return Some(Message::NavigateBack),
                                Named::BrowserForward => return Some(Message::NavigateForward),
                                _ => {}
                            }
                        }
                    }
                    if status == iced::event::Status::Captured {
                        return None;
                    }
                    let iced::Event::Keyboard(Event::KeyPressed {
                        key,
                        physical_key,
                        modifiers,
                        ..
                    }) = event
                    else {
                        return None;
                    };
                    if key == Key::Named(Named::Escape) && modifiers.is_empty() {
                        return Some(Message::Escape);
                    }
                    (modifiers == Modifiers::CTRL
                        && key
                            .to_latin(physical_key)
                            .is_some_and(|c| c.eq_ignore_ascii_case(&'f')))
                    .then_some(Message::FindSetting)
                },
            ),
            iced::event::listen_with_interest(
                iced::event::Interest::POINTER,
                |event, status, _| {
                    if status == iced::event::Status::Captured {
                        return None;
                    }
                    match event {
                        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                            iced::mouse::Button::Back,
                        )) => Some(Message::NavigateBack),
                        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                            iced::mouse::Button::Forward,
                        )) => Some(Message::NavigateForward),
                        _ => None,
                    }
                },
            ),
            numeric::subscription(),
            navigation::interrupt_subscription(),
            self.highlight.subscription(),
            self.agent.subscription(),
            self.file_chooser.subscription(),
            self.process_subscription(),
            self.controller_subscription(),
            self.developer_subscription(),
            self.background_subscription(),
            self.remote_subscription(),
            if self.page == Page::Network {
                enzimos_shell::network_connectivity::subscription().map(|_| Message::Connectivity)
            } else {
                Subscription::none()
            },
            if self.page == Page::Sound {
                enzimos_shell::privacy::subscription().map(|_| Message::AudioChanged)
            } else {
                Subscription::none()
            },
            self.recovery_key_subscription(),
            if self.page == Page::Updates && !self.closing {
                Subscription::batch([
                    enzimos_shell::session_activity::subscription().map(|activity| {
                        Message::System(system_pages::Message::Live(
                            system_pages::LiveMessage::Session(activity),
                        ))
                    }),
                    iced::event::listen_with_interest(
                        iced::event::Interest::WINDOW,
                        |event, _, _| {
                            matches!(event, iced::Event::Window(window::Event::Focused)).then_some(
                                Message::System(system_pages::Message::Live(
                                    system_pages::LiveMessage::Refresh,
                                )),
                            )
                        },
                    ),
                ])
            } else {
                Subscription::none()
            },
            if self.page == Page::Appearance && self.wallpaper.preview_started.is_some() {
                window::frames().map(|_| Message::WallpaperFrame)
            } else {
                Subscription::none()
            },
            if (self.navigation.moving() && self.navigation_ready() && !self.reading)
                || (self.controls.focus_pending.is_some()
                    || (self.reveal_pending && self.reveal_ready())
                    || self.sidebar_reveal_ready()
                    || self.numeric.focus_pending.is_some()
                    || self.numeric.reveal_pending.is_some())
                    && !self.reading
            {
                window::frames().map(|_| Message::RevealFrame)
            } else {
                Subscription::none()
            },
        ])
    }
    pub(super) fn view(&self) -> Element<'_, Message> {
        i18n::localizer().view(|| self.localized_view())
    }
    fn localized_view(&self) -> Element<'_, Message> {
        let theme = self.tokens();
        let _defaults = enzui_theme::text_defaults::TextDefaultsScope::enter(&theme);
        let _scale =
            enzui_theme::text_scale::TextScaleScope::enter(theme.typography.scale_factor());
        ROW_ICON_SCALE.with(|cell| cell.set(f32::from(self.settings.metrics.icon) / 16.0));
        let page = self.window_view(&theme);
        // Mounted while no dialog is open too, so opening one keeps the
        // page's state (its scroll position) under it.
        #[derive(Clone, Copy)]
        enum Open {
            Permissions,
            Plugin,
            Providers,
            ThemeColor,
            Assistant,
            Background,
            RecoveryKey,
            Fingerprint,
        }
        let (dialog, label, open) = if let Some(dialog) = self.background_details_dialog() {
            (
                Some(dialog),
                tr("shell-background-activity"),
                Open::Background,
            )
        } else if let Some(dialog) = self.recovery_key_dialog() {
            (Some(dialog), tr("shell-recovery-key"), Open::RecoveryKey)
        } else if let Some(dialog) = self.fingerprint_dialog() {
            (Some(dialog), tr("shell-fingerprint-add"), Open::Fingerprint)
        } else if let Some(dialog) = self.app_permissions_dialog() {
            (Some(dialog), tr("shell-app-permissions"), Open::Permissions)
        } else if let Some(dialog) = self.plugin_details_dialog() {
            (Some(dialog), tr("shell-plugin-details"), Open::Plugin)
        } else if let Some(dialog) = self.search_providers_dialog() {
            (
                Some(dialog),
                tr("shell-apps-that-add-results"),
                Open::Providers,
            )
        } else if let Some(dialog) = self.theme_custom_dialog() {
            (Some(dialog), tr("shell-custom-colour"), Open::ThemeColor)
        } else if let Some(dialog) = self.assistant_dialog() {
            (Some(dialog), tr("shell-assistant"), Open::Assistant)
        } else {
            (None, "", Open::Permissions)
        };
        let generation = self.sandbox_generation();
        let host =
            enzui_widgets::modal_host::enz_modal_host(page, dialog, move |event| match open {
                Open::Permissions => {
                    Message::Sandbox(sandbox_settings::Message::Host(generation, event))
                }
                Open::Plugin => Message::Plugin(plugins_settings::Message::Host(event)),
                Open::Providers => {
                    Message::SearchSettings(quick_search_settings::Message::ProvidersHost(event))
                }
                Open::ThemeColor => Message::ThemeEdit(theme_settings::Edit::Host(event)),
                Open::Assistant => Message::Assistant(assistant_settings::Message::Host(event)),
                Open::Background => {
                    Message::Background(background_settings::Message::DetailHost(event))
                }
                Open::RecoveryKey => system_pages::recovery_key_host(event),
                Open::Fingerprint => system_pages::fingerprint_host(event),
            })
            .label(label);
        let page = match self
            .sandbox_focus()
            .filter(|_| matches!(open, Open::Permissions))
        {
            Some(focus) => host.scoped_to(focus).into_element(),
            None => host.into_element(),
        };
        let page = enzui_widgets::confirm_dialog::confirm_dialog_host(
            page,
            self.removal_dialog(),
            |event| Message::Removal(removal::Message::Dialog(event)),
        );
        let mut notices = Vec::new();
        if let Some(error) = &self.error {
            notices.push(
                enzui_widgets::notice_stack::EnzNotice::new(
                    "settings-error",
                    i18n::label(error).to_owned(),
                    enzui_widgets::toast::ToastTone::Error,
                )
                .on_dismiss(Message::DismissError(error.clone())),
            );
        }
        if let Some(notice) = self.users_notice() {
            notices.push(notice);
        }
        if self
            .display_colors
            .iter()
            .any(|o| o.name.is_empty() && o.hdr_note == "disconnected")
        {
            notices.push(enzui_widgets::notice_stack::EnzNotice::new(
                "hdr-disconnected",
                tr("shell-hdr-disconnected"),
                enzui_widgets::toast::ToastTone::Warning,
            ));
        }
        if let Some(confirm) = self.display_confirm_notice() {
            notices.push(confirm);
        }
        let overlay = (!notices.is_empty())
            .then(|| enzui_widgets::notice_stack::enz_notice_stack(notices).into_element());
        let page = enzui_widgets::toast_host::enz_toast_layer(
            self.background_host(page),
            overlay,
            enzui_widgets::toast_host::ToastOverlayPlacement::default().centred(),
        );
        self.file_chooser.view(page)
    }
    fn window_view(&self, theme: &EnzTheme) -> Element<'_, Message> {
        use enzui_widgets::{app_shell::ShellTokens, sidebar_row::SidebarRowTokens};
        let scale = theme.typography.scale_factor().factor();
        let row_tokens = SidebarRowTokens::from_palette(&theme.palette);
        let sidebar_theme = theme.clone();
        let top_level_tokens = SidebarRowTokens {
            row_padding_x: 4.0,
            icon_gap: 4.0,
            row_height: (36.0 * scale).max(36.0),
            ..row_tokens
        };
        enz_app_shell(|| self.page_view())
            .layout(ShellLayout::TitlebarSidebarContent)
            .tokens(
                ShellTokens::default()
                    .sidebar_width(theme.sizing.sidebar_width + 24.0)
                    .content_minimum(460.0)
                    .pane_gutter(0.0),
            )
            .breakpoints(theme.breakpoints)
            .on_window_gesture(Message::Window)
            .maximized(self.chrome.maximized())
            .fullscreen(self.chrome.fullscreen())
            .titlebar(move || {
                enz_title_bar()
                    .leading(
                        enzui_widgets::toolbar_icon::enz_toolbar_icon(
                            "navigation.back",
                            Message::HistoryButton(false),
                        )
                        .aria_label(tr("shell-navigation-back"))
                        .tooltip("")
                        .id(navigation::BACK_BUTTON.into())
                        .enabled(
                            (self.navigation.can_go_back() || self.storage.inside())
                                && !self.closing,
                        )
                        .into_element(),
                    )
                    .leading(
                        enzui_widgets::toolbar_icon::enz_toolbar_icon(
                            "navigation.forward",
                            Message::HistoryButton(true),
                        )
                        .aria_label(tr("shell-forward"))
                        .tooltip("")
                        .id(navigation::FORWARD_BUTTON.into())
                        .enabled(self.navigation.can_go_forward() && !self.closing)
                        .into_element(),
                    )
                    .center(self.search_field())
                    .id("settings-window")
                    .into_element()
            })
            .sidebar_titlebar(|| enz_title_bar().title(tr("shell-settings")).into_element())
            .sidebar(move || {
                use enzimos_shell::settings_catalog::Category;
                let theme = &sidebar_theme;
                let mut categories = enz_sidebar_content().spacing_scale(theme.spacing);
                let mut group = None;
                let mut folder = None;
                for category in Category::ALL {
                    if !self.layout_preview && category == Category::Notifications
                        || !self.category_available(category)
                    {
                        continue;
                    }
                    if group != Some(category.group()) {
                        if group.is_some() {
                            categories = categories.push(
                                iced::widget::container(
                                    enzui_widgets::divider::enz_divider().into_element(),
                                )
                                .padding([6, 8]),
                            );
                        }
                        group = Some(category.group());
                        categories = categories.push(
                            iced::widget::container(
                                enzui_widgets::section_header::enz_section_header::<Message>(
                                    category.group().title(),
                                )
                                .title_size(self.text_px(11.0))
                                .subtle_on(sidebar_backdrop(&theme.palette))
                                .into_element(),
                            )
                            .padding(
                                iced::Padding::default()
                                    .left(12.0)
                                    .top(if group == Some(Category::ALL[0].group()) {
                                        0.0
                                    } else {
                                        2.0
                                    })
                                    .bottom(2.0),
                            ),
                        );
                    }
                    let sections = self.sections(category);
                    match category.folder() {
                        None if sections.len() <= 1 || !super::tabs::tabs(category).is_empty() => {
                            categories = categories.push(intent(
                                enz_sidebar_row(
                                    category.title(),
                                    Message::Category(category, true),
                                )
                                .tokens(top_level_tokens)
                                .icon(category.icon())
                                .id(format!("settings-category-{}", category.page()).into())
                                .selected(self.page == category)
                                .enabled(!self.closing)
                                .into_element(),
                                Message::Prewarm(category),
                            ));
                        }
                        None => {
                            let active = self.page == category;
                            let expanded = self.navigation.expanded == Some(category);
                            categories = categories.push(intent(
                                self.sidebar_expander(
                                    category.title(),
                                    category.icon(),
                                    category.page(),
                                    active,
                                    expanded,
                                    Message::Category(category, true),
                                    self.sidebar_sections(
                                        sections,
                                        16.0,
                                        row_tokens,
                                        &theme.palette,
                                    ),
                                    theme,
                                ),
                                Message::Prewarm(category),
                            ));
                        }
                        Some(current) if folder == Some(current) => {}
                        Some(current) => {
                            folder = Some(current);
                            let mut pages = iced::widget::column![].spacing(2);
                            for page in current
                                .pages()
                                .filter(|page| self.category_available(*page))
                            {
                                let sections = self.sections(page);
                                let listed =
                                    sections.len() > 1 && super::tabs::tabs(page).is_empty();
                                pages = pages.push(intent(
                                    enz_sidebar_row(page.title(), Message::Page(page))
                                        .tokens(row_tokens)
                                        .icon(page.icon())
                                        .leading_indent(8.0)
                                        .id(format!("settings-category-{}", page.page()).into())
                                        .selected(
                                            self.page == page
                                                && (self.navigation.selected.is_none() || !listed),
                                        )
                                        .enabled(!self.closing)
                                        .into_element(),
                                    Message::Prewarm(page),
                                ));
                                if self.page == page && listed {
                                    pages = pages.push(self.sidebar_sections(
                                        sections,
                                        30.0,
                                        row_tokens,
                                        &theme.palette,
                                    ));
                                }
                            }
                            let active = self.page.folder() == Some(current);
                            let expanded = self
                                .navigation
                                .expanded
                                .is_some_and(|open| open.folder() == Some(current));
                            let first = current
                                .pages()
                                .find(|page| self.category_available(*page))
                                .unwrap_or(category);
                            categories = categories.push(self.sidebar_expander(
                                current.title(),
                                current.icon(),
                                current.id(),
                                active,
                                expanded,
                                Message::Category(if active { self.page } else { first }, true),
                                pages,
                                theme,
                            ));
                        }
                    }
                }
                // A page the pointer passed on its way out is not expected to open.
                iced::widget::mouse_area(
                    enzui_widgets::scroll_view::enz_scroll_view(categories.into_element())
                        .id("settings-navigation".into())
                        .scrollbar_tokens(theme.scrollbar)
                        .backdrop(theme.palette.surface)
                        .into_element(),
                )
                .on_exit(Message::Prewarm(self.page))
                .into()
            })
            .state(self.nav)
            .sidebar_label(tr("shell-settings-categories"))
            .on_sidebar_state(Message::Sidebar)
            .into()
    }
    fn sidebar_sections(
        &self,
        entries: Vec<enzimos_shell::settings_catalog::Section>,
        indent: f32,
        tokens: enzui_widgets::sidebar_row::SidebarRowTokens,
        palette: &enzui_theme::Palette,
    ) -> iced::widget::Column<'_, Message> {
        use enzui_core::semantics::{Role, Semantics};
        use enzui_widgets::{
            enz_text,
            pressable::{PressableStyle, PressableTokens, enz_pressable},
        };
        use iced::{Length, Padding, widget::container};

        let surface = PressableTokens {
            row_chip_selected_bg: tokens.selected_background,
            ..PressableTokens::from_palette(palette)
        };
        let enabled = !self.closing;
        iced::widget::column(entries.into_iter().map(|section| {
            let label = tr(section.label);
            let selected = self.navigation.selected == Some(section.route);
            let mut semantics = Semantics::new(Role::ListItem)
                .label(label)
                .selected(selected);
            if enabled {
                semantics = semantics.default_action();
            }
            let text = enz_text(label)
                .size_px(tokens.label_size)
                .wrap(true)
                .width(Length::Fill)
                .color(if !enabled {
                    tokens.disabled
                } else if selected {
                    tokens.selected_text
                } else {
                    tokens.text
                });
            // Centre a single line in the row; the padding alone left the
            // spare height below the text.
            let row_height = tokens.row_height - 2.0 * tokens.fill_inset_y;
            let text = enzui_widgets::min_height::min_height(
                text.into_element(),
                (row_height - 2.0 * SECTION_PADDING_Y).max(0.0),
            )
            .align_y(iced::Alignment::Center);
            let row = enz_pressable(text.into(), Message::Section(section.route))
                .style(PressableStyle::Row)
                .tokens(surface)
                .padding(
                    Padding::from([SECTION_PADDING_Y, tokens.row_padding_x])
                        .left(indent + tokens.row_padding_x),
                )
                .min_height(row_height)
                .radius(tokens.row_radius)
                .selected(selected)
                .enabled(enabled)
                .semantics(semantics)
                .id(format!("settings-section-{}", section.route).into());
            container(row.into_element())
                .padding([tokens.fill_inset_y, tokens.outer_gutter])
                .width(Length::Fill)
                .into()
        }))
        .spacing(2)
    }
    #[allow(
        clippy::too_many_arguments,
        reason = "The view composes independent state and actions supplied by its caller."
    )]
    fn sidebar_expander<'a>(
        &'a self,
        title: &'static str,
        icon: &'static str,
        id: &'static str,
        active: bool,
        expanded: bool,
        open: Message,
        content: iced::widget::Column<'a, Message>,
        theme: &EnzTheme,
    ) -> Element<'a, Message> {
        let palette = &theme.palette;
        let scale = theme.typography.scale_factor().factor();
        let mut tokens = enzui_widgets::expander::ExpanderTokens::from_palette(palette);
        tokens.header_height = (36.0 * scale).max(36.0);
        tokens.content_inset = 8.0;
        tokens.content_gap = 4.0;
        tokens.card_radius = enzui_theme::text_defaults::shape_radius(|shape| shape.card);
        tokens.background = if active {
            palette.surface
        } else {
            iced::Color::TRANSPARENT
        };
        tokens.title_color = if active {
            palette.text
        } else {
            palette.text_muted
        };
        let expander = enzui_widgets::expander::enz_expander(
            title,
            expanded,
            move |expanded| {
                if expanded {
                    open.clone()
                } else {
                    Message::Collapse
                }
            },
        )
        .icon(icon)
        .title_weight(enzui_theme::WeightRung::Medium)
        .id(format!("settings-category-{id}"))
        .tokens(tokens)
        .content(content.into());
        match self
            .updates_attention()
            .filter(|_| id == enzimos_shell::settings_catalog::Category::Updates.page())
        {
            Some(state) => expander
                .aria_label(format!("{title}, {state}"))
                .header_action(
                    enzui_widgets::status_dot::enz_status_dot(
                        enzui_widgets::status_dot::StatusKind::Info,
                    )
                    .decorative()
                    .into_element(),
                )
                .into_element(),
            None => expander.into_element(),
        }
    }
    pub(super) fn window_title(&self) -> String {
        tr!("shell-settings-4", "arg0" => self.page.title().to_owned())
    }
    pub(super) fn page_view(&self) -> Element<'_, Message> {
        let page = self.settings_page();
        iced::widget::prewarm::prewarm(page)
            .ahead(self.prewarm.and_then(|page| self.prewarmed_page(page)))
            .into()
    }
}

/// The fill the Settings sidebar is painted with, which its captions sit on.
fn sidebar_backdrop(palette: &enzui_theme::Palette) -> iced::Color {
    palette.surface_alt
}

fn dock_page() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(1, |_| async {
        use enzimos_shell::launcher_badges::DOCK_PAGE;
        use tokio::sync::{Mutex, oneshot};
        // A rapid return to this tab must wait for the previous release on the shared connection.
        static LEASE: Mutex<()> = Mutex::const_new(());
        let (hold, released) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _guard = LEASE.lock().await;
            if let Some(bus) = enzimos_shell::bus::session().await
                && bus.request_name(DOCK_PAGE).await.is_ok()
            {
                let _ = released.await;
                let _ = bus.release_name(DOCK_PAGE).await;
            }
        });
        std::future::pending::<()>().await;
        drop(hold);
    })
}
