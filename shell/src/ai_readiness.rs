//! Whether an AI is set up that the Assistant can use, and whether on-device
//! AI is still being set up: the first-login model download and the speed
//! test that follows it.

use crate::ai_calibration_activity::Running;
use crate::ai_recommended::BATCH;
use crate::local_ai::{
    self,
    download::{Phase, Reading},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// The download job started and is reading the model catalog.
    Preparing,
    Downloading {
        percent: u8,
    },
    /// The speed test is running; the model is busy until it ends.
    Optimizing {
        step: u64,
        total: u64,
    },
    /// The download stopped before a text model arrived; its reason.
    Failed(String),
}

/// `batch` is the recommended download's record, `calibration` a running
/// speed test and `text_model` whether a local text model is registered.
#[must_use]
pub fn decide(
    batch: Option<&Reading>,
    calibration: Option<Running>,
    text_model: bool,
) -> Readiness {
    if let Some(Running { step, total, .. }) = calibration {
        return Readiness::Optimizing { step, total };
    }
    if text_model {
        return Readiness::Ready;
    }
    match batch.map(|reading| &reading.phase) {
        Some(Phase::Queued) => Readiness::Preparing,
        Some(Phase::Downloading { done, total }) => Readiness::Downloading {
            percent: if *total == 0 {
                0
            } else {
                (done.saturating_mul(100) / total).min(100) as u8
            },
        },
        Some(Phase::Verifying) => Readiness::Downloading { percent: 100 },
        Some(Phase::Failed(reason)) => Readiness::Failed(reason.clone()),
        _ => Readiness::Ready,
    }
}

/// Reads the current state; blocks briefly on the AI service. Without local
/// AI, or with no setup under way, the Assistant is ready as it is.
#[must_use]
pub fn read() -> Readiness {
    if !local_ai::enabled() {
        return Readiness::Ready;
    }
    let batch = local_ai::download::reading(BATCH);
    let text_model = local_ai::read_inference().is_ok_and(|inference| !inference.models.is_empty());
    decide(
        batch.as_ref(),
        crate::ai_calibration_activity::current(),
        text_model,
    )
}

/// The AI a person set up, as far as configuration files tell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SetUp {
    /// An online provider or a paired server, which need no sign-in.
    online: bool,
    /// On-device AI is on; it answers once it has a text model.
    local: bool,
    chatgpt: bool,
    /// AI programs, whose sign-in the agent harness knows.
    programs: Vec<&'static str>,
}

impl SetUp {
    fn account(&self) -> bool {
        self.online || self.chatgpt || !self.programs.is_empty()
    }

    fn any(&self) -> bool {
        self.local || self.account()
    }
}

/// Whether the gateway's configuration has a provider that needs no sign-in,
/// and whether it has the ChatGPT one.
fn providers(config: &serde_json::Value) -> (bool, bool) {
    let mut found = (false, false);
    for provider in config["providers"].as_object().into_iter().flatten() {
        let (kind, enabled) = (&provider.1["kind"], provider.1["enabled"] == true);
        found.0 |= enabled && kind != "local" && kind != "chatgpt-login";
        found.1 |= enabled && kind == "chatgpt-login";
    }
    found
}

fn set_up() -> SetUp {
    let config = local_ai::providers_path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    let (online, chatgpt) = providers(&config);
    SetUp {
        online: online || crate::server_link::any_ai(),
        local: local_ai::chosen(),
        chatgpt,
        programs: crate::agent_accounts::added(),
    }
}

/// Whether an account or online provider is set up, beside on-device AI.
#[must_use]
pub fn account_set_up() -> bool {
    set_up().account()
}

/// Whether on-device AI has a text model, or a first download that the
/// Assistant reports; `None` if its service does not answer.
fn local_ready() -> Option<bool> {
    let batch = local_ai::download::reading(BATCH).map(|reading| reading.phase);
    if matches!(
        batch,
        Some(Phase::Queued | Phase::Downloading { .. } | Phase::Verifying | Phase::Failed(_))
    ) {
        return Some(true);
    }
    local_ai::read_inference()
        .ok()
        .map(|inference| !inference.models.is_empty())
}

fn chatgpt_ready() -> Option<bool> {
    let account = local_ai::chatgpt().ok()?;
    (account.signed_in || account.error.is_none()).then_some(account.signed_in)
}

async fn program_ready(program: &str) -> Option<bool> {
    crate::agent_harness::ready().await.ok()?;
    let account = crate::agent_accounts::status(program).await.ok()?;
    let answered = account.signed_in || account.error.is_none() || !account.installed;
    answered.then_some(account.signed_in)
}

/// How much `check` asks the services behind an AI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Nothing while an AI was ready before and is still configured.
    New,
    /// The same, without starting AI programs.
    Waiting,
    All,
}

fn answer_path() -> Option<std::path::PathBuf> {
    Some(crate::welcome::record_path()?.with_file_name("assistant-ai-ready"))
}

/// The last answer; `None` before the first.
fn answer() -> Option<bool> {
    match std::fs::read_to_string(answer_path()?).ok()?.as_str() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn remember(ready: bool) -> std::io::Result<()> {
    let Some(path) = answer_path() else {
        return Ok(());
    };
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::fs::write(path, if ready { "yes" } else { "no" })
}

/// Whether an AI was set up when it was last known, without asking a service.
/// Before the first answer, one that is configured counts.
#[must_use]
pub fn remembered() -> bool {
    answer().unwrap_or_else(|| set_up().any())
}

/// What `check` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub ready: bool,
    /// One may get ready without a file changing.
    waits: bool,
    /// A service that decides it did not answer.
    unanswered: bool,
}

/// Whether an AI is set up. A service that does not answer keeps what was
/// known, and before the first answer a configured AI counts.
pub async fn check(ask: Ask) -> Found {
    let before = answer();
    let blocking = |work: fn() -> Option<bool>| async move {
        tokio::task::spawn_blocking(work).await.ok().flatten()
    };
    let setup = tokio::task::spawn_blocking(set_up)
        .await
        .unwrap_or_default();
    let waits = setup.local || setup.chatgpt;
    let mut ready = setup.online || setup.any() && before == Some(true) && ask != Ask::All;
    let mut unknown = false;
    let mut found = |answer: Option<bool>| {
        unknown |= answer.is_none();
        answer == Some(true)
    };
    if !ready && setup.local {
        ready = found(blocking(local_ready).await);
    }
    if !ready && setup.chatgpt {
        ready = found(blocking(chatgpt_ready).await);
    }
    for program in setup.programs {
        ready = ready
            || found(if ask == Ask::Waiting {
                None
            } else {
                program_ready(program).await
            });
    }
    let unanswered = unknown && !ready;
    if unanswered {
        ready = before.unwrap_or(true);
    } else if before != Some(ready)
        && let Err(error) = remember(ready)
    {
        eprintln!("Could not remember whether an AI is set up: {error}");
    }
    Found {
        ready,
        waits: waits && !ready,
        unanswered,
    }
}

async fn changed(watch: Option<&tokio::io::unix::AsyncFd<std::os::fd::OwnedFd>>) {
    match watch {
        Some(watch) => {
            let _ = crate::notifications::memory::wake(watch).await;
        }
        None => std::future::pending().await,
    }
}

async fn until(time: Option<tokio::time::Instant>) {
    match time {
        Some(time) => tokio::time::sleep_until(time).await,
        None => std::future::pending().await,
    }
}

/// What the Assistant can use now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usable {
    /// An AI answers.
    pub ai: bool,
    /// Dictation is on.
    pub dictation: bool,
}

impl Usable {
    /// What was last known, without asking a service.
    #[must_use]
    pub fn remembered() -> Self {
        Self {
            ai: remembered(),
            dictation: local_ai::dictation_on(),
        }
    }
}

/// How long to wait before asking a service that did not answer again.
const PAUSES: [u64; 5] = [5, 15, 60, 300, 900];

/// Follows what the Assistant can use.
pub fn changes() -> iced::Subscription<Usable> {
    iced::Subscription::run(|| {
        iced::stream::channel(
            1,
            async |mut output: iced::futures::channel::mpsc::Sender<Usable>| {
                use iced::futures::SinkExt as _;
                use std::time::Duration;
                use tokio::time::Instant;
                let Some(directory) =
                    answer_path().and_then(|path| Some(path.parent()?.to_owned()))
                else {
                    return;
                };
                let _ = std::fs::create_dir_all(&directory);
                let mut last = None;
                let mut ask = Ask::New;
                let mut pauses = PAUSES.iter();
                let mut retry = None;
                loop {
                    // Watching first leaves no change between a reading and the next.
                    let watches =
                        [directory.clone(), directory.join("ai-providers.d")].map(|directory| {
                            crate::notifications::memory::watch_entries(&directory).ok()
                        });
                    let found = check(ask).await;
                    if ask != Ask::Waiting {
                        if !found.unanswered {
                            pauses = PAUSES.iter();
                        }
                        // After the last pause only a file or the network asks again.
                        retry = found.unanswered.then(|| {
                            let pause = pauses.next()?;
                            Some(Instant::now() + Duration::from_secs(*pause))
                        });
                    }
                    let usable = Usable {
                        ai: found.ready,
                        dictation: local_ai::dictation_on(),
                    };
                    if last.replace(usable) != Some(usable) && output.send(usable).await.is_err() {
                        return;
                    }
                    ask = tokio::select! {
                        () = changed(watches[0].as_ref()) => Ask::New,
                        () = changed(watches[1].as_ref()) => Ask::New,
                        // A finished ChatGPT sign-in or model download changes no file here.
                        () = tokio::time::sleep(Duration::from_secs(10)), if found.waits => Ask::Waiting,
                        () = until(retry.flatten()) => Ask::New,
                        () = crate::network_connectivity::connected(), if retry.is_some() => {
                            pauses = PAUSES.iter();
                            Ask::New
                        }
                    };
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
        )
    })
}

/// Has the running desktop notice what changed about the AI.
pub fn recheck<Message: Send + 'static>() -> iced::Task<Message> {
    iced::Task::future(async {
        check(Ask::All).await;
    })
    .discard()
}
