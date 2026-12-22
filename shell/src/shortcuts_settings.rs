use super::row_form::{OpenForm, RowForm, form_row};
use super::{Message as ParentMessage, SettingsApp, settings_row};
use enzimos_shell::{
    compositor::Compositor,
    i18n::{self, tr},
    settings::Change,
    settings_catalog::Category,
    shortcut_map::{self, CustomShortcut, CustomTarget},
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    key_capture_chip::{KeyCapture, enz_key_capture_chip},
    search_field::enz_search_field,
    text::{TextSize, enz_text},
    text_field::enz_text_field,
};
use iced::{
    Element, Length, Subscription, Task,
    keyboard::Modifiers,
    widget::{column, container, row},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DRAFT: &str = "new-custom-shortcut";
const TARGET_MENU: &str = "custom-shortcut-target";

#[derive(Default)]
pub(super) struct State {
    armed: Option<String>,
    key_labels: shortcut_map::KeyLabels,
    modifiers: Modifiers,
    recording: bool,
    switching: bool,
    capture_serial: u64,
    feedback: Option<(String, String)>,
    draft: Option<(String, CustomShortcut)>,
    confirm_reset: bool,
    filter: String,
    /// The groups that show their shortcuts.
    open: Vec<&'static str>,
}
impl State {
    pub(super) fn capturing(&self) -> bool {
        self.armed.is_some()
    }
}

#[derive(Debug, Clone)]
pub(super) enum Message {
    Capture(String, KeyCapture),
    Captured(Result<String, String>),
    KeyLabels(shortcut_map::KeyLabels),
    Modifiers(Modifiers),
    Recording(bool, Result<(), String>),
    Timeout(u64),
    CancelCapture,
    Reset(String),
    ConfirmReset(bool),
    Filter(String),
    Group(&'static str, bool),
    ResetAll,
    Show,
    Shown(Result<(), String>),
    Edit(Option<String>),
    Name(String),
    Command(String),
    Target(Option<String>),
    Save,
    Cancel,
    Remove(String),
}

fn event(message: Message) -> ParentMessage {
    ParentMessage::Shortcuts(message)
}

fn feedback<'a>(error: &'a str) -> Element<'a, ParentMessage> {
    enz_text(error).size(TextSize::Footnote).into_element()
}

fn button(
    label: &'static str,
    id: impl Into<iced::advanced::widget::Id>,
    message: Message,
    enabled: bool,
) -> Element<'static, ParentMessage> {
    enz_button(tr(label), event(message))
        .id(id.into())
        .kind(ButtonKind::Secondary)
        .enabled(enabled)
        .into_element()
}

impl SettingsApp {
    pub(super) fn shortcut_capture_subscription(&self) -> Subscription<ParentMessage> {
        if self.shortcuts.armed.is_none() {
            return Subscription::none();
        }
        iced::event::listen_raw(|event_data, _, _| match event_data {
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key,
                physical_key,
                modifiers,
                repeat: false,
                ..
            }) => shortcut_map::capture_chord(&key, physical_key, modifiers)
                .map(|chord| event(Message::Captured(chord))),
            iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                Some(event(Message::Modifiers(modifiers)))
            }
            iced::Event::Window(
                iced::window::Event::Unfocused | iced::window::Event::CloseRequested,
            ) => Some(event(Message::CancelCapture)),
            _ => None,
        })
    }

    fn sync_recording(&mut self) -> Task<ParentMessage> {
        let on = self.shortcuts.armed.is_some();
        if on == self.shortcuts.recording || self.shortcuts.switching {
            return Task::none();
        }
        self.shortcuts.switching = true;
        Task::perform(
            async move {
                match Compositor::from_environment() {
                    Ok(compositor) => compositor.shortcut_recording(on).await,
                    Err(_) => Ok(()),
                }
            },
            move |result| event(Message::Recording(on, result)),
        )
    }

    pub(super) fn cancel_shortcut_capture(&mut self) -> Task<ParentMessage> {
        self.shortcuts.armed = None;
        self.shortcuts.modifiers = Modifiers::empty();
        self.sync_recording()
    }

    fn save_shortcut(&mut self, id: String, chord: Option<String>) -> Task<ParentMessage> {
        let mut preferences = self.settings.compositor.clone();
        match preferences.set_shortcut(&id, chord.as_deref()) {
            Ok(()) => {
                self.shortcuts.feedback = None;
                self.update(ParentMessage::Change(Change::Shortcut(id, chord)))
            }
            Err(reason) => {
                self.shortcuts.feedback = Some((id, reason));
                Task::none()
            }
        }
    }

    pub(super) fn shortcuts_message(&mut self, message: Message) -> Task<ParentMessage> {
        match message {
            Message::Filter(text) => {
                self.shortcuts.filter = text;
                Task::none()
            }
            Message::Group(section, open) => {
                self.shortcuts.open.retain(|other| *other != section);
                if open {
                    self.shortcuts.open.push(section);
                }
                Task::none()
            }
            Message::Show => Task::perform(
                async {
                    Compositor::from_environment()?
                        .show_shortcuts_overlay()
                        .await
                },
                |result| event(Message::Shown(result)),
            ),
            Message::Shown(result) => {
                self.error = result.err();
                Task::none()
            }
            Message::Capture(id, KeyCapture::Started) => {
                self.shortcuts.armed = Some(id);
                self.shortcuts.modifiers = Modifiers::empty();
                self.shortcuts.feedback = None;
                self.shortcuts.capture_serial = self.shortcuts.capture_serial.wrapping_add(1);
                let serial = self.shortcuts.capture_serial;
                Task::batch([
                    self.sync_recording(),
                    Task::perform(
                        async { tokio::time::sleep(Duration::from_secs(14)).await },
                        move |()| event(Message::Timeout(serial)),
                    ),
                ])
            }
            Message::KeyLabels(labels) => {
                self.shortcuts.key_labels = labels;
                Task::none()
            }
            Message::Capture(id, KeyCapture::Cleared)
                if self.shortcuts.armed.as_ref() == Some(&id) =>
            {
                self.shortcuts_message(Message::Captured(Ok(String::new())))
            }
            Message::Capture(id, KeyCapture::Cancelled)
                if self.shortcuts.armed.as_ref() == Some(&id) =>
            {
                self.cancel_shortcut_capture()
            }
            Message::Captured(chord) => {
                let Some(id) = self.shortcuts.armed.take() else {
                    return Task::none();
                };
                let resume = self.cancel_shortcut_capture();
                let chord = match chord {
                    Ok(chord) => chord,
                    Err(reason) => {
                        self.shortcuts.feedback = Some((id, reason));
                        return resume;
                    }
                };
                if id == DRAFT {
                    if let Some((id, draft)) = &mut self.shortcuts.draft {
                        let mut candidate = draft.clone();
                        candidate.chord.clone_from(&chord);
                        let mut preferences = self.settings.compositor.clone();
                        let conflict = preferences.set_custom_shortcut(id, Some(&candidate)).err();
                        if let Some(reason) = conflict.filter(|_| !draft.name.trim().is_empty()
                            && !matches!(&draft.target, CustomTarget::Command(command) if command.trim().is_empty())) {
                            self.shortcuts.feedback = Some((DRAFT.into(), reason));
                        } else {
                            draft.chord = chord;
                        }
                    }
                    resume
                } else {
                    let save = self.save_shortcut(id, Some(chord));
                    Task::batch([resume, save])
                }
            }
            Message::Modifiers(modifiers) if self.shortcuts.armed.is_some() => {
                self.shortcuts.modifiers = modifiers;
                Task::none()
            }
            Message::Recording(on, result) => {
                self.shortcuts.switching = false;
                match result {
                    Ok(()) => {
                        self.shortcuts.recording = on;
                        self.sync_recording()
                    }
                    Err(reason) => {
                        if let Some(id) = self.shortcuts.armed.take() {
                            self.shortcuts.feedback = Some((id, reason));
                        }
                        Task::none()
                    }
                }
            }
            Message::Timeout(serial) if serial == self.shortcuts.capture_serial => {
                if let Some(id) = self.shortcuts.armed.take() {
                    self.shortcuts.feedback =
                        Some((id, tr("shell-shortcuts-capture-timeout").into()));
                }
                self.cancel_shortcut_capture()
            }
            Message::CancelCapture => self.cancel_shortcut_capture(),
            Message::Reset(id) => {
                let resume = self.cancel_shortcut_capture();
                let save = self.save_shortcut(id, None);
                Task::batch([resume, save])
            }
            Message::ConfirmReset(confirm) => {
                self.shortcuts.confirm_reset = confirm;
                if confirm {
                    self.shortcuts.draft = None;
                }
                Task::none()
            }
            Message::ResetAll => {
                self.shortcuts.confirm_reset = false;
                self.shortcuts.draft = None;
                let resume = self.cancel_shortcut_capture();
                let save = self.save_shortcut(String::new(), None);
                Task::batch([resume, save])
            }
            Message::Edit(existing) => {
                self.shortcuts.confirm_reset = false;
                self.shortcuts.feedback = None;
                self.shortcuts.draft = match existing {
                    Some(id) => self
                        .settings
                        .compositor
                        .custom_shortcuts
                        .get(&id)
                        .cloned()
                        .map(|shortcut| (id, shortcut)),
                    None => {
                        let nonce = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos();
                        let id = format!("custom-{nonce:x}{:x}", std::process::id());
                        Some((
                            id,
                            CustomShortcut {
                                name: String::new(),
                                chord: String::new(),
                                target: CustomTarget::Command(String::new()),
                            },
                        ))
                    }
                };
                self.cancel_shortcut_capture()
            }
            Message::Name(name) => {
                if let Some((_, draft)) = &mut self.shortcuts.draft {
                    draft.name = name;
                }
                Task::none()
            }
            Message::Command(command) => {
                if let Some((_, draft)) = &mut self.shortcuts.draft {
                    draft.target = CustomTarget::Command(command);
                }
                Task::none()
            }
            Message::Target(action) => {
                self.menu = None;
                if let Some((_, draft)) = &mut self.shortcuts.draft {
                    draft.target = action.map_or_else(
                        || CustomTarget::Command(String::new()),
                        CustomTarget::Action,
                    );
                }
                Task::none()
            }
            Message::Save => {
                let Some((id, draft)) = self.shortcuts.draft.as_ref() else {
                    return Task::none();
                };
                let mut preferences = self.settings.compositor.clone();
                if let Err(reason) = preferences.set_custom_shortcut(id, Some(draft)) {
                    self.shortcuts.feedback = Some((DRAFT.into(), reason));
                    return Task::none();
                }
                let (id, draft) = (id.clone(), draft.clone());
                self.shortcuts.draft = None;
                self.shortcuts.feedback = None;
                let resume = self.cancel_shortcut_capture();
                let save = self.update(ParentMessage::Change(Change::CustomShortcut(
                    id,
                    Some(draft),
                )));
                Task::batch([resume, save])
            }
            Message::Cancel => {
                self.shortcuts.draft = None;
                self.shortcuts.feedback = None;
                self.cancel_shortcut_capture()
            }
            Message::Remove(id) => {
                if self
                    .shortcuts
                    .draft
                    .as_ref()
                    .is_some_and(|(editing, _)| editing == &id)
                {
                    self.shortcuts.draft = None;
                }
                self.update(ParentMessage::Change(Change::CustomShortcut(id, None)))
            }
            _ => Task::none(),
        }
    }

    fn shortcut_chip(&self, id: &str, name: &str, chord: &str) -> Element<'static, ParentMessage> {
        let armed = self.shortcuts.armed.as_deref() == Some(id);
        let prompt = if armed {
            shortcut_map::modifier_labels(enzui_core::Modifier::from_iced(self.shortcuts.modifiers))
                .chain([tr("shell-shortcuts-press-keys").to_owned()])
                .collect::<Vec<_>>()
                .join(" + ")
        } else {
            String::new()
        };
        let key = id.to_owned();
        enz_key_capture_chip(name, move |action| {
            event(Message::Capture(key.clone(), action))
        })
        .id(format!("capture-{id}").into())
        .armed(armed)
        .capture_hint(prompt)
        .empty_hint(self.shortcuts.key_labels.badge(chord))
        .invalid(
            self.shortcuts
                .feedback
                .as_ref()
                .is_some_and(|(key, _)| key == id),
        )
        .enabled(self.controls_live())
        .into()
    }

    fn shortcut_feedback(&self, id: &str) -> Option<Element<'_, ParentMessage>> {
        self.shortcuts
            .feedback
            .as_ref()
            .filter(|(key, _)| key == id)
            .map(|(_, reason)| feedback(reason))
    }

    pub(super) fn shortcut_form(&self) -> Option<OpenForm> {
        if !self.shortcuts_tab() {
            return None;
        }
        let Some((id, _)) = &self.shortcuts.draft else {
            return self.shortcuts.confirm_reset.then(|| OpenForm {
                name: "reset".into(),
                opener: "shortcut-reset-all".into(),
                busy: false,
                close: event(Message::ConfirmReset(false)),
            });
        };
        let known = self.settings.compositor.custom_shortcuts.contains_key(id);
        Some(OpenForm {
            name: id.clone(),
            opener: if known {
                format!("shortcut-edit-{id}")
            } else {
                "shortcut-custom-add".into()
            },
            busy: false,
            close: event(Message::Cancel),
        })
    }

    fn custom_shortcut_editor<'a>(
        &'a self,
        opener: Element<'a, ParentMessage>,
        draft: &'a CustomShortcut,
    ) -> Element<'a, ParentMessage> {
        let options = std::iter::once((
            tr("shell-shortcuts-command").to_owned(),
            event(Message::Target(None)),
        ))
        .chain(shortcut_map::CUSTOM_ACTIONS.iter().filter_map(|(id, _)| {
            Some((
                i18n::label(shortcut_map::action(id)?.name).to_owned(),
                event(Message::Target(Some((*id).into()))),
            ))
        }))
        .collect::<Vec<_>>();
        let selection = match &draft.target {
            CustomTarget::Command(_) => tr("shell-shortcuts-command"),
            CustomTarget::Action(id) => {
                shortcut_map::action(id).map_or("", |action| i18n::label(action.name))
            }
        };
        let width =
            super::components::value_menu_width(options.iter().map(|(label, _)| label.as_str()));
        let target = form_row(tr("shell-shortcuts-run"))
            .accessory_width(width)
            .value_menu(
                selection,
                self.menu.as_deref() == Some(TARGET_MENU),
                ParentMessage::Menu(TARGET_MENU.into(), true),
                ParentMessage::Menu(TARGET_MENU.into(), false),
                options,
            )
            .into_element();
        let mut fields = column![
            enz_text_field(tr("shell-shortcuts-name"), "", &draft.name, |name| event(
                Message::Name(name)
            ))
            .into_element(),
            target,
        ];
        if let CustomTarget::Command(command) = &draft.target {
            fields = fields.push(
                enz_text_field(tr("shell-shortcuts-command"), "", command, |command| {
                    event(Message::Command(command))
                })
                .into_element(),
            );
        }
        fields = fields.push(
            form_row(tr("shell-keyboard-shortcut"))
                .control(self.shortcut_chip(DRAFT, tr("shell-keyboard-shortcut"), &draft.chord))
                .into_element(),
        );
        if let Some(error) = self.shortcut_feedback(DRAFT) {
            fields = fields.push(error);
        }
        RowForm::new(opener, fields)
            .buttons(
                enz_button(tr("shell-cancel"), event(Message::Cancel))
                    .id("shortcut-editor-cancel".into()),
                enz_button(tr("shell-save"), event(Message::Save))
                    .id("shortcut-editor-save".into())
                    .enabled(self.controls_live()),
            )
            .view(self)
    }

    pub(super) fn shortcuts_tab(&self) -> bool {
        self.page == Category::Keyboard && self.tab(self.page) == Some("keyboard/shortcuts")
    }

    /// Opens the group that holds the shortcut at `route`.
    pub(super) fn show_shortcut(&mut self, route: &str) {
        let Some(action) = shortcut_map::ACTIONS
            .iter()
            .find(|action| action.route == route)
        else {
            return;
        };
        self.shortcuts.filter.clear();
        if !self.shortcuts.open.contains(&action.section) {
            self.shortcuts.open.push(action.section);
        }
    }

    fn shortcut_row(&self, action: &'static shortcut_map::Action) -> Element<'_, ParentMessage> {
        let changed = &self.settings.compositor.shortcuts;
        let name = i18n::label(action.name);
        let chord = shortcut_map::chord(action, changed);
        let mut controls = row![self.shortcut_chip(action.id, name, chord)].spacing(8);
        if changed.contains_key(action.id) {
            controls = controls.push(button(
                "shell-shortcuts-reset",
                format!("shortcut-reset-{}", action.id),
                Message::Reset(action.id.into()),
                self.controls_live(),
            ));
        }
        let mut rows = column![self.mark_setting(
            action.route,
            settings_row(name).control(controls).into_element(),
        )];
        if let Some(error) = self.shortcut_feedback(action.id) {
            rows = rows.push(container(error).padding([2, 12]));
        }
        rows.into()
    }

    /// Every shortcut in groups that open, or the ones that match the filter.
    fn shortcut_list(&self) -> Element<'_, ParentMessage> {
        let changed = &self.settings.compositor.shortcuts;
        let wanted = self.shortcuts.filter.trim().to_lowercase();
        let mut rows = column![].spacing(2);
        if !wanted.is_empty() {
            let mut found = shortcut_map::ACTIONS
                .iter()
                .filter(|action| {
                    let keys = self
                        .shortcuts
                        .key_labels
                        .badge(shortcut_map::chord(action, changed));
                    [i18n::label(action.name), i18n::label(action.section), &keys]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&wanted))
                })
                .peekable();
            if found.peek().is_none() {
                rows = rows.push(
                    settings_row(tr("shell-shortcuts-no-matches"))
                        .icon("search")
                        .into_element(),
                );
            }
            for action in found {
                rows = rows.push(self.shortcut_row(action));
            }
            return rows.into();
        }
        for actions in shortcut_map::ACTIONS.chunk_by(|a, b| a.section == b.section) {
            let section = actions[0].section;
            let open = self.shortcuts.open.contains(&section);
            let first = actions
                .iter()
                .take(2)
                .map(|action| i18n::label(action.name))
                .collect::<Vec<_>>()
                .join(", ");
            let rest = actions.len().saturating_sub(2).to_string();
            rows = rows.push(
                settings_row(i18n::label(section))
                    .icon(group_icon(section))
                    .subtitle(
                        enzimos_shell::tr!("shell-and-more-2", "arg0" => first, "arg1" => rest),
                    )
                    .disclosure(open, event(Message::Group(section, !open)))
                    .id(format!("shortcut-group-{section}").into())
                    .into_element(),
            );
            if open {
                rows = rows.push(
                    container(actions.iter().fold(column![].spacing(2), |rows, action| {
                        rows.push(self.shortcut_row(action))
                    }))
                    // The rows add their own padding of 10.
                    .padding(iced::Padding::ZERO.left(super::row_form::text_inset() - 10.0)),
                );
            }
        }
        rows.into()
    }

    /// The shortcuts that differ from the defaults, and the way back.
    fn changed_shortcuts(&self) -> Option<Element<'_, ParentMessage>> {
        let preferences = &self.settings.compositor;
        if preferences.shortcuts.is_empty() && preferences.custom_shortcuts.is_empty() {
            return None;
        }
        let live = self.controls_live();
        let mut rows = column![].spacing(2);
        for action in shortcut_map::ACTIONS
            .iter()
            .filter(|action| preferences.shortcuts.contains_key(action.id))
        {
            let chord = shortcut_map::chord(action, &preferences.shortcuts);
            rows = rows.push(
                settings_row(i18n::label(action.name))
                    .icon("keyboard")
                    .control(
                        row![
                            enz_text(self.shortcuts.key_labels.badge(chord))
                                .size(TextSize::Footnote)
                                .into_element(),
                            button(
                                "shell-shortcuts-reset",
                                format!("shortcut-undo-{}", action.id),
                                Message::Reset(action.id.into()),
                                live,
                            ),
                        ]
                        .spacing(8)
                        .align_y(iced::Alignment::Center),
                    )
                    .into_element(),
            );
        }
        let reset = settings_row(tr("shell-restore-every-default-shortcut"))
            .icon("rotate-ccw")
            .control(button(
                "shell-reset-all",
                "shortcut-reset-all",
                Message::ConfirmReset(true),
                live && !self.shortcuts.confirm_reset,
            ))
            .into_element();
        rows = rows.push(if self.shortcuts.confirm_reset {
            RowForm::new(reset, column![])
                .lead(tr("shell-shortcuts-reset-confirm"))
                .destructive(true)
                .buttons(
                    enz_button(tr("shell-cancel"), event(Message::ConfirmReset(false)))
                        .id("shortcut-reset-cancel".into()),
                    enz_button(tr("shell-reset-all"), event(Message::ResetAll))
                        .id("shortcut-reset-confirm".into())
                        .enabled(live),
                )
                .view(self)
        } else {
            reset
        });
        Some(rows.into())
    }

    fn custom_shortcuts(&self) -> Element<'_, ParentMessage> {
        let preferences = &self.settings.compositor;
        let live = self.controls_live();
        let draft = self.shortcuts.draft.as_ref();
        let editing = |id: &str| draft.filter(|(editing, _)| editing == id);
        let adding = draft.filter(|(id, _)| !preferences.custom_shortcuts.contains_key(id));
        let add = settings_row(tr("shell-shortcuts-custom"))
            .icon("command")
            .control(button(
                "shell-shortcuts-add",
                "shortcut-custom-add",
                Message::Edit(None),
                live && adding.is_none()
                    && preferences.custom_shortcuts.len() < shortcut_map::MAX_CUSTOM,
            ))
            .into_element();
        let mut custom = column![match adding {
            Some((_, draft)) => self.custom_shortcut_editor(add, draft),
            None => add,
        }]
        .spacing(8);
        for (id, shortcut) in &preferences.custom_shortcuts {
            let controls = row![
                enz_text(self.shortcuts.key_labels.badge(&shortcut.chord))
                    .size(TextSize::Footnote)
                    .into_element(),
                button(
                    "shell-edit",
                    format!("shortcut-edit-{id}"),
                    Message::Edit(Some(id.clone())),
                    live && editing(id).is_none()
                ),
                button(
                    "shell-remove",
                    format!("shortcut-remove-{id}"),
                    Message::Remove(id.clone()),
                    live
                ),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center);
            let target = match &shortcut.target {
                CustomTarget::Command(command) => command.as_str(),
                CustomTarget::Action(id) => {
                    shortcut_map::action(id).map_or("", |action| i18n::label(action.name))
                }
            };
            let row = settings_row(shortcut.name.as_str())
                .icon("keyboard")
                .subtitle(target)
                .control(controls)
                .into_element();
            custom = custom.push(match editing(id) {
                Some((_, draft)) => self.custom_shortcut_editor(row, draft),
                None => row,
            });
        }
        custom.into()
    }

    pub(super) fn shortcuts_view(&self) -> Element<'_, ParentMessage> {
        let palette = self.tokens().palette;
        let group = |title: &str, rows| {
            column![
                container(
                    enz_text(title.to_owned())
                        .size(TextSize::Footnote)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .muted_on(palette.background)
                        .into_element(),
                )
                .padding([0, 4]),
                super::sections::group_card(rows)
            ]
            .spacing(8)
        };
        let filter = enz_search_field(&self.shortcuts.filter, |text| event(Message::Filter(text)))
            .placeholder(tr("shell-shortcuts-filter"))
            .id_prefix("shortcut-filter")
            .into_element();
        let mut groups = column![
            self.mark_setting("keyboard/shortcuts", filter),
            super::sections::group_card(self.shortcut_list()),
        ]
        .spacing(20);
        if let Some(changed) = self.changed_shortcuts() {
            groups = groups.push(group(tr("shell-shortcuts-changed"), changed));
        }
        let reference = settings_row(tr("shell-shortcuts-reference"))
            .icon("keyboard")
            .control(button(
                "shell-shortcuts-show",
                "shortcut-reference-show",
                Message::Show,
                Compositor::from_environment().is_ok(),
            ))
            .into_element();
        groups = groups
            .push(super::sections::group_card(self.custom_shortcuts()))
            .push(super::sections::group_card(
                column![
                    self.compositor_row(enzimos_shell::desktop_preferences::OptionKey::SuperKey),
                    self.mark_setting("keyboard/shortcut-reference", reference),
                ]
                .spacing(2),
            ));
        super::sections::grouped_section_for_scaled(
            self.tokens().typography.scale_factor().factor(),
            "keyboard/shortcuts",
            groups.width(Length::Fill),
        )
        .title(tr("shell-keyboard-shortcuts"))
        .description(tr("shell-shortcuts-capture-instructions"))
        .into_element()
    }
}

fn group_icon(section: &str) -> &'static str {
    match section {
        "Apps" => "layout-grid",
        "System" => "settings",
        "Windows" => "app-window",
        "Switching" => "arrow-left-right",
        "Desktops" => "monitor",
        "Screenshots" => "camera",
        "Accessibility" => "accessibility",
        "Sound and Media" => "volume-2",
        _ => "keyboard",
    }
}
