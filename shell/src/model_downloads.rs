use enzimos_shell::activity::fit;
use enzimos_shell::ai_recommended::{self, BATCH};
use enzimos_shell::ai_services::ServiceId;
use enzimos_shell::{
    agent_setup::{self, unit_active},
    i18n::tr,
    local_ai, tr,
};
use enzui_activity::{Job, Outcome, Progress, Publisher, Request, Status, Unit, Visibility};
pub(super) use local_ai::download::{Phase, Reading, reading};
use local_ai::download::{runtime_path, started};

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, ExitCode, Stdio};

const UNIT_PREFIX: &str = "enzui-settings-model-downloads-";
/// Optional acceleration work runs in its own unit, so a retry of the models
/// never waits for it.
const ACCELERATION_UNIT: &str = "enzui-settings-ai-acceleration.service";
fn verify_choices(ids: &[String]) -> Result<Vec<local_ai::ModelOffer>, String> {
    check_choices(ids, local_ai::read_model_catalog())
}

/// The offers for `ids`: at most a text and a speech model, plus the Voice
/// Typing files, so one job can fetch a selection and that engine together.
fn check_choices(
    ids: &[String],
    mut catalog: Vec<local_ai::ModelOffer>,
) -> Result<Vec<local_ai::ModelOffer>, String> {
    let unique = ids.iter().collect::<std::collections::BTreeSet<_>>().len() == ids.len();
    if ids.is_empty() || ids.len() > 4 || !unique {
        return Err(tr("shell-model-choose-download").into());
    }
    let choices: Vec<_> = ids
        .iter()
        .filter_map(|id| {
            catalog
                .iter()
                .position(|offer| offer.id == *id && !offer.needs_runtime)
                .map(|index| catalog.swap_remove(index))
        })
        .collect();
    let selected: Vec<_> = choices.iter().filter(|offer| !offer.streaming).collect();
    if choices.len() != ids.len()
        || selected.len() > 2
        || choices.len() - selected.len() > 2
        || (selected.len() == 2 && selected[0].speech == selected[1].speech)
    {
        return Err(tr("shell-model-choose-download").into());
    }
    Ok(choices)
}

pub(super) fn queue(ids: &[String], make_default: bool) -> Result<(), String> {
    verify_choices(ids)?;
    let mut args = Vec::new();
    if make_default {
        args.push("--default".to_owned());
    }
    args.extend_from_slice(ids);
    start(&args)
}

/// Fetches the missing suggested models in one job: those of `services`, or
/// all of them when it is empty.
pub(super) fn queue_recommended(services: &[ServiceId]) -> Result<(), String> {
    let args: Vec<_> = std::iter::once("--recommended")
        .chain(services.iter().map(|service| service.key()))
        .map(str::to_owned)
        .collect();
    start(&args)
}

/// Runs this program with `args` as the transient user unit `unit`.
fn run_unit(unit: &str, args: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    agent_setup::run_unit(&exe, unit, args)
}

/// Type=exec confirms the worker has started. Each request owns its unit
/// while it waits for the previous download to release the store.
fn start(args: &[String]) -> Result<(), String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map_err(|error| error.to_string())?;
    let unit = format!("{UNIT_PREFIX}{}.service", id.trim());
    let args: Vec<String> = std::iter::once("--model-download-worker".to_owned())
        .chain(args.iter().cloned())
        .collect();
    match run_unit(&unit, &args) {
        Err(_) if unit_active(&unit) => Ok(()),
        result => result,
    }
}

fn download_lock() -> Result<std::fs::File, String> {
    let runtime =
        runtime_path().ok_or_else(|| tr("shell-model-download-interrupted").to_owned())?;
    std::fs::File::create(runtime.join("enzui-settings-model-download.lock"))
        .map_err(|error| error.to_string())
}

pub(super) fn cancel(id: &str) -> Result<(), String> {
    let Some(mut state) = reading(id).filter(Reading::pending) else {
        return Ok(());
    };
    let group = std::fs::read_to_string(format!("/proc/{}/cgroup", state.worker))
        .map_err(|error| error.to_string())?;
    let unit = group.trim().rsplit('/').next().unwrap_or_default();
    if !unit.starts_with(UNIT_PREFIX) || started(state.worker) != Some(state.start) {
        return Err(tr("shell-model-download-interrupted").into());
    }
    let status = Command::new("/usr/bin/systemctl")
        .args(["--user", "stop", unit])
        .status()
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(tr("shell-model-download-interrupted").into());
    }
    let lock = download_lock()?;
    if lock.try_lock().is_err() {
        // The next worker owns the partial files and progress records now.
        return Ok(());
    }
    let _ = Command::new(local_ai::MODELS_TOOL)
        .arg("discard-partial")
        .stdin(Stdio::null())
        .status();
    if reading(id).is_some_and(|current| {
        current.worker == state.worker
            && current.start == state.start
            && current.phase != Phase::Installed
    }) {
        state.phase = Phase::Cancelled;
        let _ = state.persist();
    }
    // A batch also leaves the models it had not finished.
    for mut other in local_ai::download::readings() {
        if other.worker == state.worker && other.start == state.start && other.pending() {
            other.phase = Phase::Cancelled;
            let _ = other.persist();
        }
    }
    Ok(())
}

fn report(line: &str) -> Option<Phase> {
    if line == "verifying" {
        return Some(Phase::Verifying);
    }
    let (done, total) = line.strip_prefix("progress\t")?.split_once('\t')?;
    let (done, total) = (done.parse().ok()?, total.parse().ok()?);
    (total > 0 && done <= total).then_some(Phase::Downloading { done, total })
}

fn status(label: &str, model: &str) -> Status {
    Status {
        detail: fit(model, 160),
        ..Status::running(fit(label, 96))
    }
}

fn track(phase: &Phase, job: Option<&Job>, model: &str) {
    if let Some(job) = job {
        match *phase {
            Phase::Downloading { done, total } if total > 0 => {
                let _ = job.set_progress(
                    Some(Progress {
                        done,
                        total,
                        unit: Unit::Bytes,
                    }),
                    None,
                );
            }
            Phase::Verifying => {
                let _ = job.update(status(tr("shell-model-verifying"), model));
            }
            _ => {}
        }
    }
}

/// Stops the running fetch when the bar's Cancel reaches this worker.
#[derive(Clone, Default)]
struct Stop {
    requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The fetch process while it runs; cleared before it is reaped.
    child: std::sync::Arc<std::sync::Mutex<Option<u32>>>,
}

impl Stop {
    fn request(&self) {
        self.requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pid) = child
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
    }

    fn requested(&self) -> bool {
        self.requested.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn running(&self, pid: Option<u32>) {
        *self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = pid;
    }

    /// Offers Cancel on `job` and stops this worker's fetch when it is pressed.
    /// The worker still reports what happened: a fetch that finished first
    /// ends as succeeded.
    fn offer(&self, job: Option<&Job>) {
        let Some(job) = job else {
            return;
        };
        let _ = job.set_cancellable(true);
        let stop = self.clone();
        job.on_request(move |request| {
            if request == Request::Cancel {
                stop.request();
            }
        });
    }

    /// Leaves no partial model behind after a cancel.
    fn clean_up(&self) {
        if self.requested() {
            let _ = Command::new(local_ai::MODELS_TOOL)
                .arg("discard-partial")
                .stdin(Stdio::null())
                .status();
        }
    }
}

/// Names a finished job by its result, as the bar shows it, with the reason `failed`.
fn result_status(
    job: Option<&Job>,
    outcome: Outcome,
    ready: &str,
    model: &str,
    failed: Option<&str>,
) {
    let mut detail = model.to_owned();
    let label = match outcome {
        Outcome::Succeeded => ready,
        Outcome::Failed => {
            let reason = failed.unwrap_or_else(|| tr("shell-model-download-interrupted"));
            detail = if model.is_empty() {
                reason.to_owned()
            } else {
                format!("{model}: {reason}")
            };
            tr("shell-model-download-failed")
        }
        Outcome::Cancelled => return,
    };
    if let Some(job) = job {
        let _ = job.update(status(label, &detail));
    }
}

// The models tool reports curl's exit status, the service its stderr.
fn failure_key(message: &str, offline: impl FnOnce() -> bool) -> &'static str {
    let code = ["exit status: ", "exit code ", "curl: ("]
        .iter()
        .find_map(|prefix| {
            message
                .split_once(prefix)?
                .1
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse::<u16>()
                .ok()
        });
    if code == Some(23) || message.contains("os error 28") || message.contains("No space left") {
        "shell-model-download-disk-full"
    } else if message.contains("does not match the catalog")
        || message.contains("digest does not match")
        || message.contains("does not match its digest")
    {
        "shell-model-download-damaged"
    } else if message.contains("Network is unreachable") {
        "shell-no-internet-access"
    } else if matches!(code, Some(5..=7 | 18 | 22 | 28 | 35 | 52 | 55 | 56)) {
        if offline() {
            "shell-no-internet-access"
        } else {
            "shell-model-download-server"
        }
    } else {
        "shell-model-download-stopped"
    }
}

fn download_error(error: impl std::fmt::Display) -> String {
    eprintln!("enzimos-settings: model download: {error}");
    tr(failure_key(&error.to_string(), || {
        Command::new("nmcli")
            .args(["-w", "2", "-t", "-f", "CONNECTIVITY", "general"])
            .env("LC_ALL", "C")
            .output()
            .is_ok_and(|out| matches!(out.stdout.trim_ascii(), b"none" | b"limited" | b"portal"))
    }))
    .to_owned()
}

pub(super) fn install_error(error: zbus::Error) -> String {
    use super::local_ai_settings::control;
    if control::busy(&error) {
        return control::error_message(error);
    }
    download_error(control::error_message(error))
}

fn fetch(
    model: &local_ai::ModelOffer,
    make_default: bool,
    state: &mut Reading,
    stop: &Stop,
    observe: &mut dyn FnMut(&Phase),
) -> Result<(), String> {
    let errors = tempfile::tempfile().map_err(download_error)?;
    let mut command = Command::new(local_ai::MODELS_TOOL);
    command.args(["fetch", &model.id]);
    if make_default && !model.streaming {
        command.arg("--default");
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(errors.try_clone().map_err(download_error)?)
        .spawn()
        .map_err(download_error)?;
    stop.running(Some(child.id()));
    if stop.requested() {
        let _ = child.kill();
    }
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(phase) = report(&line) {
                observe(&phase);
                state.phase = phase;
                let _ = state.persist();
            }
        }
    }
    stop.running(None);
    if child.wait().map_err(download_error)?.success() {
        return Ok(());
    }
    use std::io::{Read, Seek};
    let mut errors = errors;
    let _ = errors.rewind();
    let mut bytes = Vec::new();
    let _ = errors.take(4096).read_to_end(&mut bytes);
    Err(download_error(String::from_utf8_lossy(&bytes).trim()))
}

/// Counts a stopped batch as complete once each of its models was fetched after all.
fn complete_batch() {
    if let Some(mut batch) = reading(BATCH).filter(Reading::stopped)
        && fetched_after_all(&batch, &local_ai::download::readings())
    {
        batch.phase = Phase::Installed;
        let _ = batch.persist();
    }
}

fn fetched_after_all(batch: &Reading, readings: &[Reading]) -> bool {
    !batch.members.is_empty()
        && batch.members.iter().all(|id| {
            readings
                .iter()
                .any(|other| other.model == *id && other.phase == Phase::Installed)
        })
}

fn worker(ids: &[String], make_default: bool) -> Result<(), String> {
    let unavailable = || tr("shell-model-download-interrupted").to_owned();
    let lock = download_lock()?;
    lock.lock().map_err(|error| error.to_string())?;
    let choices = verify_choices(ids)?;
    let worker = std::process::id();
    let start = started(worker).ok_or_else(unavailable)?;
    let activity = Activity::connect();
    let stop = Stop::default();
    let mut pending: Vec<Reading> = ids
        .iter()
        .map(|id| Reading {
            model: id.clone(),
            phase: Phase::Queued,
            worker,
            start,
            members: Vec::new(),
        })
        .collect();
    for state in &pending {
        let _ = state.persist();
    }
    let mut failure = None;
    for (model, state) in choices.iter().zip(&mut pending) {
        if stop.requested() {
            state.phase = Phase::Cancelled;
            let _ = state.persist();
            continue;
        }
        if model.added && (model.streaming || !make_default) {
            state.phase = Phase::Installed;
            let _ = state.persist();
            continue;
        }
        state.phase = Phase::Downloading { done: 0, total: 0 };
        let _ = state.persist();
        let job = activity.start(status(tr("shell-model-downloading"), &model.title));
        stop.offer(job.as_ref());
        let result = fetch(model, make_default, state, &stop, &mut |phase| {
            track(phase, job.as_ref(), &model.title);
        });
        state.phase = match result {
            Ok(()) => Phase::Installed,
            // A cancelled fetch ends with an error; it is no failure.
            Err(_) if stop.requested() => Phase::Cancelled,
            Err(error) => {
                failure.get_or_insert_with(|| error.clone());
                Phase::Failed(error)
            }
        };
        let _ = state.persist();
        if state.phase == Phase::Installed {
            complete_batch();
        }
        let outcome = match state.phase {
            Phase::Installed => Outcome::Succeeded,
            Phase::Cancelled => Outcome::Cancelled,
            _ => Outcome::Failed,
        };
        let failed = match &state.phase {
            Phase::Failed(reason) => Some(reason.as_str()),
            _ => None,
        };
        result_status(
            job.as_ref(),
            outcome,
            tr("shell-model-ready"),
            &model.title,
            failed,
        );
        activity.finish(job, outcome);
    }
    stop.clean_up();
    failure.map_or(Ok(()), Err)
}

/// The worker's activity connection. A job shows only while its publisher
/// lives, so the worker keeps one for its whole run and, before it exits,
/// waits until the bar has shown every outcome it finished.
struct Activity {
    publisher: Option<Publisher>,
    shown: std::cell::RefCell<Vec<std::thread::JoinHandle<()>>>,
}

impl Activity {
    /// How long the worker waits for the bar to take and show one outcome:
    /// a broker that restarts gets a moment to come back.
    const SHOW_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);

    fn connect() -> Self {
        Self::with(Publisher::new("dev.enzim.Settings").ok())
    }

    fn with(publisher: Option<Publisher>) -> Self {
        Self {
            publisher,
            shown: std::cell::RefCell::default(),
        }
    }

    fn start(&self, status: Status) -> Option<Job> {
        let job = self
            .publisher
            .as_ref()?
            .start_with_visibility(status, Visibility::Always)
            .ok()?;
        let _ = job.set_symbol(Some("download"));
        Some(job)
    }

    fn finish(&self, job: Option<Job>, outcome: Outcome) {
        if let Some(job) = job {
            self.shown.borrow_mut().push(std::thread::spawn(move || {
                let _ = job.finish_and_wait(outcome, Self::SHOW_LIMIT);
            }));
        }
    }

    /// Publishes a failure on its own, with the reason as its detail.
    fn fail(&self, label: &str, reason: &str) {
        let job = self.start(status(label, reason));
        self.finish(job, Outcome::Failed);
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        for shown in self.shown.take() {
            let _ = shown.join();
        }
    }
}

/// Installs one model through the AI service, reporting percent done. The
/// service may still be starting when the job begins, so the first install
/// waits for it; `reached` stays false when it never answered. A service busy
/// with other work is asked again for a few minutes, until `stop`.
fn install_service_model(
    id: &str,
    select: bool,
    patient: bool,
    stop: &Stop,
    reached: &mut bool,
    observe: &mut dyn FnMut(u8),
) -> Result<(), String> {
    use super::local_ai_settings::control::{self, Client};
    const BUSY_LIMIT: std::time::Duration = std::time::Duration::from_secs(5 * 60);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let mut attempts = 0;
        let client = loop {
            match Client::connect().await {
                Ok(client) => break client,
                Err(_) if patient && attempts < 60 => {
                    attempts += 1;
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
                Err(_) => {
                    return Err(
                        local_ai::Failure::Unavailable.message(local_ai::Service::Inference)
                    );
                }
            }
        };
        *reached = true;
        let (updates, mut progress) = tokio::sync::watch::channel(None);
        let job = async {
            let asked = std::time::Instant::now();
            loop {
                // Once asked, the service can no longer be interrupted.
                if stop.requested() {
                    break Err(zbus::Error::Failure("cancelled".into()));
                }
                match client.install(id, select, &updates).await {
                    Err(error) if control::busy(&error) && asked.elapsed() < BUSY_LIMIT => {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    }
                    result => break result,
                }
            }
        };
        tokio::pin!(job);
        loop {
            tokio::select! {
                result = &mut job => return result.map_err(install_error),
                Ok(()) = progress.changed() => {
                    let percent = *progress.borrow_and_update();
                    if let Some(percent) = percent {
                        observe(percent);
                    }
                }
            }
        }
    })
}

/// Fetches every suggested model the account is missing, catalog models
/// first, as one job whose progress covers them all. A failed model does
/// not stop the others.
fn recommended_worker(only: &[&str]) -> Result<(), String> {
    let unavailable = || tr("shell-model-download-interrupted").to_owned();
    let lock = download_lock()?;
    lock.lock().map_err(|error| error.to_string())?;
    let worker = std::process::id();
    let start = started(worker).ok_or_else(unavailable)?;
    let reading = |model: &str| Reading {
        model: model.to_owned(),
        phase: Phase::Queued,
        worker,
        start,
        members: Vec::new(),
    };
    // Shown from the start: reading the plan can fetch the catalog first.
    let mut batch = reading(BATCH);
    let _ = batch.persist();
    let activity = Activity::connect();
    let stop = Stop::default();
    let job = activity.start(Status::running(tr("shell-model-preparing-downloads")));
    stop.offer(job.as_ref());
    let Some(mut plan) = ai_recommended::read() else {
        let error = tr("shell-model-catalog-network").to_owned();
        batch.phase = Phase::Failed(error.clone());
        let _ = batch.persist();
        result_status(job.as_ref(), Outcome::Failed, "", "", Some(&error));
        activity.finish(job, Outcome::Failed);
        return Err(error);
    };
    plan.items
        .retain(|item| only.is_empty() || only.contains(&item.service.key()));
    batch.members = plan.items.iter().map(|item| item.id.clone()).collect();
    let mut total = plan.bytes().max(1);
    batch.phase = Phase::Downloading { done: 0, total };
    let _ = batch.persist();
    let mut pending: Vec<Reading> = plan.items.iter().map(|item| reading(&item.id)).collect();
    for state in &pending {
        let _ = state.persist();
    }
    let catalog = local_ai::read_model_catalog();
    let mut finished = 0u64;
    let mut failure = None;
    let mut reached = false;
    let mut waited = false;
    let mut show = |done: u64, total: u64| {
        batch.phase = Phase::Downloading { done, total };
        let _ = batch.persist();
        if let Some(job) = &job {
            let _ = job.set_progress(
                Some(Progress {
                    done,
                    total,
                    unit: Unit::Bytes,
                }),
                None,
            );
        }
    };
    for (item, state) in plan.items.iter().zip(&mut pending) {
        // A service install cannot be interrupted; Cancel takes effect after it.
        if stop.requested() {
            state.phase = Phase::Cancelled;
            let _ = state.persist();
            continue;
        }
        if let Some(job) = &job {
            let _ = job.update(status(tr("shell-model-downloading-all"), &item.title));
        }
        let mut advance = |done: u64| show((finished + done.min(item.bytes)).min(total), total);
        state.phase = Phase::Downloading { done: 0, total: 0 };
        let _ = state.persist();
        let result = match item.source {
            ai_recommended::Source::Catalog => catalog
                .iter()
                .find(|offer| offer.id == item.id && !offer.needs_runtime)
                .ok_or_else(|| tr("shell-model-catalog-network").to_owned())
                .and_then(|offer| {
                    let make_default = !offer.streaming;
                    fetch(offer, make_default, state, &stop, &mut |phase| {
                        if let Phase::Downloading { done, .. } = phase {
                            advance(*done);
                        }
                    })
                }),
            ai_recommended::Source::Service => {
                let patient = !std::mem::replace(&mut waited, true) || reached;
                install_service_model(
                    &item.id,
                    true,
                    patient,
                    &stop,
                    &mut reached,
                    &mut |percent| {
                        advance(item.bytes * u64::from(percent) / 100);
                    },
                )
            }
        };
        credit(&mut finished, &mut total, item.bytes, result.is_ok());
        show(finished, total);
        state.phase = match result {
            Ok(()) => Phase::Installed,
            Err(_) if stop.requested() => Phase::Cancelled,
            Err(error) => {
                failure.get_or_insert_with(|| error.clone());
                Phase::Failed(error)
            }
        };
        let _ = state.persist();
    }
    batch.phase = if stop.requested() {
        Phase::Cancelled
    } else {
        failure.clone().map_or(Phase::Installed, Phase::Failed)
    };
    let _ = batch.persist();
    let installed =
        plan.items.is_empty() || pending.iter().any(|state| state.phase == Phase::Installed);
    let outcome = if stop.requested() {
        Outcome::Cancelled
    } else if failure.is_none() {
        Outcome::Succeeded
    } else {
        Outcome::Failed
    };
    result_status(
        job.as_ref(),
        outcome,
        tr("shell-models-ready"),
        "",
        failure.as_deref(),
    );
    activity.finish(job, outcome);
    stop.clean_up();
    if installed && outcome != Outcome::Cancelled && local_ai::enabled() {
        let _ = local_ai::ensure_gateway_ready();
        // Already running from an earlier download is as good as started.
        let _ = run_unit(
            ACCELERATION_UNIT,
            &[
                "--model-download-worker".to_owned(),
                "--accelerate".to_owned(),
            ],
        );
    }
    // The models are done: a retry may start while the outcome is shown.
    drop(lock);
    failure.map_or(Ok(()), Err)
}

fn acceleration_worker() -> Result<(), String> {
    let runtime =
        runtime_path().ok_or_else(|| tr("shell-model-download-interrupted").to_owned())?;
    let lock = std::fs::File::create(runtime.join("enzui-settings-ai-acceleration.lock"))
        .map_err(|error| error.to_string())?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    accelerate(&Activity::connect());
    Ok(())
}

/// Counts a finished item's bytes as received. A failed item's bytes never
/// arrived, so it leaves the total instead.
fn credit(finished: &mut u64, total: &mut u64, bytes: u64, received: bool) {
    if received {
        *finished = (*finished + bytes).min(*total);
    } else {
        *total = total.saturating_sub(bytes).max(*finished).max(1);
    }
}

/// Whether this device's OpenVINO runtime can accelerate AI, from the AI
/// service's per-unit acceleration states.
#[derive(Debug, PartialEq, Eq)]
enum Capability {
    /// The runtime probed a GPU or NPU and supports it.
    Ready,
    /// The probe has not run yet, or the hardware is still being listed.
    Settling,
    /// No GPU or NPU, or the runtime cannot use the ones present.
    Unavailable,
}

fn capability(hardware: &std::collections::BTreeMap<String, String>) -> Capability {
    let accelerators: Vec<&str> = hardware
        .iter()
        .filter(|(unit, _)| matches!(unit.as_str(), "gpu" | "npu"))
        .map(|(_, state)| state.as_str())
        .collect();
    if accelerators.contains(&"ready") {
        Capability::Ready
    } else if accelerators.is_empty() || accelerators.contains(&"undetected-by-runtime") {
        Capability::Settling
    } else {
        Capability::Unavailable
    }
}

/// After the models: once the AI component install has ended, and only when
/// the runtime reports a usable GPU or NPU, fetches this device's
/// acceleration bundles as their own job and starts the first speed test.
/// Without capable hardware nothing is downloaded and the models stay as
/// they are.
fn accelerate(activity: &Activity) {
    use enzimos_shell::ai_components::Setup;
    const SETUP_LIMIT: std::time::Duration = std::time::Duration::from_secs(31 * 60);
    const SETTLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(3 * 60);
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    // The Shell shows the component install itself; this only waits for it.
    let waiting = std::time::Instant::now();
    let mut unknown = 0;
    loop {
        let setup = runtime.block_on(async {
            match zbus::Connection::system().await {
                Ok(system) => enzimos_shell::ai_components::hardware_setup(&system).await,
                Err(_) => Setup::Unknown,
            }
        });
        match setup {
            Setup::Failed => return,
            Setup::Succeeded => break,
            Setup::Unknown if unknown >= 5 => break,
            _ if waiting.elapsed() >= SETUP_LIMIT => return,
            Setup::Unknown => unknown += 1,
            Setup::Running => unknown = 0,
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    let settling = std::time::Instant::now();
    loop {
        let reading = local_ai::read_inference().map_or(Capability::Settling, |inference| {
            capability(&inference.acceleration_hardware)
        });
        match reading {
            Capability::Ready => break,
            Capability::Settling if settling.elapsed() < SETTLE_LIMIT => {
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
            Capability::Settling | Capability::Unavailable => return,
        }
    }
    let offers = runtime
        .block_on(async {
            use super::local_ai_settings::control::Client;
            Client::connect().await?.acceleration_offers().await
        })
        .unwrap_or_default();
    if offers.is_empty() {
        return;
    }
    let job = activity.start(Status::running(tr("shell-model-downloading-acceleration")));
    let mut total = offers.iter().map(|(_, _, bytes)| bytes).sum::<u64>().max(1);
    let mut finished = 0u64;
    let mut installed = false;
    let mut failed = None;
    let mut reached = true;
    for (id, title, bytes) in offers {
        if let Some(job) = &job {
            let _ = job.update(status(tr("shell-model-downloading-acceleration"), &title));
        }
        let result = install_service_model(
            &id,
            false,
            true,
            &Stop::default(),
            &mut reached,
            &mut |percent| {
                if let Some(job) = &job {
                    let _ = job.set_progress(
                        Some(Progress {
                            done: (finished + bytes * u64::from(percent) / 100).min(total),
                            total,
                            unit: Unit::Bytes,
                        }),
                        None,
                    );
                }
            },
        );
        credit(&mut finished, &mut total, bytes, result.is_ok());
        match result {
            Ok(()) => installed = true,
            Err(error) => {
                failed.get_or_insert(error);
            }
        }
    }
    if let (Some(job), Some(reason)) = (&job, &failed) {
        let _ = job.update(status(tr("shell-ai-acceleration-failed"), reason));
    }
    activity.finish(
        job,
        if failed.is_none() {
            Outcome::Succeeded
        } else {
            Outcome::Failed
        },
    );
    if installed && let Err(reason) = start_calibration() {
        activity.fail(tr("shell-ai-calibration-start-failed"), &reason);
    }
}

/// Asks the AI service for its first speed test. It may still be loading
/// the new bundles, so a refusal is retried briefly; a test already running
/// or queued counts as started.
fn start_calibration() -> Result<(), String> {
    let mut last = local_ai::Failure::Unavailable;
    for _ in 0..10 {
        match local_ai::request_calibration() {
            Ok(()) | Err(local_ai::Failure::Conflict) => return Ok(()),
            Err(failure) => last = failure,
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    Err(last.message(local_ai::Service::Inference))
}

/// Installs an agent program with its company's installer. It shows in the bar, and
/// goes on when the window that asked for it closes.
fn install_agent(id: &str) -> Result<(), String> {
    use enzimos_shell::{agent_accounts, agent_harness};
    let name = agent_accounts::name(id).ok_or("unknown program")?;
    let activity = Activity::connect();
    let job = activity.start(status(
        &tr!("shell-agent-account-installing",
            "agent" => name, "vendor" => agent_accounts::vendor(id)),
        "",
    ));
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
        .and_then(|runtime| {
            runtime.block_on(async {
                agent_harness::ready().await?;
                agent_accounts::request("agents.install", id).await
            })
        })
        .and_then(|_| agent_accounts::set_added(id, true));
    let (outcome, label, reason) = match &result {
        Ok(()) => (
            Outcome::Succeeded,
            tr!("ai-account-installed", "name" => name),
            "",
        ),
        Err(error) => (
            Outcome::Failed,
            tr!("shell-agent-account-install-unfinished", "agent" => name),
            error.as_str(),
        ),
    };
    if let Some(job) = &job {
        let _ = job.update(status(&label, reason));
    }
    if let Some(path) = agent_setup::install_result(id) {
        let _ = std::fs::write(path, result.as_ref().err().map_or("", String::as_str));
    }
    activity.finish(job, outcome);
    result
}

pub(super) fn cli(args: &[OsString]) -> Option<ExitCode> {
    let command = args.first()?.to_str()?;
    let rest = args.get(1..)?;
    match (command, rest) {
        ("--queue-recommended", services) => {
            let services: Vec<_> = services
                .iter()
                .filter_map(|key| ServiceId::from_key(key.to_str()?))
                .collect();
            return Some(report_exit(queue_recommended(&services)));
        }
        ("--install-agent", [id]) => return Some(report_exit(install_agent(id.to_str()?))),
        ("--model-download-worker", [flag, services @ ..]) if flag == "--recommended" => {
            let only: Vec<_> = services.iter().filter_map(|key| key.to_str()).collect();
            return Some(report_exit(recommended_worker(&only)));
        }
        ("--model-download-worker", [flag]) if flag == "--accelerate" => {
            return Some(report_exit(acceleration_worker()));
        }
        _ => {}
    }
    let run = match command {
        "--queue-models" => queue,
        "--model-download-worker" => worker,
        _ => return None,
    };
    let make_default = if command == "--queue-models" {
        !rest.iter().any(|arg| arg == "--keep-default")
    } else {
        rest.first().is_some_and(|arg| arg == "--default")
    };
    let ids = rest
        .iter()
        .filter(|arg| *arg != "--default" && *arg != "--keep-default")
        .map(|arg| arg.to_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>();
    Some(report_exit(
        ids.ok_or_else(|| tr("shell-model-choose-download").to_owned())
            .and_then(|ids| run(&ids, make_default)),
    ))
}

fn report_exit(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "enzimos-settings: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod batch_tests {
    use super::{BATCH, Phase, Reading, fetched_after_all};

    #[test]
    fn download_errors_distinguish_connection_storage_and_verification() {
        for (detail, offline, key) in [
            (
                "the download failed (exit status: 6)",
                true,
                "shell-no-internet-access",
            ),
            ("exit code 6", false, "shell-model-download-server"),
            (
                "curl: (7) Failed to connect",
                false,
                "shell-model-download-server",
            ),
            ("exit status: 28", false, "shell-model-download-server"),
            ("os error 28", false, "shell-model-download-disk-full"),
            (
                "curl: (23) Failed writing",
                false,
                "shell-model-download-disk-full",
            ),
            (
                "the download's SHA-256 does not match the catalog",
                false,
                "shell-model-download-damaged",
            ),
            ("exit status: 60", false, "shell-model-download-stopped"),
        ] {
            assert_eq!(super::failure_key(detail, || offline), key, "{detail}");
        }
    }

    #[test]
    fn a_batch_is_complete_only_with_every_model() {
        let reading = |model: &str, phase, members: &[&str]| Reading {
            model: model.into(),
            phase,
            worker: 9,
            start: 1,
            members: members.iter().map(ToString::to_string).collect(),
        };
        let batch = reading(BATCH, Phase::Failed("busy".into()), &["text", "ocr"]);
        let text = reading("text", Phase::Installed, &[]);
        let missed = reading("ocr", Phase::Failed("busy".into()), &[]);
        assert!(!fetched_after_all(&batch, &[text.clone(), missed]));
        let ocr = reading("ocr", Phase::Installed, &[]);
        assert!(fetched_after_all(&batch, &[text, ocr]));
    }
}

#[cfg(test)]
mod activity_tests {
    use super::{Activity, Outcome, Publisher, Status};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    /// Answers like the broker, `ready` late, and records every command it
    /// receives.
    fn broker(socket: &std::path::Path, ready: std::time::Duration) -> Arc<Mutex<Vec<String>>> {
        let listener = UnixListener::bind(socket).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&log);
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut writer = stream.try_clone().unwrap();
            for (revision, line) in BufReader::new(stream)
                .lines()
                .map_while(Result::ok)
                .enumerate()
            {
                let reply = if line.contains(r#""op":"publish""#) {
                    std::thread::sleep(ready);
                    r#"{"op":"ready","version":1,"lease_ms":90000,"heartbeat_ms":30000,"rate_per_second":4,"burst":8}"#.to_owned()
                } else {
                    format!(r#"{{"op":"ack","revision":{revision},"changed":true}}"#)
                };
                seen.lock().unwrap().push(line);
                if writer.write_all(format!("{reply}\n").as_bytes()).is_err() {
                    return;
                }
            }
        });
        log
    }

    #[test]
    fn a_failure_before_the_broker_is_ready_still_reaches_it() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("service.sock");
        let log = broker(&socket, std::time::Duration::from_millis(500));
        {
            let activity = Activity::with(Publisher::at_socket("dev.enzim.Settings", socket).ok());
            let job = activity.start(Status::running("Preparing AI downloads…"));
            assert!(job.is_some());
            activity.finish(job, Outcome::Failed);
            // Dropping the activity here is the end of the worker.
        }
        let log = log.lock().unwrap();
        assert!(
            log.iter()
                .any(|line| line.contains("Preparing AI downloads")),
            "{log:?}"
        );
        assert!(
            log.iter()
                .any(|line| line.contains(r#""op":"finish""#) && line.contains("failed")),
            "{log:?}"
        );
    }
}
