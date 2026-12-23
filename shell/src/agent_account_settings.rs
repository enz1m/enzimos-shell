//! Settings › AI: the user's own accounts with agent programs.
use super::{
    Message as ParentMessage, SettingsApp,
    local_ai_settings::{self, accounts::AccountRow},
    removal,
    row_form::{OpenForm, RowForm, form_row},
    settings_row,
};
use enzimos_shell::{
    agent_accounts::{self, Account, CLAUDE_ACCOUNTS, Window},
    agent_harness,
    agent_setup::{self, Action, CLAUDE, Message, Place, State, Step},
    i18n::tr,
    sign_in_window, tr,
};
use enzui_core::menu_model::MenuEntryModel;
use enzui_widgets::button::{ButtonKind, enz_button};
use iced::{Element, Task, widget::column};

fn send(message: Message) -> ParentMessage {
    ParentMessage::LocalAi(local_ai_settings::Message::Agents(message))
}

pub(super) fn update(state: &mut State, message: Message, live: bool) -> Task<ParentMessage> {
    // The Assistant's configuration may have been created or changed.
    let done = matches!(message, Message::Done(..));
    Task::batch([
        state.update(message, live).map(send),
        if done {
            Task::done(ParentMessage::Assistant(
                super::assistant_settings::Message::ConfigChanged,
            ))
        } else {
            Task::none()
        },
    ])
}

/// What an open form of these accounts tells the page.
pub(super) fn open_form(state: &State) -> Option<OpenForm> {
    state.claude.map(|_| OpenForm {
        name: CLAUDE.to_owned(),
        opener: opener(CLAUDE),
        busy: false,
        close: send(Message::ClaudeAccount(None)),
    })
}

/// The ⋮ entries of an added program, without the one that removes it.
pub(super) fn menu(state: &State, agent: &str) -> Vec<MenuEntryModel> {
    let Some(account) = state.account(agent) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    if account.plan.is_some() || !account.windows.is_empty() || account.version.is_some() {
        entries.push(MenuEntryModel::command("plan", tr("ai-account-plan")));
    }
    if let Some(update) = account.update.as_ref().filter(|_| account.own) {
        entries.push(MenuEntryModel::command(
            "update",
            tr!("ai-account-update-to", "version" => update.clone()),
        ));
    }
    if account.signed_in {
        entries.push(MenuEntryModel::command("sign-out", tr("shell-sign-out")));
    }
    entries
}

pub(super) fn menu_message(
    agent: &'static str,
    command: &str,
    opener: String,
) -> Option<ParentMessage> {
    let name = agent_accounts::name(agent).unwrap_or(agent);
    Some(match command {
        "plan" => send(Message::Plan(Some(agent))),
        "update" => send(Message::Run(agent, Action::Update)),
        "sign-out" => removal::ask(
            tr!("ai-account-sign-out-question", "name" => name),
            tr("ai-account-program-sign-out-loss"),
            tr("shell-sign-out"),
            opener,
            send(Message::Run(agent, Action::SignOut)),
        ),
        "remove" => removal::remove(
            name,
            tr("ai-account-program-remove-loss"),
            opener,
            send(Message::Run(agent, Action::Remove)),
        ),
        _ => return None,
    })
}

/// The button that opens the question which Claude account to use.
fn opener(agent: &str) -> String {
    format!("{agent}-set-up")
}

fn plan_title(plan: &str) -> String {
    let mut letters = plan.chars();
    letters.next().map_or_else(String::new, |first| {
        first
            .to_uppercase()
            .chain(letters.map(|letter| if letter == '_' { ' ' } else { letter }))
            .collect()
    })
}

fn usage(window: &Window) -> String {
    let used = format!("{:.0}", window.used);
    match window.resets.and_then(agent_accounts::reset_time) {
        Some(time) => tr!("ai-account-used-until", "used" => used, "time" => time),
        None => tr!("ai-account-used-percent", "used" => used),
    }
}

fn period(window: &Window) -> String {
    let period = match window.minutes / 60 {
        hours @ 0..48 => tr!("shell-agent-account-hours", "count" => hours.max(1) as i64),
        168 => tr("shell-agent-account-week").into(),
        hours => tr!("shell-agent-account-days", "count" => (hours / 24) as i64),
    };
    match &window.models {
        Some(models) => {
            tr!("shell-agent-account-period-of", "models" => models.clone(), "period" => period)
        }
        None => period,
    }
}

impl SettingsApp {
    pub(super) fn agent_accounts_card(&self) -> Option<Element<'_, ParentMessage>> {
        if !agent_harness::installed() {
            return None;
        }
        let mut rows = column![].spacing(2);
        for agent in agent_accounts::ids() {
            rows = rows.push(self.agent_row(agent));
        }
        Some(
            self.section_card(rows)
                .title(tr("ai-accounts-programs"))
                .description(tr("ai-accounts-programs-detail"))
                .into_element(),
        )
    }

    fn agent_row(&self, agent: &'static str) -> Element<'_, ParentMessage> {
        let (route, icon, what) = match agent {
            CLAUDE => ("ai/claude", "bot", "ai-account-claude-detail"),
            "agent-codex" => ("ai/codex", "terminal", "ai-account-codex-detail"),
            _ => ("ai/antigravity", "orbit", "ai-account-antigravity-detail"),
        };
        let state = self.agent_accounts();
        let live = self.controls_live();
        let name = agent_accounts::name(agent).unwrap_or(agent);
        let account = state.account(agent);
        let editable = live && !state.working() && state.accounts.is_some();
        let button = |label: &'static str, id: String, message: Message, enabled: bool| {
            enz_button(tr(label), send(message))
                .id(id.into())
                .kind(ButtonKind::Secondary)
                .enabled(enabled)
                .into_element()
        };
        let said = state.line(agent);
        let mut line = AccountRow {
            icon,
            title: name,
            what: tr(what).to_owned(),
            detail: said.detail,
            state: said.state,
            actions: Vec::new(),
        };
        if let Some(job) = state.job.as_ref().filter(|job| job.agent == agent) {
            if job.page.is_some() {
                let window = match job.place {
                    Place::DefaultBrowser if sign_in_window::available() => {
                        Some("ai-account-temporary-window")
                    }
                    place if place.is_gone() => Some("ai-account-open-again"),
                    _ => None,
                };
                if let Some(label) = window {
                    let id = format!("{agent}-temporary-window");
                    line.actions
                        .push(button(label, id, Message::TemporaryWindow, live));
                }
            }
            if job.page.is_some() && job.place != Place::Closed {
                let label = if job.copied {
                    "ai-chatgpt-copied"
                } else {
                    "ai-chatgpt-copy-link"
                };
                let id = format!("{agent}-copy-link");
                line.actions
                    .push(button(label, id, Message::CopyLink, live));
            }
            if job.step != Step::Leaving {
                let id = format!("{agent}-cancel");
                line.actions
                    .push(button("shell-cancel", id, Message::Cancel, live));
            }
        } else {
            if let Some((label, message)) = said.action {
                line.actions
                    .push(button(label, opener(agent), message, editable));
            }
            if account.is_some_and(|account| account.signed_in) {
                line.actions.push(self.use_in_chat(agent, editable));
            }
            if account.is_some() {
                line.actions.push(self.account_menu(agent, editable));
            }
        }
        let row = self.account_row(line).into_element();
        let row = if agent == CLAUDE
            && let Some(chosen) = state.claude
        {
            self.claude_form(row, chosen, editable)
        } else if let Some(account) = account.filter(|_| state.plan == Some(agent)) {
            self.plan_panel(row, account)
        } else {
            row
        };
        self.mark_setting(route, row)
    }

    /// Asks which kind of account Claude Code signs in to.
    fn claude_form<'a>(
        &self,
        row: Element<'a, ParentMessage>,
        chosen: usize,
        editable: bool,
    ) -> Element<'a, ParentMessage> {
        let kinds = CLAUDE_ACCOUNTS
            .iter()
            .enumerate()
            .map(|(index, (_, name, detail))| {
                form_row(tr(name))
                    .subtitle(tr(detail))
                    .subtitle_wrap(true)
                    .radio(index == chosen, send(Message::ClaudeAccount(Some(index))))
                    .into_element()
            });
        let kind = CLAUDE_ACCOUNTS.get(chosen).map(|kind| kind.0);
        let installed = self
            .agent_accounts()
            .account(CLAUDE)
            .is_some_and(|account| account.installed);
        let (label, action) = if installed {
            ("shell-sign-in", Action::SignIn(kind))
        } else {
            ("shell-set-up", Action::Add(kind))
        };
        RowForm::new(row, column![column(kinds).spacing(2)])
            .lead(tr("ai-account-claude-which"))
            .buttons(
                enz_button(tr("shell-cancel"), send(Message::ClaudeAccount(None)))
                    .id("agent-claude-form-cancel".into()),
                enz_button(tr(label), send(Message::Run(CLAUDE, action)))
                    .id("agent-claude-form-go".into())
                    .enabled(editable),
            )
            .view(self)
    }

    fn plan_panel<'a>(
        &self,
        row: Element<'a, ParentMessage>,
        account: &Account,
    ) -> Element<'a, ParentMessage> {
        let mut lines = column![];
        if let Some(plan) = &account.plan {
            lines = lines.push(
                settings_row(tr("ai-account-plan-name"))
                    .subtitle(plan_title(plan))
                    .icon("credit-card")
                    .into_element(),
            );
        }
        for window in &account.windows {
            lines = lines.push(
                settings_row(period(window))
                    .subtitle(usage(window))
                    .icon("gauge")
                    .into_element(),
            );
        }
        if let Some(version) = agent_setup::version(account) {
            lines = lines.push(settings_row(version).icon("package").into_element());
        }
        RowForm::new(row, column![lines.spacing(2)])
            .panel()
            .buttons(
                enz_button(tr("shell-close"), send(Message::Plan(None)))
                    .id("ai-account-plan-close".into()),
                None,
            )
            .view(self)
    }
}
