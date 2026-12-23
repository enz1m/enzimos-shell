//! Settings › AI › Accounts: everything a person can sign in to for AI.
//! Online accounts answer through the Assistant; the programs of AI companies
//! are run by the agent harness and keep their own sign-in.

use super::{Message, SignIn, State, send};
use crate::settings_app::{
    Message as ParentMessage, SettingsApp, agent_account_settings, removal,
    row_form::{OpenForm, RowForm},
    settings_row,
};
use enzimos_shell::i18n::tr;
use enzimos_shell::local_ai::{
    self, Change, Failure, Gateway, PRESETS, Provider, ProviderEdit, Service,
};
use enzimos_shell::tr;
use enzui_core::menu_model::{MenuEntryModel, MenuModel, MenuState};
use enzui_security::secret::SecretText;
use enzui_widgets::{
    badge::{BadgeTone, enz_badge},
    button::{ButtonKind, enz_button},
    combo_box::enz_combo_box,
    menu_button::{MenuButtonEvent, apply_event, enz_kebab_menu_button},
    text::enz_text,
    text_field::enz_text_field_owned,
};
use iced::{
    Element, Task,
    widget::{Column, column, container, row},
};
use std::sync::LazyLock;

const CHATGPT: &str = "chatgpt-login";
const SERVER: &str = enzimos_shell::server_link::AI_KIND;
const ADD_KEY: &str = "ai-account-add-key";
const KEY_FORM: &str = "ai-account-key";

/// The open ⋮ menu and the account it belongs to.
pub(super) type Menu = (String, MenuModel, MenuState);

/// What a menu shows until it opens and gets its account's own entries.
static CLOSED: LazyLock<(MenuModel, MenuState)> = LazyLock::new(|| {
    (
        MenuModel::new(vec![MenuEntryModel::command("more", "")]),
        MenuState::closed(),
    )
});

/// One line of the Accounts page.
pub(in crate::settings_app) struct AccountRow<'a> {
    pub icon: &'a str,
    pub title: &'a str,
    pub what: String,
    /// Progress or a problem, under what the account is.
    pub detail: Option<String>,
    pub state: String,
    pub actions: Vec<Element<'a, ParentMessage>>,
}

impl State {
    pub(in crate::settings_app) fn close_account_forms(&mut self) {
        self.adding_key = false;
        self.key = None;
        self.menu = None;
        self.agents.close();
        // A model goes on downloading while other pages are open.
        if self.sign_in == SignIn::Idle && !self.agents.working() && !self.wanted_for_chat("local")
        {
            self.for_chat = None;
        }
    }

    pub(super) fn wanted_for_chat(&self, id: &str) -> bool {
        self.for_chat.as_deref() == Some(id)
    }

    /// Chat no longer waits for `id`.
    pub(super) fn give_up_for_chat(&mut self, id: &str) {
        if self.wanted_for_chat(id) {
            self.for_chat = None;
        }
    }

    pub(super) fn typed_key(&self) -> Option<&SecretText> {
        self.key
            .as_ref()
            .filter(|key| !key.expose_secret().trim().is_empty())
    }

    pub(super) fn online(&self) -> impl Iterator<Item = &Provider> {
        self.gateway
            .iter()
            .flatten()
            .flat_map(|gateway| &gateway.providers)
            .filter(|provider| ![CHATGPT, SERVER, "local"].contains(&provider.kind.as_str()))
    }

    /// The paired servers whose AI can answer. Settings › Servers adds and
    /// removes them.
    pub(super) fn servers(&self) -> impl Iterator<Item = &Provider> {
        self.gateway
            .iter()
            .flatten()
            .flat_map(|gateway| &gateway.providers)
            .filter(|provider| provider.kind == SERVER)
    }

    pub(super) fn chatgpt_provider(&self) -> Option<&Provider> {
        self.gateway
            .iter()
            .flatten()
            .flat_map(|gateway| &gateway.providers)
            .find(|provider| provider.kind == CHATGPT)
    }

    pub(super) fn chatgpt_signed_in(&self) -> bool {
        self.chatgpt
            .as_ref()
            .is_some_and(|account| account.signed_in)
    }
}

impl SettingsApp {
    /// Whether an online account or a program is set up.
    pub(super) fn any_account(&self) -> bool {
        let state = &self.local_ai;
        state.chatgpt_signed_in()
            || state.online().next().is_some()
            || state.agents.signed_in().next().is_some()
    }

    /// The accounts and programs that are set up, by name.
    pub(super) fn accounts_summary(&self) -> String {
        let state = &self.local_ai;
        if state.gateway.is_none() || !state.agents.known() {
            return String::new();
        }
        let mut names = Vec::new();
        if state.chatgpt_signed_in() {
            names.push(tr("shell-chatgpt"));
        }
        names.extend(
            state
                .online()
                .map(|provider| self.provider_title(&provider.id)),
        );
        names.extend(state.agents.signed_in().map(|id| self.provider_title(id)));
        if names.is_empty() {
            tr("ai-accounts-none").to_owned()
        } else {
            names.join(", ")
        }
    }

    pub(in crate::settings_app) fn account_row<'a>(
        &self,
        line: AccountRow<'a>,
    ) -> enzui_widgets::preferences_row::EnzPreferencesRow<'a, ParentMessage> {
        let mut control = row![].spacing(10).align_y(iced::Center);
        if !line.state.is_empty() {
            let tip = line.state.contains('@').then(|| line.state.clone());
            let state = container(
                enz_text(line.state)
                    .size_px(self.text_px(12.0))
                    .muted_on(self.tokens().palette.surface)
                    .single_line_elided()
                    .into_element(),
            )
            .width(iced::Length::Shrink.max(260.0));
            // A long address is cut, so pointing at it shows all of it.
            control = control.push(match tip {
                Some(tip) => enzui_widgets::tooltip::enz_tooltip(
                    state.into(),
                    tip,
                    iced::widget::tooltip::Position::Top,
                ),
                None => state.into(),
            });
        }
        let control = control.extend(line.actions);
        let mut what = line.what;
        if let Some(detail) = line.detail {
            what.push('\n');
            what.push_str(&detail);
        }
        settings_row(line.title)
            .subtitle(what)
            .subtitle_wrap(true)
            .icon(line.icon)
            .control(control)
    }

    /// Whether Chat uses this account, or a button that makes it.
    pub(in crate::settings_app) fn use_in_chat<'a>(
        &self,
        id: &str,
        enabled: bool,
    ) -> Element<'a, ParentMessage> {
        if self.assistant_provider().as_deref() == Some(id) {
            return enz_badge(tr("ai-account-used"))
                .tone(BadgeTone::Accent)
                .into_element();
        }
        enz_button(
            tr("ai-account-use"),
            send(Message::UseInChat(id.to_owned())),
        )
        .id(format!("ai-account-use-{id}").into())
        .kind(ButtonKind::Secondary)
        .enabled(enabled)
        .into_element()
    }

    pub(in crate::settings_app) fn account_menu<'a>(
        &'a self,
        id: &str,
        enabled: bool,
    ) -> Element<'a, ParentMessage> {
        let (model, state) = self
            .local_ai
            .menu
            .as_ref()
            .filter(|(open, ..)| open == id)
            .map_or((&CLOSED.0, &CLOSED.1), |(_, model, state)| (model, state));
        let account = id.to_owned();
        enz_kebab_menu_button(model, state, move |event| {
            send(Message::AccountMenu(account.clone(), event))
        })
        .aria_label(tr!("ai-account-more", "name" => self.provider_title(id).to_owned()))
        .tooltip("")
        .alignment(enzui_core::placement::Alignment::End)
        .menu_id(menu_id(id).into())
        .enabled(enabled)
        .into_element()
    }

    fn account_menu_entries(&self, id: &str) -> Vec<MenuEntryModel> {
        let remove = || MenuEntryModel::command("remove", tr("shell-remove")).destructive(true);
        if enzimos_shell::agent_accounts::name(id).is_some() {
            let mut entries = agent_account_settings::menu(&self.local_ai.agents, id);
            if !entries.is_empty() {
                entries.push(MenuEntryModel::separator("end"));
            }
            entries.push(remove());
            entries
        } else if self
            .local_ai
            .chatgpt_provider()
            .is_some_and(|provider| provider.id == id)
        {
            vec![MenuEntryModel::command("sign-out", tr("shell-sign-out"))]
        } else {
            vec![remove()]
        }
    }

    pub(super) fn account_menu_message(
        &mut self,
        id: String,
        event: &MenuButtonEvent,
    ) -> Task<ParentMessage> {
        if matches!(event, MenuButtonEvent::Open(_)) {
            let model = MenuModel::new(self.account_menu_entries(&id));
            self.local_ai.menu = Some((id.clone(), model, MenuState::closed()));
        }
        let Some((_, model, state)) = self.local_ai.menu.as_mut().filter(|(open, ..)| *open == id)
        else {
            return Task::none();
        };
        let Some(command) = apply_event(model, state, event) else {
            return Task::none();
        };
        let title = self.provider_title(&id).to_owned();
        let agent = enzimos_shell::agent_accounts::ids().find(|agent| *agent == id);
        let message = match (agent, command.as_str()) {
            (Some(agent), command) => {
                match agent_account_settings::menu_message(agent, command, menu_id(&id)) {
                    Some(message) => message,
                    None => return Task::none(),
                }
            }
            (None, "sign-out") => removal::ask(
                tr!("ai-account-sign-out-question", "name" => title),
                tr("ai-account-sign-out-loss"),
                tr("shell-sign-out"),
                menu_id(&id),
                send(Message::SignOut),
            ),
            _ => removal::remove(
                &title,
                tr("ai-account-remove-key-loss"),
                menu_id(&id),
                send(Message::Edit(ProviderEdit::Remove(id))),
            ),
        };
        self.update(message)
    }

    pub(in crate::settings_app) fn account_forms(&self) -> Vec<OpenForm> {
        let key = self.local_ai.adding_key.then(|| OpenForm {
            name: KEY_FORM.to_owned(),
            opener: ADD_KEY.to_owned(),
            busy: self.local_ai.busy == Some(Service::Gateway),
            close: send(Message::AddKey(false)),
        });
        key.into_iter()
            .chain(agent_account_settings::open_form(&self.local_ai.agents))
            .collect()
    }

    fn chatgpt_row(&self, live: bool) -> Element<'_, ParentMessage> {
        let state = &self.local_ai;
        let provider = state.chatgpt_provider();
        let account = state.chatgpt.clone().unwrap_or_default();
        let button = |label: &'static str, id: &'static str, message: Message| {
            enz_button(tr(label), send(message))
                .id(id.into())
                .kind(ButtonKind::Secondary)
                .enabled(live)
                .into_element()
        };
        let mut line = AccountRow {
            icon: "message-circle",
            title: tr("shell-chatgpt"),
            what: tr("ai-account-chatgpt").to_owned(),
            detail: None,
            state: String::new(),
            actions: Vec::new(),
        };
        if account.waiting || state.sign_in == SignIn::Starting {
            line.detail = Some(tr("ai-chatgpt-waiting").to_owned());
            if account.authorize_url.is_some() {
                line.actions.push(button(
                    if state.link_copied {
                        "ai-chatgpt-copied"
                    } else {
                        "ai-chatgpt-copy-link"
                    },
                    "local-ai-chatgpt-copy-link",
                    Message::CopyLink,
                ));
            }
            line.actions.push(button(
                "shell-try-again",
                "local-ai-chatgpt-sign-in",
                Message::SignIn,
            ));
        } else if let Some(provider) = provider.filter(|_| account.signed_in) {
            line.state = account.email.as_ref().map_or_else(
                || tr("shell-signed-in").to_owned(),
                |email| tr!("shell-signed-in-as", "arg0" => email.clone()),
            );
            line.actions = vec![
                self.use_in_chat(&provider.id, live && provider.selectable),
                self.account_menu(&provider.id, live),
            ];
        } else {
            let again =
                provider.is_some_and(|it| self.assistant_provider().as_deref() == Some(&*it.id));
            line.state = tr(if again {
                "ai-account-signed-out"
            } else {
                "ai-account-not-set-up"
            })
            .into();
            line.actions.push(button(
                if again {
                    "ai-account-sign-in-again"
                } else {
                    "shell-sign-in"
                },
                "local-ai-chatgpt-sign-in",
                Message::SignIn,
            ));
        }
        self.mark_setting("ai/chatgpt", self.account_row(line).into_element())
    }

    fn online_row<'a>(&'a self, provider: &'a Provider, live: bool) -> Element<'a, ParentMessage> {
        self.account_row(AccountRow {
            icon: "key-round",
            title: self.provider_title(&provider.id),
            what: tr("ai-account-key").to_owned(),
            detail: None,
            state: if provider.enabled {
                String::new()
            } else {
                tr("shell-off").to_owned()
            },
            actions: vec![
                self.use_in_chat(&provider.id, live && provider.selectable),
                self.account_menu(&provider.id, live),
            ],
        })
        .into_element()
    }

    /// Adding a service with an API key: a known one, or another that speaks
    /// the OpenAI API at its own address.
    fn add_key_row(&self, live: bool) -> Element<'_, ParentMessage> {
        let state = &self.local_ai;
        let opener = settings_row(tr("ai-account-another"))
            .subtitle(tr("ai-account-another-detail"))
            .subtitle_wrap(true)
            .icon("plus")
            .control(
                enz_button(tr("shell-add"), send(Message::AddKey(true)))
                    .id(ADD_KEY.into())
                    .kind(ButtonKind::Secondary)
                    .enabled(live && !state.adding_key)
                    .into_element(),
            )
            .into_element();
        if !state.adding_key {
            return self.mark_setting("ai/add-provider", opener);
        }
        let other = state.preset >= PRESETS.len();
        let mut names: Vec<String> = PRESETS
            .iter()
            .map(|(id, _)| self.provider_title(id).to_owned())
            .collect();
        names.push(tr("shell-another-provider").into());
        let mut fields: Column<'_, ParentMessage> = column![
            enz_combo_box("", names, None, |_| ParentMessage::Noop)
                .id("local-ai-provider-preset".into())
                .aria_label(tr("shell-provider"))
                .on_select_index(|index| send(Message::Preset(index)))
                .selected_index(Some(state.preset))
                .enabled(live)
                .width(220)
                .into_element()
        ];
        if other {
            fields = fields
                .push(
                    enz_text_field_owned(
                        tr("shell-name"),
                        "openrouter",
                        state.name.clone(),
                        |text| send(Message::Name(text)),
                    )
                    .id("ai-provider-name".into())
                    .into_element(),
                )
                .push(
                    enz_text_field_owned(
                        tr("shell-address"),
                        "https://",
                        state.url.clone(),
                        |text| send(Message::Url(text)),
                    )
                    .id("ai-provider-url".into())
                    .into_element(),
                );
        }
        fields = fields.push(
            enz_text_field_owned(
                tr("shell-api-key"),
                "",
                state
                    .key
                    .as_ref()
                    .map_or_else(String::new, |key| key.expose_secret().to_owned()),
                |text| send(Message::Key(SecretText::new(text))),
            )
            .secure(true)
            .id("ai-provider-key".into())
            .into_element(),
        );
        // A server at an address of your own may need no key.
        let ready = local_ai::provider_name(&state.name)
            && local_ai::endpoint(&state.url)
            && (other || state.typed_key().is_some());
        self.mark_setting(
            "ai/add-provider",
            RowForm::new(opener, fields)
                .lead(tr("ai-account-key-lead"))
                .buttons(
                    enz_button(tr("shell-cancel"), send(Message::AddKey(false)))
                        .id("ai-account-key-cancel".into())
                        .enabled(state.busy != Some(Service::Gateway)),
                    enz_button(tr("ai-account-add"), send(Message::AddOnline))
                        .id("local-ai-provider-add".into())
                        .enabled(live && ready),
                )
                .view(self),
        )
    }

    /// Where requests from other apps go when they name no provider.
    pub(super) fn default_provider_row<'a>(&self, gateway: &Gateway) -> Element<'a, ParentMessage> {
        let live = gateway.persistent && self.local_ai.busy.is_none() && self.controls_live();
        let ids: Vec<String> = gateway
            .providers
            .iter()
            .filter(|provider| provider.selectable)
            .map(|provider| provider.id.clone())
            .collect();
        let names = ids
            .iter()
            .map(|id| self.provider_title(id).to_owned())
            .collect();
        let selected = ids.iter().position(|id| *id == gateway.default_provider);
        let gone = selected.is_none()
            && enzimos_shell::server_link::ai_title(&gateway.default_provider).is_some();
        let control = enz_combo_box("", names, None, |_| ParentMessage::Noop)
            .aria_label(tr("shell-default-provider"))
            .on_select_index(move |index| {
                ids.get(index).cloned().map_or(ParentMessage::Noop, |id| {
                    send(Message::Set(Change::DefaultProvider(id)))
                })
            })
            .selected_index(selected)
            .enabled(live)
            .width(220)
            .id("local-ai-provider".into())
            .into_element();
        self.mark_setting(
            "ai/default-provider",
            settings_row(tr("ai-other-apps-provider"))
                .subtitle(tr(if gone {
                    "ai-other-apps-server-gone"
                } else {
                    "ai-other-apps-provider-detail"
                }))
                .subtitle_wrap(true)
                .icon("cloud")
                .control(control)
                .into_element(),
        )
    }

    pub(super) fn accounts_page<'a>(
        &'a self,
        body: Column<'a, ParentMessage>,
    ) -> Column<'a, ParentMessage> {
        let state = &self.local_ai;
        let live = state.busy.is_none() && self.controls_live();
        let mut rows = column![].spacing(2);
        match &state.gateway {
            None => {
                rows = rows.push(
                    settings_row(tr("shell-checking"))
                        .enabled(false)
                        .into_element(),
                );
            }
            Some(Err(failure)) => {
                let subtitle = match failure {
                    Failure::Unavailable => {
                        tr("shell-the-ai-provider-service-is-not-running-for-this-login").to_owned()
                    }
                    other => other.message(Service::Gateway),
                };
                rows = rows.push(
                    settings_row(tr("shell-not-running"))
                        .subtitle(subtitle)
                        .subtitle_wrap(true)
                        .icon("triangle-alert")
                        .into_element(),
                );
            }
            Some(Ok(gateway)) => {
                let live = live && gateway.persistent;
                rows = rows.push(self.chatgpt_row(live));
                for provider in state.online() {
                    rows = rows.push(self.online_row(provider, live));
                }
                rows = rows.push(self.add_key_row(live));
                if !gateway.persistent {
                    rows = rows
                        .push(self.caption_row_text(Failure::ReadOnly.message(Service::Gateway)));
                }
            }
        }
        if let Some(notice) = self.local_ai_notice(Service::Gateway) {
            rows = rows.push(notice);
        }
        if let Some(error) = &self.assistant.error {
            rows = rows.push(self.caption_row_text(error.clone()));
        }
        body.push(
            self.section_card_for("ai/accounts", rows)
                .title(tr("ai-accounts-online"))
                .description(tr("ai-accounts-online-detail"))
                .into_element(),
        )
        .push(self.agent_accounts_card())
    }
}

fn menu_id(id: &str) -> String {
    format!("ai-account-menu-{id}")
}
