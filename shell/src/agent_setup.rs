//! Installs, updates and signs in to the agent programs for Settings and Welcome.
use crate::{
    agent_accounts::{self, Account},
    agent_harness,
    i18n::tr,
    sign_in_window::{self, Closed, Window},
    tr,
};
use iced::{
    Task,
    futures::{SinkExt as _, channel::mpsc::Sender},
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Notify;

pub const CLAUDE: &str = "agent-claude";
/// How old a shown account may get while the page is open.
const AGE: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub struct State {
    pub accounts: Option<Vec<Account>>,
    /// Sign-in pages open in the temporary window, not in the default browser.
    temporary: bool,
    /// The programs on this computer.
    found: Vec<&'static str>,
    reading: bool,
    read: Option<Instant>,
    pub job: Option<Job>,
    serial: u64,
    error: Option<(&'static str, String)>,
    /// The chosen kind of Claude account, while the person is asked for it.
    pub claude: Option<usize>,
    /// The program whose plan and limits are open.
    pub plan: Option<&'static str>,
}

/// The operation in progress. Dropping it cancels the work, except an installation,
/// which goes on in its own unit.
pub struct Job {
    pub agent: &'static str,
    pub step: Step,
    pub page: Option<String>,
    pub copied: bool,
    window: Arc<Notify>,
    pub place: Place,
    _handle: iced::task::Handle,
}

/// Where the person finds the sign-in page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    DefaultBrowser,
    TemporaryWindow,
    /// The person closed the temporary window. The sign-in still waits.
    Closed,
    Unopened,
}

impl Place {
    /// Whether the page has to be opened again to go on.
    #[must_use]
    pub fn is_gone(self) -> bool {
        matches!(self, Self::Closed | Self::Unopened)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Starting,
    Installing,
    Updating,
    SigningIn,
    Leaving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Install the program if needed, offer it in the Assistant and sign in if needed.
    /// Claude Code signs in only with the kind of account the person chose.
    Add(Option<&'static str>),
    Update,
    SignIn(Option<&'static str>),
    SignOut,
    Remove,
}

#[derive(Clone, Debug)]
pub enum Message {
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
    Shown(u64, Place),
    /// Also show the sign-in page in a temporary window, or show it again.
    TemporaryWindow,
}

/// What an account's row says.
#[derive(Debug, Default)]
pub struct Line {
    /// Progress or a problem.
    pub detail: Option<String>,
    pub state: String,
    /// The button's label and what it does.
    pub action: Option<(&'static str, Message)>,
}

async fn sign_in(
    run: &Run,
    account: Option<&'static str>,
    output: &mut Sender<Message>,
) -> Result<(), String> {
    let serial = run.serial;
    let _ = output.send(Message::Step(serial, Step::SigningIn)).await;
    let (found, mut pages) = tokio::sync::mpsc::unbounded_channel();
    let request = agent_accounts::sign_in(run.agent, account, |page| {
        let _ = found.send(page);
    });
    tokio::pin!(request);
    let mut page: Option<String> = None;
    let mut window: Option<Window> = None;
    loop {
        let place = tokio::select! {
            biased;
            result = &mut request => return result,
            Some(next) = pages.recv() => {
                let _ = output.send(Message::Page(serial, next.clone())).await;
                let place = show(&next, run.temporary, &mut window);
                page = Some(next);
                place
            }
            () = run.window.notified(), if page.is_some() => {
                show(page.as_deref().unwrap_or_default(), true, &mut window)
            }
            closed = async {
                match &mut window {
                    Some(window) => window.closed().await,
                    None => std::future::pending().await,
                }
            } => {
                window = None;
                match closed {
                    Closed::ByPerson => Place::Closed,
                    Closed::HandedOver => Place::DefaultBrowser,
                    Closed::Failed => Place::Unopened,
                }
            }
        };
        let _ = output.send(Message::Shown(serial, place)).await;
    }
}

/// Opens `page` in a temporary window if asked to and possible, or else in the
/// default browser.
fn show(page: &str, temporary: bool, window: &mut Option<Window>) -> Place {
    if temporary && sign_in_window::available() {
        *window = Window::open(page).ok();
        if window.is_some() {
            Place::TemporaryWindow
        } else {
            Place::Unopened
        }
    } else if sign_in_window::open_page(page).is_ok() {
        Place::DefaultBrowser
    } else {
        Place::Unopened
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(tr("shell-it-gave-no-reason").into()))
}

async fn set_added(agent: &'static str, on: bool) -> Result<(), String> {
    blocking(move || agent_accounts::set_added(agent, on)).await
}

/// The unit that installs `agent`.
fn unit(agent: &str) -> String {
    format!("enzimos-install-{agent}")
}

/// Where the installation leaves its result: nothing, or why it failed.
#[must_use]
pub fn install_result(agent: &str) -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|runtime| runtime.join(format!("{}.result", unit(agent))))
}

/// Runs `program` with `args` as the transient user unit `unit`.
///
/// # Errors
/// The unit is loaded already or cannot be started.
pub fn run_unit(program: &std::path::Path, unit: &str, args: &[String]) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/systemd-run")
        .args([
            "--user",
            "--quiet",
            "--collect",
            "--unit",
            unit,
            "--property=Type=exec",
            "--property=KillMode=control-group",
            "--",
        ])
        .arg(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(error.trim().chars().take(300).collect())
}

#[must_use]
pub fn unit_active(unit: &str) -> bool {
    std::process::Command::new("/usr/bin/systemctl")
        .args(["--user", "--quiet", "is-active", unit])
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Installs `agent` in its own unit, which goes on when this program closes, or
/// waits for the installation that runs already.
async fn install(agent: &'static str) -> Result<(), String> {
    let started = blocking(move || {
        let result = install_result(agent).ok_or("")?;
        if !result.exists() && unit_active(&unit(agent)) {
            return Ok(());
        }
        let _ = std::fs::remove_file(&result);
        let args = ["--install-agent".to_owned(), agent.to_owned()];
        // A finished installation can still be showing its outcome in the bar.
        for _ in 0..80 {
            let started = run_unit(&crate::welcome::settings_program(), &unit(agent), &args);
            if started.is_ok() || !unit_active(&unit(agent)) {
                return started;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(String::new())
    })
    .await;
    if started.is_err() {
        // Without a user service manager it ends with this program.
        return agent_accounts::request("agents.install", agent)
            .await
            .map(|_| ());
    }
    loop {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let result = blocking(move || {
            let active = unit_active(&unit(agent));
            let text = install_result(agent).and_then(|path| std::fs::read_to_string(path).ok());
            Ok(match text {
                Some(error) if error.is_empty() => Some(Ok(())),
                Some(error) => Some(Err(error)),
                None if active => None,
                None => Some(Err(tr("shell-it-gave-no-reason").into())),
            })
        })
        .await?;
        if let Some(result) = result {
            return result;
        }
    }
}

/// Ends the installation of `agent`, whichever program started it.
fn stop_installing(agent: &str) {
    let _ = std::process::Command::new("/usr/bin/systemctl")
        .args(["--user", "--no-block", "stop", &unit(agent)])
        .stdin(std::process::Stdio::null())
        .status();
}

struct Run {
    agent: &'static str,
    action: Action,
    serial: u64,
    temporary: bool,
    window: Arc<Notify>,
}

async fn perform(run: &Run, output: &mut Sender<Message>) -> Result<(), String> {
    let Run {
        agent,
        action,
        serial,
        ..
    } = *run;
    if action == Action::Remove {
        return set_added(agent, false).await;
    }
    agent_harness::ready().await?;
    match action {
        Action::Add(account) => {
            let mut status = agent_accounts::status(agent).await?;
            if !status.installed {
                let _ = output.send(Message::Step(serial, Step::Installing)).await;
                install(agent).await?;
                status = agent_accounts::status(agent).await?;
            }
            set_added(agent, true).await?;
            if status.signed_in || status.outdated || agent == CLAUDE && account.is_none() {
                Ok(())
            } else {
                sign_in(run, account, output).await
            }
        }
        Action::Update => {
            let _ = output.send(Message::Step(serial, Step::Updating)).await;
            agent_accounts::request("agents.update", agent)
                .await
                .map(|_| ())
        }
        Action::SignIn(account) => sign_in(run, account, output).await,
        Action::SignOut => agent_accounts::request("agents.sign_out", agent)
            .await
            .map(|_| ()),
        Action::Remove => Ok(()),
    }
}

impl State {
    /// Opens sign-in pages in the temporary window, for people without a set-up browser.
    #[must_use]
    pub fn temporary() -> Self {
        Self {
            temporary: true,
            ..Self::default()
        }
    }

    /// The accounts offered in the Assistant.
    pub fn added(&self) -> impl Iterator<Item = &str> {
        self.accounts
            .iter()
            .flatten()
            .map(|account| account.id.as_str())
    }

    /// Whether the accounts were read, where there are any to read.
    pub fn known(&self) -> bool {
        self.accounts.is_some() || self.read.is_some() || !agent_harness::installed()
    }

    /// The programs that can answer now.
    pub fn signed_in(&self) -> impl Iterator<Item = &str> {
        self.accounts
            .iter()
            .flatten()
            .filter(|account| account.signed_in)
            .map(|account| account.id.as_str())
    }

    pub fn working(&self) -> bool {
        self.job.is_some()
    }

    /// What starts or finishes setting up a program that can't answer yet.
    pub fn set_up(&self, agent: &'static str) -> Option<Message> {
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
    pub fn gives_up(&self, message: &Message, agent: &str) -> bool {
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

    pub fn close(&mut self) {
        self.claude = None;
        self.plan = None;
    }

    #[must_use]
    pub fn account(&self, agent: &str) -> Option<&Account> {
        self.accounts
            .iter()
            .flatten()
            .find(|account| account.id == agent)
    }

    pub fn update(&mut self, message: Message, live: bool) -> Task<Message> {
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
                    Message::Loaded(accounts, found)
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
                let window = Arc::new(Notify::new());
                let run = Run {
                    agent,
                    action,
                    serial,
                    temporary: self.temporary,
                    window: Arc::clone(&window),
                };
                let (task, handle) = Task::run(
                    iced::stream::channel(8, async move |mut output: Sender<Message>| {
                        let result = perform(&run, &mut output).await;
                        crate::ai_readiness::check(crate::ai_readiness::Ask::All).await;
                        let _ = output.send(Message::Done(serial, result)).await;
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
                    window,
                    place: Place::DefaultBrowser,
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
                if let Some(job) = self.job.take()
                    && job.step == Step::Installing
                {
                    std::thread::spawn(move || stop_installing(job.agent));
                }
                self.serial = self.serial.wrapping_add(1);
                return self.reread(live);
            }
            Message::CopyLink => {
                if let Some(page) = self.job.as_ref().and_then(|job| job.page.clone()) {
                    let serial = self.serial;
                    return iced::clipboard::write(page)
                        .map(move |result| Message::Copied(serial, result.is_ok()));
                }
            }
            Message::Shown(serial, place) if serial == self.serial => {
                if let Some(job) = &mut self.job {
                    job.place = place;
                }
            }
            Message::TemporaryWindow => {
                if let Some(job) = &self.job {
                    job.window.notify_one();
                }
            }
            Message::Copied(serial, copied) if serial == self.serial => {
                if let Some(job) = &mut self.job {
                    job.copied = copied;
                }
            }
            Message::Step(..)
            | Message::Page(..)
            | Message::Shown(..)
            | Message::Done(..)
            | Message::Copied(..) => {}
        }
        Task::none()
    }

    /// What the row of `agent` says and offers.
    #[must_use]
    pub fn line(&self, agent: &'static str) -> Line {
        let name = agent_accounts::name(agent).unwrap_or(agent);
        let mut line = Line::default();
        if let Some(job) = self.job.as_ref().filter(|job| job.agent == agent) {
            line.detail = Some(match (job.step, &job.page) {
                (Step::Installing, _) => tr!("shell-agent-account-installing",
                    "agent" => name, "vendor" => agent_accounts::vendor(agent)),
                (Step::Updating, _) => tr!("shell-agent-account-updating", "agent" => name),
                (Step::SigningIn, Some(_)) => tr(match job.place {
                    Place::DefaultBrowser => "ai-chatgpt-waiting",
                    Place::TemporaryWindow => "ai-account-in-window",
                    Place::Closed => "ai-account-sign-in-closed",
                    Place::Unopened => "shell-the-browser-could-not-be-opened",
                })
                .into(),
                _ => tr("shell-checking").into(),
            });
            return line;
        }
        let mut start = |label| line.action = self.set_up(agent).map(|message| (label, message));
        match self.account(agent) {
            Some(account) if account.signed_in => {
                line.state = account.email.as_ref().map_or_else(
                    || tr("shell-signed-in").to_owned(),
                    |email| tr!("shell-signed-in-as", "arg0" => email.clone()),
                );
                line.detail = account
                    .update
                    .as_ref()
                    .filter(|_| account.own)
                    .map(|update| tr!("ai-account-update-ready", "version" => update.clone()));
            }
            Some(account) if account.outdated => {
                start("shell-agent-account-update");
                let outdated = tr!("shell-agent-account-outdated-here", "agent" => name);
                line.detail = Some(match version(account).filter(|_| !account.own) {
                    Some(version) => format!("{outdated}\n{version}"),
                    None => outdated,
                });
            }
            Some(Account {
                error: Some(error), ..
            }) => line.detail = Some(error.clone()),
            Some(account) if account.installed => {
                start("shell-sign-in");
                line.state = tr("ai-account-signed-out").into();
            }
            Some(_) => {
                start("shell-set-up");
                line.state = tr("shell-not-installed").into();
            }
            None => {
                start("shell-set-up");
                line.state = tr("ai-account-not-set-up").into();
            }
        }
        if let Some((_, error)) = self
            .error
            .as_ref()
            .filter(|(failed, _)| *failed == agent && self.job.is_none())
        {
            line.detail = Some(error.clone());
        }
        line
    }

    fn reread(&mut self, live: bool) -> Task<Message> {
        self.read = None;
        self.update(Message::Refresh, live)
    }
}

/// The program's version, and how it is updated.
#[must_use]
pub fn version(account: &Account) -> Option<String> {
    let version = account.version.clone()?;
    Some(match (&account.update, &account.path) {
        (_, Some(path)) if !account.own => tr!("shell-agent-account-version-elsewhere",
            "version" => version, "path" => path.clone()),
        (Some(update), _) => tr!("shell-agent-account-version-update", "version" => version,
            "update" => update.clone(), "vendor" => agent_accounts::vendor(&account.id)),
        _ => tr!("shell-agent-account-version", "version" => version),
    })
}
