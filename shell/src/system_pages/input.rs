use super::*;
use enzimos_shell::i18n::tr;
use enzimos_shell::osk_letters::{layout_badges, layout_name_translator};
use enzimos_shell::settings::Change;
use enzimos_shell::system_settings::split_layout_entry;
use enzimos_shell::tr;
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    toolbar_icon::enz_toolbar_icon,
};
use iced::widget::{column, row};

fn badge(entry: &str) -> String {
    split_layout_entry(entry).0.to_uppercase()
}

impl SettingsApp {
    pub(crate) fn touchpad_buttons_fixed(&self) -> bool {
        self.system.touchpad_buttons_fixed
    }
    pub(super) fn pointer_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let mut rows = self.compositor_rows();
        let mut take = |route: &'static str| {
            rows.remove(route)
                .expect("the input catalog contains each displayed row")
        };
        let mouse = column![
            take("windows/pointer_speed"),
            take("windows/pointer_acceleration"),
            take("windows/left_handed")
        ]
        .spacing(2);
        let scrolling =
            column![take("windows/natural_scroll"), take("windows/scroll_speed")].spacing(2);
        let touchpad = column![
            take("windows/tap_to_click"),
            take("windows/touchpad_press"),
            take("windows/disable_while_typing"),
            take("windows/gestures")
        ]
        .spacing(2);
        let body = body
            .push(
                self.section_card_for("windows/pointer_speed", mouse)
                    .title(tr("shell-mouse"))
                    .description(tr(
                        "shell-turn-acceleration-off-for-consistent-one-to-one-movement",
                    ))
                    .into_element(),
            )
            .push(
                self.section_card_for("windows/natural_scroll", scrolling)
                    .title(tr("shell-scrolling"))
                    .description(tr(
                        "shell-natural-scrolling-moves-content-with-your-fingers-like-a-phone",
                    ))
                    .into_element(),
            )
            .push(
                self.section_card_for("windows/tap_to_click", touchpad)
                    .title(tr("shell-touchpad"))
                    .description(tr("shell-applies-to-built-in-and-external-touchpads"))
                    .into_element(),
            );
        match self.desktop_status_note() {
            Some(note) => body.push(note),
            None => body,
        }
    }
    fn layouts_view<'a>(&'a self) -> Element<'a, Parent> {
        let route = "keyboard/layouts";
        let Some((all, system)) = &self.system.layouts else {
            return self.mark_setting(route, self.loading_row());
        };
        let name = |code: &str| self.system.layout_label(code);
        let mut current: Vec<String> = self
            .settings
            .compositor
            .layouts()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let own = !current.is_empty();
        let mut rows = column![].spacing(2);
        if !own {
            current.clone_from(system);
        }
        let badges = layout_badges(current.iter().map(|entry| split_layout_entry(entry).0));
        for (index, (code, badge)) in current.iter().zip(badges).enumerate() {
            let mut controls = row![].spacing(6).align_y(iced::Alignment::Center);
            if index > 0 {
                let mut reordered = current.clone();
                let moved = reordered.remove(index);
                reordered.insert(0, moved);
                controls = controls.push(
                    enz_button(
                        tr("shell-make-default"),
                        Parent::Change(Change::KeyboardLayouts(reordered)),
                    )
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id(format!("layout-default-{code}").into())
                    .enabled(self.controls_live())
                    .into_element(),
                );
            }
            if own || current.len() > 1 {
                let mut remaining = current.clone();
                remaining.remove(index);
                controls = controls.push(
                    enz_toolbar_icon("x", Parent::Change(Change::KeyboardLayouts(remaining)))
                        .aria_label(tr!("shell-remove-3", "arg0" => name(code).clone()))
                        .tooltip("")
                        .id(format!("layout-remove-{code}").into())
                        .enabled(self.controls_live())
                        .into_element(),
                );
            }
            let row = crate::settings_app::settings_row(name(code))
                .subtitle(if index == 0 {
                    format!("{badge} · {}", tr("shell-default"))
                } else {
                    badge
                })
                .icon("keyboard")
                .control(controls)
                .into_element();
            rows = rows.push(if index == 0 {
                self.mark_setting(route, row)
            } else {
                row
            });
        }
        if current.len() < enzimos_shell::desktop_preferences::MAX_LAYOUTS {
            let base = current;
            match &self.system.layout_query {
                None => {
                    rows = rows.push(
                        crate::settings_app::settings_row(tr("shell-add-a-layout"))
                            .icon("plus")
                            .action(
                                "",
                                Parent::System(Message::LayoutQuery(Some(String::new()))),
                            )
                            .id("keyboard-add-layout".into())
                            .enabled(self.controls_live())
                            .into_element(),
                    );
                }
                Some(query) => rows = rows.push(self.layout_picker(all, &base, query)),
            }
        }
        if own && let Some(row) = self.sign_in_row() {
            rows = rows.push(row);
        }
        rows.into()
    }
    /// Whether the sign-in screen types with these layouts, and a way to make it.
    fn sign_in_row<'a>(&'a self) -> Option<Element<'a, Parent>> {
        let sign_in = self.system.sign_in.as_ref()?;
        let wanted = self.settings.compositor.sign_in_keyboard();
        let same = wanted.same_as(sign_in);
        let codes = sign_in
            .layout
            .split(',')
            .map(str::to_uppercase)
            .collect::<Vec<_>>()
            .join(", ");
        let subtitle = match (&self.system.sign_in_error, same) {
            (Some(error), _) => error.clone(),
            (None, true) => tr("shell-sign-in-uses-these-layouts").to_owned(),
            (None, false) => tr!("shell-sign-in-uses-other-layouts", "layouts" => codes),
        };
        let row = crate::settings_app::settings_row(tr("shell-login-screen"))
            .subtitle(subtitle)
            .icon("log-in");
        Some(if same {
            row.into_element()
        } else {
            row.action(
                if self.system.sign_in_busy {
                    tr("shell-sign-in-layouts-saving")
                } else {
                    tr("shell-use-these-layouts")
                },
                Parent::System(Message::UseLayoutsAtSignIn),
            )
            .id("keyboard-sign-in-layouts".into())
            .enabled(self.controls_live() && !self.system.sign_in_busy)
            .into_element()
        })
    }
    fn layout_picker<'a>(
        &'a self,
        all: &'a [(String, String)],
        base: &[String],
        query: &'a str,
    ) -> Element<'a, Parent> {
        let localized_layout_name = layout_name_translator();
        let needle = query.trim().to_lowercase();
        let mut matches: Vec<(&String, &str)> = all
            .iter()
            .filter(|(code, label)| {
                !base.contains(code)
                    && enzimos_shell::system_settings::layout_matches(
                        code,
                        label,
                        localized_layout_name(label),
                        &needle,
                    )
            })
            .map(|(code, label)| (code, localized_layout_name(label)))
            .collect();
        matches.sort_by(|a, b| a.1.cmp(b.1));
        let mut picker = column![
            row![
                enzui_widgets::search_field::enz_search_field(query, |q| Parent::System(
                    Message::LayoutQuery(Some(q))
                ))
                .placeholder(tr("shell-search-by-language-or-country"))
                .id("keyboard-layout-search")
                .into_element(),
                enz_button(
                    tr("shell-cancel"),
                    Parent::System(Message::LayoutQuery(None))
                )
                .kind(ButtonKind::Plain)
                .id("keyboard-layout-cancel".into())
                .into_element(),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        ]
        .spacing(4);
        if matches.is_empty() {
            picker = picker.push(self.caption(tr("shell-no-layouts-match")));
        }
        let mut results = column![];
        for (code, label) in matches {
            let mut next = base.to_vec();
            next.push(code.clone());
            results = results.push(
                crate::settings_app::settings_row(label.to_owned())
                    .subtitle(badge(code))
                    .action(tr("shell-add-2"), Parent::System(Message::SetLayouts(next)))
                    .id(format!("keyboard-layout-add-{code}").into())
                    .enabled(self.controls_live())
                    .into_element(),
            );
        }
        picker = picker.push(
            enzui_widgets::scroll_view::enz_scroll_view(results)
                .height(iced::Length::Shrink.max(330.0))
                .into_element(),
        );
        iced::widget::container(picker).padding([8, 12]).into()
    }
    /// The Fcitx5 engine that Ctrl+Space switches to, among those installed.
    fn input_engine_row<'a>(&self) -> Option<iced::Element<'a, Parent>> {
        const MENU: &str = "keyboard/input_engine";
        let installed = enzimos_shell::input_method::installed_engines();
        if installed.is_empty() {
            return None;
        }
        let current = self
            .settings
            .input_method_engine
            .clone()
            .unwrap_or_else(|| enzimos_shell::input_method::initial_engine().to_owned());
        let mut choices = vec![(String::new(), tr("shell-input-engine-none"))];
        for (id, label) in enzimos_shell::input_method::ENGINES {
            if installed.contains(&id) {
                choices.push((id.to_owned(), tr(label)));
            }
        }
        let shown = choices
            .iter()
            .find(|(id, _)| *id == current)
            .map_or("", |(_, label)| *label);
        let width = crate::settings_app::components::value_menu_width(
            choices.iter().map(|(_, label)| *label),
        );
        let choices = choices
            .into_iter()
            .map(|(id, label)| {
                (
                    label.to_owned(),
                    Parent::Change(Change::InputMethodEngine(id)),
                )
            })
            .collect();
        Some(
            crate::settings_app::settings_row(tr("shell-input-engine"))
                .icon("globe")
                .id_prefix("control-keyboard-input-engine")
                .accessory_width(width)
                .value_menu(
                    shown,
                    self.menu.as_deref() == Some(MENU),
                    Parent::Menu(MENU.into(), true),
                    Parent::Menu(MENU.into(), false),
                    choices,
                )
                .enabled(self.controls_live())
                .into_element(),
        )
    }
    pub(in crate::settings_app) fn keyboard_backlight_row(
        &self,
    ) -> Option<iced::Element<'_, Parent>> {
        let light = self.keyboard_light.value?;
        let slider = light
            .slider(Parent::KeyboardLight)
            .show_value(false)
            .enabled(self.controls_live())
            .id(self.scoped("control-keyboard/backlight".into()).into())
            .into_element();
        let row = crate::settings_app::settings_row(tr("shell-keyboard-backlight"))
            .icon("keyboard")
            .control(self.slider_control(slider, format!("{}%", light.percent()), None))
            .into_element();
        Some(self.mark_setting("keyboard/backlight", row))
    }

    pub(super) fn keyboard_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let mut rows = self.compositor_rows();
        let mut take = |route: &'static str| {
            rows.remove(route)
                .expect("the input catalog contains each displayed row")
        };
        let typing = column![
            self.keyboard_backlight_row(),
            take("windows/repeat_delay"),
            take("windows/repeat_rate"),
            take("windows/caps_lock"),
            take("windows/compose_key")
        ]
        .spacing(2);
        let several = match self.settings.compositor.layouts().len() {
            0 => self
                .system
                .layouts
                .as_ref()
                .is_some_and(|(_, system)| system.len() > 1),
            n => n > 1,
        };
        // Shown inactive without the OS's Fcitx5 service, so it can be found.
        let available = enzimos_shell::input_method::available();
        let on = available && enzimos_shell::input_method::wanted(self.settings.input_method);
        let input_method = self.dependent(available, || {
            let note = if available {
                tr("shell-chinese-japanese-korean-and-other-scripts-with-fcitx5-ctrl-space-switches-be")
            } else {
                tr("shell-typing-chinese-japanese-korean-and-other-scripts-needs-fcitx5-which-is-not-i")
            };
            self.switch_setting_noted("keyboard/input_method", on, note, |on| Parent::Change(Change::InputMethod(on)))
        });
        let mut layouts = column![
            self.layouts_view(),
            // Built inside `dependent` so it is inert with a single layout.
            self.dependent(several, || self.compositor_row(
                enzimos_shell::desktop_preferences::OptionKey::LayoutSwitch
            )),
            input_method
        ]
        .spacing(2);
        if on && let Some(engine) = self.input_engine_row() {
            layouts = layouts.push(engine);
        }
        let body = body.push(self.tab_bar(enzimos_shell::settings_catalog::Category::Keyboard));
        let body = if self.shortcuts_tab() {
            body.push(self.shortcuts_view())
        } else {
            body.push(
                self.section_card_for("keyboard/layouts", layouts)
                    .title(tr("shell-layouts"))
                    .description(tr("shell-the-default-layout-is-used-when-you-start-typing-the-shortcut-moves-to-the-n"))
                    .into_element(),
            )
            .push(
                self.section_card_for("windows/repeat_delay", typing)
                    .title(tr("shell-typing"))
                    .description(tr("shell-keys-repeat-when-held-and-what-caps-lock-does"))
                    .into_element(),
            )
        };
        match self.desktop_status_note() {
            Some(note) => body.push(note),
            None => body,
        }
    }
}
