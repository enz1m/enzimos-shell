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
    i18n::tr,
    tr,
};
use enzui_core::menu_model::MenuEntryModel;
use enzui_widgets::button::{ButtonKind, enz_button};
use iced::{
    Element, Task,
    futures::{SinkExt as _, channel::mpsc::Sender},
    widget::column,
};
use std::time::{Duration, Instant};

const CLAUDE: &str = "agent-claude";
/// How old a shown account may get while the page is open.
const AGE: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct State {
    accounts: Option<Vec<Account>>,
    /// The programs on this computer.
    found: Vec<&'static str>,
    reading: bool,
    read: Option<Instant>,
    job: Option<Job>,
    serial: u64,
    error: Option<(&'static str, String)>,
    /// The chosen kind of Claude account, while the person is asked for it.
    claude: Option<usize>,
    /// The program whose plan and limits are open.
    plan: Option<&'static str>,
}

/// The operation in progress. Dropping it cancels the work.
struct Job {
    agent: &'static str,
    step: Step,
    page: Option<String>,
    copied: bool,
    _handle: iced::task::Handle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Starting,
    Installing,
    Updating,
    SigningIn,
    Leaving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Install the program if needed, offer it in the Assistant and sign in if needed.
    /// Claude Code signs in only with the kind of account the person chose.
    Add(Option<&'static str>),
    Update,
    SignIn(Option<&'static str>),
    SignOut,
    Remove,
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Refresh,
    Loaded(Result<Vec<Account>, String>, Vec<&'static str>),
    Run(&'static str, Action),
    Step(u64, Step),
    Page(u64, String),
    Done(u64, Result<(), String>),
    Cancel,
    ClaudeAccount(Option<usize>),
    Plan(Option<&'static str>),
    CopyLink,
    Copied(u64, bool),
}

fn send(message: Message) -> ParentMessage {
    ParentMessage::LocalAi(local_ai_settings::Message::Agents(message))
}

async fn sign_in(
    agent: &'static str,
    account: Option<&'static str>,
    serial: u64,
    output: &mut Sender<ParentMessage>,
) -> Result<(), String> {
    let _ = output
        .send(send(Message::Step(serial, Step::SigningIn)))
        .await;
    let mut unopened = false;
    agent_accounts::sign_in(agent, account, |page| {
        unopened = local_ai_settings::open_page(&page).is_err();
        let _ = output.try_send(send(Message::Page(serial, page)));
    })
    .await
    .map_err(|error| {
        if unopened {
            tr("shell-the-browser-could-not-be-opened").into()
        } else {
            error
        }
    })
}

async fn set_added(agent: &'static str, on: bool) -> Result<(), String> {
    tokio::task::spawn_blocking(move || agent_accounts::set_added(agent, on))
        .await
        .unwrap_or_else(|_| Err(tr("shell-it-gave-no-reason").into()))
}

async fn perform(
    agent: &'static str,
    action: Action,
    serial: u64,
    output: &mut Sender<ParentMessage>,
) -> Result<(), String> {
    if action == Action::Remove {
        return set_added(agent, false).await;
    }
    agent_harness::ready().await?;
    match action {
        Action::Add(account) => {
            let mut status = agent_accounts::status(agent).await?;
            if !status.installed {
                let _ = output
                    .send(send(Message::Step(serial, Step::Installing)))
                    .await;
                agent_accounts::request("agents.install", agent).await?;
                status = agent_accounts::status(agent).await?;
            }
            set_added(agent, true).await?;
            if status.signed_in || status.outdated || agent == CLAUDE && account.is_none() {
                Ok(())
            } else {
                sign_in(agent, account, serial, output).await
            }
        }
        Action::Update => {
            let _ = output
                .send(send(Message::Step(serial, Step::Updating)))
                .await;
            agent_accounts::request("agents.update", agent)
                .await
                .map(|_| ())
        }
        Action::SignIn(account) => sign_in(agent, account, serial, output).await,
        Action::SignOut => agent_accounts::request("agents.sign_out", agent)
            .await
            .map(|_| ()),
        Action::Remove => Ok(()),
    }
}

impl State {
    /// The accounts offered in the Assistant.
    pub(super) fn added(&self) -> impl Iterator<Item = &str> {
        self.accounts
            .iter()
            .flatten()
            .map(|account| account.id.as_str())
    }

    /// Whether the accounts were read, where there are any to read.
    pub(super) fn known(&self) -> bool {
        self.accounts.is_some() || self.read.is_some() || !agent_harness::installed()
    }

    /// The programs that can answer now.
    pub(super) fn signed_in(&self) -> impl Iterator<Item = &str> {
        self.accounts
            .iter()
            .flatten()
            .filter(|account| account.signed_in)
            .map(|account| account.id.as_str())
    }

    pub(super) fn working(&self) -> bool {
        self.job.is_some()
    }

    /// What starts or finishes setting up a program that can't answer yet.
    pub(super) fn set_up(&self, agent: &'static str) -> Option<Message> {
        // Claude Code has several kinds of account, so the person chooses first.
        let sign_in = |action| {
            if agent == CLAUDE {
                Message::ClaudeAccount(Some(0))
            } else {
                Message::Run(agent, action)
            }
        };
        match self.account(agent) {
            Some(account) if account.signed_in => None,
            Some(account) if account.outdated => {
                account.own.then_some(Message::Run(agent, Action::Update))
            }
            Some(account) if account.error.is_some() => None,
            Some(account) if account.installed => Some(sign_in(Action::SignIn(None))),
            // A program that is here already may be signed in too.
            None if self.found.contains(&agent) => Some(Message::Run(agent, Action::Add(None))),
            _ => Some(sign_in(Action::Add(None))),
        }
    }

    /// Whether `message` ends the set-up of `agent` before it can answer.
    pub(super) fn gives_up(&self, message: &Message, agent: &str) -> bool {
        let mine = self.job.as_ref().is_some_and(|job| job.agent == agent);
        let asked = agent == CLAUDE && self.claude.is_some();
        match message {
            Message::ClaudeAccount(None) => asked,
            Message::Cancel => mine,
            Message::Done(serial, Err(_)) => mine && *serial == self.serial,
            Message::Run(other, _) if *other != agent => asked,
            Message::Run(_, action) => matches!(action, Action::SignOut | Action::Remove),
            _ => false,
        }
    }

    pub(super) fn close(&mut self) {
        self.claude = None;
        self.plan = None;
    }

    pub(super) fn open_form(&self) -> Option<OpenForm> {
        self.claude.map(|_| OpenForm {
            name: CLAUDE.to_owned(),
            opener: opener(CLAUDE),
            busy: false,
            close: send(Message::ClaudeAccount(None)),
        })
    }

    /// The ⋮ entries of an added program, without the one that removes it.
    pub(super) fn menu(&self, agent: &str) -> Vec<MenuEntryModel> {
        let Some(account) = self.account(agent) else {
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
        &self,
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

    fn account(&self, agent: &str) -> Option<&Account> {
        self.accounts
            .iter()
            .flatten()
            .find(|account| account.id == agent)
    }

    pub(super) fn update(&mut self, message: Message, live: bool) -> Task<ParentMessage> {
        match message {
            Message::Refresh => {
                if self.reading
                    || self.job.is_some()
                    || self.read.is_some_and(|read| read.elapsed() < AGE)
                    || !agent_harness::installed()
                {
                    return Task::none();
                }
                self.reading = true;
                return Task::perform(agent_accounts::read(), |(accounts, found)| {
                    send(Message::Loaded(accounts, found))
                });
            }
            Message::Loaded(result, found) => {
                self.found = found;
                self.reading = false;
                self.read = Some(Instant::now());
                match result {
                    Ok(accounts) => self.accounts = Some(accounts),
                    Err(error) => {
                        if let Some(agent) = agent_accounts::ids().next() {
                            self.error = Some((agent, error));
                        }
                    }
                }
            }
            Message::ClaudeAccount(kind) => self.claude = kind,
            Message::Plan(agent) => self.plan = agent,
            Message::Run(agent, action) => {
                if !live || self.job.is_some() {
                    return Task::none();
                }
                self.error = None;
                self.claude = None;
                self.serial = self.serial.wrapping_add(1);
                let serial = self.serial;
                let (task, handle) = Task::run(
                    iced::stream::channel(8, async move |mut output: Sender<ParentMessage>| {
                        let result = perform(agent, action, serial, &mut output).await;
                        let _ = output.send(send(Message::Done(serial, result))).await;
                    }),
                    |message| message,
                )
                .abortable();
                self.job = Some(Job {
                    agent,
                    step: if matches!(action, Action::SignOut | Action::Remove) {
                        Step::Leaving
                    } else {
                        Step::Starting
                    },
                    page: None,
                    copied: false,
                    _handle: handle.abort_on_drop(),
                });
                return task;
            }
            Message::Step(serial, step) if serial == self.serial => {
                if let Some(job) = &mut self.job {
                    job.step = step;
                }
            }
            Message::Page(serial, page) if serial == self.serial => {
                if let Some(job) = &mut self.job {
                    job.page = Some(page);
                }
            }
            Message::Done(serial, result) if serial == self.serial => {
                let agent = self.job.take().map(|job| job.agent);
                if let (Some(agent), Err(error)) = (agent, result) {
                    self.error = Some((agent, error));
                }
                // The Assistant's configuration may have been created or changed.
                let changed = super::assistant_settings::Message::ConfigChanged;
                return Task::batch([
                    self.reread(live),
                    Task::done(ParentMessage::Assistant(changed)),
                ]);
            }
            Message::Cancel => {
                self.job = None;
                self.serial = self.serial.wrapping_add(1);
                return self.reread(live);
            }
            Message::CopyLink => {
                if let Some(page) = self.job.as_ref().and_then(|job| job.page.clone()) {
                    let serial = self.serial;
                    return iced::clipboard::write(page)
                        .map(move |result| send(Message::Copied(serial, result.is_ok())));
                }
            }
            Message::Copied(serial, copied) if serial == self.serial => {
                if let Some(job) = &mut self.job {
                    job.copied = copied;
                }
            }
            Message::Step(..) | Message::Page(..) | Message::Done(..) | Message::Copied(..) => {}
        }
        Task::none()
    }

    fn reread(&mut self, live: bool) -> Task<ParentMessage> {
        self.read = None;
        self.update(Message::Refresh, live)
    }
}

/// The button that opens the question which Claude account to use.
fn opener(agent: &str) -> String {
    format!("{agent}-set-up")
}

/// The program's version, and how it is updated.
fn version(account: &Account) -> Option<String> {
    let version = account.version.clone()?;
    Some(match (&account.update, &account.path) {
        (_, Some(path)) if !account.own => tr!("shell-agent-account-version-elsewhere",
            "version" => version, "path" => path.clone()),
        (Some(update), _) => tr!("shell-agent-account-version-update", "version" => version,
            "update" => update.clone(), "vendor" => agent_accounts::vendor(&account.id)),
        _ => tr!("shell-agent-account-version", "version" => version),
    })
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
        let editable = live && state.job.is_none() && state.accounts.is_some();
        let button = |label: &'static str, id: String, message: Message, enabled: bool| {
            enz_button(tr(label), send(message))
                .id(id.into())
                .kind(ButtonKind::Secondary)
                .enabled(enabled)
                .into_element()
        };
        let mut line = AccountRow {
            icon,
            title: name,
            what: tr(what).to_owned(),
            detail: None,
            state: String::new(),
            actions: Vec::new(),
        };
        let start = |label| {
            state
                .set_up(agent)
                .map(|message| button(label, opener(agent), message, editable))
        };
        if let Some(job) = state.job.as_ref().filter(|job| job.agent == agent) {
            line.detail = Some(match (job.step, &job.page) {
                (Step::Installing, _) => tr!("shell-agent-account-installing",
                    "agent" => name, "vendor" => agent_accounts::vendor(agent)),
                (Step::Updating, _) => tr!("shell-agent-account-updating", "agent" => name),
                (Step::SigningIn, Some(_)) => tr("ai-chatgpt-waiting").into(),
                _ => tr("shell-checking").into(),
            });
            if job.page.is_some() {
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
        } else if let Some(account) = account {
            if account.signed_in {
                line.state = account.email.as_ref().map_or_else(
                    || tr("shell-signed-in").to_owned(),
                    |email| tr!("shell-signed-in-as", "arg0" => email.clone()),
                );
                line.detail = account
                    .update
                    .as_ref()
                    .filter(|_| account.own)
                    .map(|update| tr!("ai-account-update-ready", "version" => update.clone()));
                line.actions.push(self.use_in_chat(agent, editable));
            } else if account.outdated {
                line.detail = Some(tr!("shell-agent-account-outdated-here", "agent" => name));
                line.actions.extend(start("shell-agent-account-update"));
                if !account.own {
                    line.detail =
                        line.detail
                            .into_iter()
                            .chain(version(account))
                            .reduce(|mut all, next| {
                                all.push('\n');
                                all.push_str(&next);
                                all
                            });
                }
            } else if let Some(error) = &account.error {
                line.detail = Some(error.clone());
            } else if account.installed {
                line.state = tr("ai-account-signed-out").into();
                line.actions.extend(start("shell-sign-in"));
            } else {
                line.state = tr("shell-not-installed").into();
                line.actions.extend(start("shell-set-up"));
            }
            line.actions.push(self.account_menu(agent, editable));
        } else {
            line.state = tr("ai-account-not-set-up").into();
            line.actions.extend(start("shell-set-up"));
        }
        if let Some((_, error)) = state
            .error
            .as_ref()
            .filter(|(failed, _)| *failed == agent && state.job.is_none())
        {
            line.detail = Some(error.clone());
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
        if let Some(version) = version(account) {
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
