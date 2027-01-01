use super::{Message, SettingsApp};
use enzimos_shell::i18n::tr;
use enzimos_shell::settings_catalog::Category;
use enzimos_shell::tr;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    stepper::enz_stepper,
};
use iced::{Element, Length, widget::container};

const HIGHLIGHT_TINT: f32 = 0.08;
const COMPACT_HIGHLIGHT_GAP: f32 = 4.0;

/// The settings on other pages that `page` links to, with the link's title and icon.
fn related_routes(page: Category) -> &'static [(&'static str, &'static str, &'static str)] {
    match page {
        Category::Accessibility => &[
            ("sizing/text_size", "shell-text-size", "a-large-small"),
            ("appearance/style", "shell-high-contrast", "contrast"),
            ("keyboard/shortcuts", "shell-keyboard-shortcuts", "keyboard"),
        ],
        Category::Apps => &[("apps/permissions", "shell-app-permissions", "shield")],
        Category::DateTime => &[("keyboard/layouts", "shell-input-sources", "keyboard")],
        Category::Display => &[("power/blank", "shell-blank-screen", "monitor-off")],
        Category::PrivacySecurity => &[
            ("users/profile", "shell-password-and-sign-in", "key-round"),
            (
                "power/lock",
                "shell-lock-after-the-screen-turns-off",
                "lock",
            ),
            ("network/firewall", "shell-firewall", "shield-check"),
        ],
        _ => &[],
    }
}

impl SettingsApp {
    pub(super) fn section_card<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
    ) -> enzui_widgets::card::EnzCard<'a, Message> {
        super::sections::section_with_scale(self.header_scale(), content)
    }
    /// Links to settings on other pages that people also look for on `page`.
    /// Search only finds the settings themselves.
    pub(super) fn related_settings(&self, page: Category) -> Option<Element<'_, Message>> {
        let rows: Vec<_> = related_routes(page)
            .iter()
            .filter_map(|&(route, title, icon)| {
                let entry = enzimos_shell::settings_catalog::find(route)?;
                self.route_shown(entry).then(|| {
                    super::settings_row(tr(title))
                        .icon(icon)
                        .subtitle(entry.category().title())
                        .action("", Message::Reveal(route))
                        .id(format!("related-{route}").into())
                        .into_element()
                })
            })
            .collect();
        (!rows.is_empty()).then(|| {
            self.section_card(iced::widget::Column::with_children(rows).spacing(2))
                .title(tr("shell-related-settings"))
                .description(tr("shell-these-live-on-other-pages"))
                .into_element()
        })
    }
    pub(super) fn section_card_for<'a>(
        &self,
        route: &str,
        content: impl Into<Element<'a, Message>>,
    ) -> super::sections::SectionCard<'a, Message> {
        super::sections::section_for_scaled(self.header_scale(), route, content)
    }
    pub(super) fn preview_frame<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let theme = self.tokens();
        let palette = theme.palette;
        let label = iced::widget::row![
            enzui_widgets::enz_icon("eye")
                .size(enzui_theme::text_scale::effective().apply_px(14.0))
                .into_element(),
            enzui_widgets::enz_text(enzimos_shell::i18n::tr("shell-preview"))
                .size_px(enzui_theme::text_scale::effective().apply_px(12.0))
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .muted_on(palette.background)
                .into_element(),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        container(iced::widget::column![label, content.into()].spacing(10))
            .padding(12)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(palette.background.into()),
                border: iced::Border {
                    radius: enzui_theme::text_defaults::shape_radius(|shape| shape.card).into(),
                    width: 1.0,
                    color: palette.border,
                },
                ..Default::default()
            })
            .into()
    }
    fn header_scale(&self) -> f32 {
        self.text_px(1.0)
    }
    pub(super) fn controls_live(&self) -> bool {
        !self.closing && !self.suspended.get()
    }
    // Dependent rows stay mounted and readable while inert, so a reader can see
    // what the governing preference controls before turning it on.
    pub(super) fn dependent<T>(&self, active: bool, rows: impl FnOnce() -> T) -> T {
        let restore = self.suspended.replace(!active || self.suspended.get());
        let built = rows();
        self.suspended.set(restore);
        built
    }
    pub(super) fn mark_control_anchor<'a>(
        &self,
        key: &str,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        container(content)
            .id(self.scoped(format!("setting-{key}")))
            .width(Length::Fill)
            .into()
    }
    pub(super) fn mark_setting<'a>(
        &self,
        key: &str,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        self.setting_target(key, content, true)
    }
    pub(super) fn anchor_setting<'a>(
        &self,
        key: &str,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        self.setting_target(key, content, false)
    }
    /// Marks a control narrower than its card. The highlight hugs the control
    /// and rounds with it.
    pub(super) fn mark_compact_setting<'a>(
        &self,
        key: &str,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let target = container(content)
            .id(self.scoped(format!("setting-{key}")))
            .padding(COMPACT_HIGHLIGHT_GAP);
        self.highlighted_target(key, target, 999.0)
    }
    fn setting_target<'a>(
        &self,
        key: &str,
        content: impl Into<Element<'a, Message>>,
        decorate: bool,
    ) -> Element<'a, Message> {
        self.search_popup.note_row(key);
        let target = container(content)
            .id(self.scoped(format!("setting-{key}")))
            .width(Length::Fill);
        if !decorate {
            return target.into();
        }
        self.highlighted_target(
            key,
            target,
            enzui_theme::text_defaults::shape_radius(|shape| shape.row),
        )
    }
    fn highlighted_target<'a>(
        &self,
        key: &str,
        target: iced::widget::Container<'a, Message>,
        radius: f32,
    ) -> Element<'a, Message> {
        let opacity = self.highlight.opacity();
        if self.highlighted != Some(key) || opacity == 0.0 || self.in_popup() {
            return target.into();
        }
        self.highlight_box(target, radius, opacity)
    }
    /// Highlights something an update brought, for as long as it is shown.
    pub(super) fn mark_new<'a>(
        &self,
        id: String,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let target = container(content).id(self.scoped(id)).width(Length::Fill);
        if self.in_popup() {
            return target.into();
        }
        let radius = enzui_theme::text_defaults::shape_radius(|shape| shape.row);
        self.highlight_box(target, radius, 1.0)
    }
    fn highlight_box<'a>(
        &self,
        target: iced::widget::Container<'a, Message>,
        radius: f32,
        opacity: f32,
    ) -> Element<'a, Message> {
        let accent = self.tokens().palette.accent;
        target
            .style(move |_| container::Style {
                background: Some(accent.scale_alpha(HIGHLIGHT_TINT * opacity).into()),
                border: iced::Border {
                    color: accent.scale_alpha(opacity),
                    width: 2.0,
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into()
    }
    /// The surface behind a setting's text, including its highlight.
    pub(super) fn setting_backdrop(&self, key: &str) -> iced::Color {
        let palette = self.tokens().palette;
        if self.highlighted == Some(key) && !self.in_popup() {
            palette
                .background
                .mix(palette.accent, HIGHLIGHT_TINT * self.highlight.opacity())
        } else {
            palette.background
        }
    }
    pub(super) fn switch_setting<'a>(
        &self,
        key: &'static str,
        value: bool,
        on_change: impl Fn(bool) -> Message + 'a,
    ) -> Element<'a, Message> {
        self.switch_setting_noted(key, value, self.row_note(key).unwrap_or(""), on_change)
    }
    pub(super) fn switch_setting_noted<'a>(
        &self,
        key: &'static str,
        value: bool,
        note: impl Into<String>,
        on_change: impl Fn(bool) -> Message + 'a,
    ) -> Element<'a, Message> {
        let entry = enzimos_shell::settings_catalog::find(key).expect("Registered switch setting");
        self.mark_setting(
            key,
            crate::settings_app::settings_row(entry.title())
                .icon(enzimos_shell::settings_catalog::icon(key).unwrap_or(""))
                .subtitle(note.into())
                .id_prefix(self.scoped(format!("control-{key}")))
                .switch(value, on_change)
                .enabled(self.controls_live())
                .into_element(),
        )
    }
    pub(super) fn number_setting<'a>(
        &'a self,
        key: &'static str,
        value: i32,
        min: i32,
        max: i32,
        unit: &str,
        on_change: impl Fn(i32) -> Message + 'a,
    ) -> Element<'a, Message> {
        let Some(entry) = enzimos_shell::settings_catalog::find(key) else {
            return iced::widget::space().into();
        };
        if matches!(key, "quick-search/rows" | "notifications/count") {
            return self.mark_setting(
                key,
                crate::settings_app::settings_row(entry.title())
                    .icon(enzimos_shell::settings_catalog::icon(key).unwrap_or(""))
                    .control(
                        enz_stepper(value, on_change)
                            .min(min)
                            .max(max)
                            .value_text(format!("{value}{unit}"))
                            .id(self.scoped(format!("control-{key}")))
                            .enabled(self.controls_live())
                            .into_element(),
                    )
                    .enabled(self.controls_live())
                    .into_element(),
            );
        }
        let Message::Change(template) = on_change(value) else {
            return iced::widget::space().into();
        };
        let spec = super::numeric::Spec {
            key: key.into(),
            epoch: self.numeric.epoch,
            popup: self.in_popup(),
            value,
            min,
            max,
            unit: unit.into(),
            template,
        };
        if spec.current(&self.settings).is_none() || spec.change(min).is_err() {
            return iced::widget::space().into();
        }
        self.mark_setting(key, self.numeric_view(spec, entry.title()))
    }
    /// A slider beside its value, and a button when the row has one, in the same
    /// columns on every row of a page.
    pub(super) fn slider_width(&self) -> f32 {
        if self.in_popup() { 160.0 } else { 240.0 }
    }
    pub(super) fn slider_control<'a>(
        &self,
        slider: impl Into<Element<'a, Message>>,
        value: impl Into<String>,
        button: Option<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let value = enzui_widgets::enz_text(value)
            .size_px(self.text_px(12.0))
            .muted_on(self.tokens().palette.surface)
            .into_element();
        iced::widget::row![
            container(slider).width(self.slider_width()),
            container(value)
                .width(44.0)
                .align_x(iced::alignment::Horizontal::Right),
        ]
        .push(button)
        .spacing(10)
        .align_y(iced::Alignment::Center)
        .into()
    }
    pub(super) fn action_setting<'a>(
        &self,
        key: &'static str,
        verb: &'a str,
        icon: &'static str,
        kind: ButtonKind,
        on_click: Message,
    ) -> Element<'a, Message> {
        if self.in_popup() {
            return self.page_link_row(key);
        }
        let entry = enzimos_shell::settings_catalog::find(key).expect("Registered action setting");
        let mut row = crate::settings_app::settings_row(entry.title());
        if key == "notifications/clear"
            && self.settings.notifications.policy.history
            && let Some((generation, count)) = self.saved_notifications
            && count > 0
            && generation == self.settings.notifications.policy.history_generation
        {
            row = row.suffix(
                enzui_widgets::text::enz_text(enzimos_shell::i18n::count(
                    "notifications-saved-count", count,
                ))
                    .muted_on(self.tokens().palette.surface)
                    .into_element(),
            );
        }
        self.mark_setting(
            key,
            row
                .icon(enzimos_shell::settings_catalog::icon(key).unwrap_or(""))
                .id_prefix(self.scoped(format!("control-{key}")))
                .control(
                    enz_button(verb, on_click)
                        .kind(kind)
                        .icon(icon)
                        .id(self.scoped(format!("control-{key}-button")).into())
                        .enabled(self.controls_live())
                        .into_element(),
                )
                .enabled(self.controls_live())
                .into_element(),
        )
    }
    pub(super) fn setting_info<'a>(&self, key: &'static str) -> Element<'a, Message> {
        let id = self.scoped(key.into());
        let open = self.menu.as_ref() == Some(&id);
        let trigger = enzui_widgets::toolbar_icon::enz_toolbar_icon(
            "info", Message::Menu(id.clone(), !open),
        )
        .aria_label(tr("shell-details"))
        .tooltip("")
        .id(id.clone().into())
        .into_element();
        let text = open.then(|| {
            enzui_widgets::text::enz_text(tr(key)).wrap(true).into_element()
        });
        enzui_widgets::popover::enz_popover(trigger, text, move || Message::Menu(id.clone(), false))
            .width(300.0)
            .label(tr("shell-details"))
            .into_element()
    }

    pub(super) fn choice_setting<'a>(
        &self,
        key: &'static str,
        current: impl Into<String>,
        choices: Vec<(String, Message)>,
    ) -> Element<'a, Message> {
        let note = match key {
            "windows/compose_key" => self.compose_altgr_note().unwrap_or_default(),
            _ => self.row_note(key).unwrap_or("").into(),
        };
        self.choice_setting_with_note(key, current, choices, note)
    }
    pub(super) fn choice_setting_with_note<'a>(
        &self,
        key: &'static str,
        current: impl Into<String>,
        choices: Vec<(String, Message)>,
        note: impl Into<std::borrow::Cow<'static, str>>,
    ) -> Element<'a, Message> {
        let entry = enzimos_shell::settings_catalog::find(key).expect("Registered choice setting");
        let current = current.into();
        let menu = self.scoped(key.into());
        let row = crate::settings_app::settings_row(entry.title());
        let (row, width) = if key == "windows/compose_key" {
            let size = enzui_theme::text_scale::effective().apply_px(13.0);
            let width = current.chars().count() as f32 * size * 0.56 + 66.0;
            (row.suffix(self.setting_info("compose-example")), width)
        } else {
            let width = value_menu_width(
                std::iter::once(current.as_str())
                    .chain(choices.iter().map(|(label, _)| label.as_str())),
            );
            (row, width)
        };
        self.mark_setting(
            key,
            row
                .icon(enzimos_shell::settings_catalog::icon(key).unwrap_or(""))
                .subtitle(note.into())
                .subtitle_wrap(true)
                .id_prefix(self.scoped(format!("control-{key}")))
                .accessory_width(width)
                .label_min_width(choice_label_width(entry.title()).min(width))
                .value_menu(
                    current,
                    self.menu.as_ref() == Some(&menu),
                    Message::Menu(menu.clone(), true),
                    Message::Menu(menu, false),
                    choices,
                )
                .enabled(self.controls_live())
                .into_element(),
        )
    }

    fn compose_altgr_note(&self) -> Option<std::borrow::Cow<'static, str>> {
        use enzimos_shell::desktop_preferences::ComposeKey;

        let preferences = &self.settings.compositor;
        if ComposeKey::from_value(preferences.compose_key.into()) != ComposeKey::RightAlt {
            return None;
        }
        let keyboard = match &self.system.sign_in {
            Some(system) => preferences.keyboard_with_system(system),
            None => preferences.sign_in_keyboard(),
        };
        let mut cached = self.compose_altgr.borrow_mut();
        let _ = cached.take_if(|(previous, _)| *previous != keyboard);
        let (_, loss) = cached.get_or_insert_with(|| {
            let loss = keyboard.right_alt_compose_altgr_loss();
            (keyboard, loss)
        });
        if loss.lost.is_empty() {
            return None;
        }
        if !loss.kept {
            return Some(tr("shell-compose-key-altgr-note").into());
        }
        let layouts = loss
            .lost
            .iter()
            .map(|entry| self.system.layout_label(entry))
            .collect::<Vec<_>>()
            .join(", ");
        Some(
            tr!(
                "shell-compose-key-altgr-note-some",
                "count" => loss.lost.len(),
                "layouts" => layouts
            )
            .into(),
        )
    }
    fn row_note(&self, key: &str) -> Option<&'static str> {
        Some(match key {
            "shell/material" => tr("shell-material-description"),
            "shell/assistant_entry"
                if self.settings.assistant_entry
                    == enzimos_shell::settings::AssistantEntry::Automatic =>
            {
                tr("shell-assistant-entry-automatic-note")
            }
            "shell/assistant_entry"
                if self.settings.assistant_entry
                    == enzimos_shell::settings::AssistantEntry::Corner =>
            {
                tr(match self.settings.shell_style {
                    enzimos_shell::shell_style::ShellStyle::Frame => {
                        "shell-assistant-entry-frame-note"
                    }
                    enzimos_shell::shell_style::ShellStyle::Islands => "shell-assistant-entry-note",
                })
            }
            "shell/assistant_autohide" => tr("shell-assistant-autohide-note"),
            "shell/chrome_color" => tr("shell-chrome-color-note"),
            "windows/focus_pointer" => tr("shell-moving-the-pointer-over-a-window-focuses-it"),
            "windows/switcher_all_desktops" => tr("shell-switcher-all-desktops-note"),
            "windows/super_key" => tr("shell-super-key-note"),
            "power/lid" => tr("shell-lid-docked-note"),
            "updates/metered" => tr("shell-metered-updates-note"),
            "windows/restore_apps" => tr(
                "shell-reopens-the-apps-that-were-open-when-you-last-logged-out-or-shut-down-each-o",
            ),
            "wallpaper/pause_idle" => tr(
                "shell-a-live-wallpaper-dims-and-stops-moving-after-five-minutes-without-input-to-s",
            ),
            "accessibility/reduce_motion" => {
                tr("shell-turns-off-window-animations-and-asks-every-enzui-app-to-keep-still")
            }
            _ => return None,
        })
    }
}

/// Room for the longest choice, so a value such as "Same as the desktop" is
/// never cut short and the trigger does not change width when it changes.
pub(super) fn value_menu_width<'a>(labels: impl IntoIterator<Item = &'a str>) -> f32 {
    let size = enzui_theme::text_scale::effective().apply_px(13.0);
    let longest = labels
        .into_iter()
        .map(|label| label.chars().count())
        .max()
        .unwrap_or(0);
    (longest as f32 * size * 0.56 + 36.0).clamp(160.0, 300.0)
}

fn choice_label_width(title: &str) -> f32 {
    let tokens = crate::settings_app::settings_row_tokens();
    let size = enzui_theme::text_scale::effective().apply_px(14.0);
    title.chars().count() as f32 * size * 0.56 + tokens.icon_slot + tokens.gap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_links_lead_to_settings_on_other_pages() {
        for page in Category::ALL {
            for (route, ..) in related_routes(page) {
                let setting = enzimos_shell::settings_catalog::find(route);
                assert!(setting.is_some_and(|s| s.category() != page), "{route}");
            }
        }
    }
}
