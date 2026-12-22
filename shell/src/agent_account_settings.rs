//! Settings › AI: the user's own accounts with agent programs.
use super::{Message as ParentMessage, SettingsApp, local_ai_settings, settings_row};
use enzimos_shell::{
    agent_accounts::{self, Account, CLAUDE_ACCOUNTS, Window},
    agent_harness,
    i18n::tr,
    tr,
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    combo_box::enz_combo_box,
};
use iced::{
    Element, Task,
    futures::{SinkExt as _, channel::mpsc::Sender},
    widget::{column, row},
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
    /// The chosen kind of Claude account.
    claude: usize,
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
    /// Claude Code has several kinds of account to choose from first.
    Add,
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
    ClaudeAccount(usize),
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
        Action::Add => {
            let mut status = agent_accounts::status(agent).await?;
            if !status.installed {
                let _ = output
                    .send(send(Message::Step(serial, Step::Installing)))
                    .await;
                agent_accounts::request("agents.install", agent).await?;
                status = agent_accounts::status(agent).await?;
            }
            set_added(agent, true).await?;
            if status.signed_in || status.outdated || agent == CLAUDE {
                Ok(())
            } else {
                sign_in(agent, None, serial, output).await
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
            Message::ClaudeAccount(index) => self.claude = index,
            Message::Run(agent, action) => {
                if !live || self.job.is_some() {
                    return Task::none();
                }
                self.error = None;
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
                return self.reread(live);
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

    fn claude_accounts<'a>(&self, enabled: bool) -> Element<'a, ParentMessage> {
        let names = CLAUDE_ACCOUNTS.map(|(_, name, _)| tr(name).to_owned());
        enz_combo_box("", names.into(), None, |_| ParentMessage::Noop)
            .aria_label(tr("shell-agent-claude-account"))
            .on_select_index(|index| send(Message::ClaudeAccount(index)))
            .selected_index(Some(self.claude))
            .enabled(enabled)
            .width(190)
            .id("agent-claude-account".into())
            .into_element()
    }

    fn reread(&mut self, live: bool) -> Task<ParentMessage> {
        self.read = None;
        self.update(Message::Refresh, live)
    }

    fn row<'a>(&self, agent: &'static str, live: bool) -> Element<'a, ParentMessage> {
        let name = agent_accounts::name(agent).unwrap_or(agent);
        let account = self
            .accounts
            .iter()
            .flatten()
            .find(|account| account.id == agent);
        let editable = live && self.job.is_none() && self.accounts.is_some();
        let button = |label: &'static str, id: &str, message: Message, enabled: bool| {
            enz_button(tr(label), send(message))
                .id(format!("{agent}-{id}").into())
                .kind(ButtonKind::Secondary)
                .enabled(enabled)
                .into_element()
        };
        let mut actions = row![].spacing(8).align_y(iced::Center);
        let mut details = Vec::new();
        if let Some(job) = self.job.as_ref().filter(|job| job.agent == agent) {
            details.push(match (job.step, &job.page) {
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
                actions = actions.push(button(label, "copy-link", Message::CopyLink, live));
            }
            if job.step != Step::Leaving {
                actions = actions.push(button("shell-cancel", "cancel", Message::Cancel, live));
            }
        } else if let Some(account) = account {
            if account.signed_in {
                let who = account.email.as_ref().map_or_else(
                    || tr("shell-signed-in").to_owned(),
                    |email| tr!("shell-signed-in-as", "arg0" => email.clone()),
                );
                details.push(match &account.plan {
                    Some(plan) => format!("{who} · {}", plan_title(plan)),
                    None => who,
                });
                details.extend(account.windows.iter().map(usage));
                actions = actions.push(button(
                    "shell-sign-out",
                    "sign-out",
                    Message::Run(agent, Action::SignOut),
                    editable,
                ));
            } else if account.outdated {
                details.push(tr!("shell-agent-account-outdated-here", "agent" => name));
            } else if let Some(error) = &account.error {
                details.push(error.clone());
            } else if account.installed {
                details.push(tr("shell-not-signed-in").into());
                let kind = (agent == CLAUDE)
                    .then(|| CLAUDE_ACCOUNTS.get(self.claude))
                    .flatten();
                if let Some((_, _, detail)) = kind {
                    details.push(tr(detail).into());
                    actions = actions.push(self.claude_accounts(editable));
                }
                actions = actions.push(button(
                    "shell-sign-in",
                    "sign-in",
                    Message::Run(agent, Action::SignIn(kind.map(|kind| kind.0))),
                    editable,
                ));
            } else {
                details.push(tr("shell-not-installed").into());
                details.push(tr!("shell-agent-account-install-how",
                    "agent" => name, "vendor" => agent_accounts::vendor(agent)));
                actions = actions.push(button(
                    "shell-install",
                    "install",
                    Message::Run(agent, Action::Add),
                    editable,
                ));
            }
            if account.installed {
                details.extend(version(account));
                if account.own && (account.update.is_some() || account.outdated) {
                    actions = actions.push(button(
                        "shell-agent-account-update",
                        "update",
                        Message::Run(agent, Action::Update),
                        editable,
                    ));
                }
            }
            actions = actions.push(button(
                "shell-remove",
                "remove",
                Message::Run(agent, Action::Remove),
                editable,
            ));
        } else {
            let found = self.found.contains(&agent);
            details.push(tr!("shell-agent-account-add", "vendor" => agent_accounts::vendor(agent)));
            details.push(if found {
                tr!("shell-agent-account-add-found", "agent" => name)
            } else {
                tr!("shell-agent-account-install-how",
                    "agent" => name, "vendor" => agent_accounts::vendor(agent))
            });
            actions = actions.push(button(
                if found { "shell-add" } else { "shell-install" },
                "add",
                Message::Run(agent, Action::Add),
                editable,
            ));
        }
        if let Some((_, error)) = self
            .error
            .as_ref()
            .filter(|(failed, _)| *failed == agent && self.job.is_none())
        {
            details.push(error.clone());
        }
        settings_row(name)
            .subtitle(details.join("\n"))
            .subtitle_wrap(true)
            .icon("bot")
            .control(actions)
            .into_element()
    }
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
    let period = match window.minutes / 60 {
        hours @ 0..48 => tr!("shell-agent-account-hours", "count" => hours.max(1) as i64),
        168 => tr("shell-agent-account-week").into(),
        hours => tr!("shell-agent-account-days", "count" => (hours / 24) as i64),
    };
    let period = match &window.models {
        Some(models) => {
            tr!("shell-agent-account-period-of", "models" => models.clone(), "period" => period)
        }
        None => period,
    };
    let used = format!("{:.0}", window.used);
    match window.resets.and_then(agent_accounts::reset_time) {
        Some(time) => {
            tr!("shell-agent-account-usage-until", "period" => period, "used" => used, "time" => time)
        }
        None => tr!("shell-agent-account-usage", "period" => period, "used" => used),
    }
}

impl SettingsApp {
    pub(super) fn agent_accounts_card(&self) -> Option<Element<'_, ParentMessage>> {
        if !agent_harness::installed() {
            return None;
        }
        let state = self.agent_accounts();
        let mut rows = column![].spacing(2);
        for agent in agent_accounts::ids() {
            rows = rows.push(state.row(agent, self.controls_live()));
        }
        Some(
            self.section_card_for("ai/agents", self.mark_setting("ai/agents", rows))
                .title(tr("shell-agent-accounts-title"))
                .description(tr("shell-agent-accounts-description"))
                .into_element(),
        )
    }
}
