use enzui_activity::{Job, Outcome, Progress, Publisher, Status, Unit, Visibility};
use enzui_shell::ai_recommended::{self, BATCH};
use enzui_shell::{i18n::tr, local_ai};
pub(super) use local_ai::download::{Phase, Reading, reading};
use local_ai::download::{runtime_path, started};

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, ExitCode, Stdio};

const UNIT: &str = "enzui-settings-model-downloads.service";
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
    start(&args, ids)
}

/// Fetches every missing suggested model in one job.
pub(super) fn queue_recommended() -> Result<(), String> {
    start(&["--recommended".to_owned()], &[BATCH.to_owned()])
}

/// Starts the worker unit with `args` and waits until it records `ids`.
fn start(args: &[String], ids: &[String]) -> Result<(), String> {
    let prior: Vec<_> = ids
        .iter()
        .map(|id| reading(id).map(|state| (state.worker, state.start)))
        .collect();
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new("/usr/bin/systemd-run");
    command
        .args([
            "--user",
            "--quiet",
            "--collect",
            "--unit",
            UNIT,
            "--property=Type=exec",
            "--property=KillMode=control-group",
            "--",
        ])
        .arg(exe)
        .arg("--model-download-worker");
    let output = command
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(error.trim().chars().take(300).collect());
    }
    for _ in 0..40 {
        if ids.iter().zip(&prior).all(|(id, prior)| {
            reading(id).is_some_and(|state| Some((state.worker, state.start)) != *prior)
        }) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err(tr("shell-model-download-interrupted").into())
}

pub(super) fn cancel(id: &str) -> Result<(), String> {
    let Some(mut state) = reading(id).filter(Reading::pending) else {
        return Ok(());
    };
    let status = Command::new("/usr/bin/systemctl")
        .args(["--user", "stop", UNIT])
        .status()
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(tr("shell-model-download-interrupted").into());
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
        detail: model.to_owned(),
        ..Status::running(label)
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

fn fetch(
    model: &local_ai::ModelOffer,
    make_default: bool,
    state: &mut Reading,
    observe: &mut dyn FnMut(&Phase),
) -> Result<(), String> {
    let errors = tempfile::tempfile().map_err(|error| error.to_string())?;
    let mut command = Command::new(local_ai::MODELS_TOOL);
    command.args(["fetch", &model.id]);
    if make_default && !model.streaming {
        command.arg("--default");
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(errors.try_clone().map_err(|error| error.to_string())?)
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(phase) = report(&line) {
                observe(&phase);
                state.phase = phase;
                let _ = state.persist();
            }
        }
    }
    if child.wait().map_err(|error| error.to_string())?.success() {
        return Ok(());
    }
    use std::io::{Read, Seek};
    let mut errors = errors;
    let _ = errors.rewind();
    let mut bytes = Vec::new();
    let _ = errors.take(4096).read_to_end(&mut bytes);
    Err(String::from_utf8_lossy(&bytes).lines().last().map_or_else(
        || tr("shell-model-download-interrupted").to_owned(),
        |line| {
            line.trim_start_matches("enzimos-inference-models: ")
                .chars()
                .take(300)
                .collect()
        },
    ))
}

fn worker(ids: &[String], make_default: bool) -> Result<(), String> {
    let choices = verify_choices(ids)?;
    let unavailable = || tr("shell-model-download-interrupted").to_owned();
    let runtime = runtime_path().ok_or_else(unavailable)?;
    let lock = std::fs::File::create(runtime.join("enzui-settings-model-download.lock"))
        .map_err(|error| error.to_string())?;
    lock.try_lock()
        .map_err(|_| tr("shell-model-download-active").to_owned())?;
    let worker = std::process::id();
    let start = started(worker).ok_or_else(unavailable)?;
    let publisher = Publisher::new("dev.enzui.Settings").ok();
    let mut pending: Vec<Reading> = ids
        .iter()
        .map(|id| Reading {
            model: id.clone(),
            phase: Phase::Queued,
            worker,
            start,
        })
        .collect();
    for state in &pending {
        let _ = state.persist();
    }
    let mut failure = None;
    for (model, state) in choices.iter().zip(&mut pending) {
        state.phase = Phase::Downloading { done: 0, total: 0 };
        let _ = state.persist();
        let job = publisher.as_ref().and_then(|publisher| {
            publisher
                .start_with_visibility(
                    status(tr("shell-model-downloading"), &model.title),
                    Visibility::Always,
                )
                .ok()
        });
        let result = fetch(model, make_default, state, &mut |phase| {
            track(phase, job.as_ref(), &model.title);
        });
        state.phase = match result {
            Ok(()) => Phase::Installed,
            Err(error) => {
                failure.get_or_insert_with(|| error.clone());
                Phase::Failed(error)
            }
        };
        let _ = state.persist();
        if let Some(job) = job {
            let _ = job.finish(if state.phase == Phase::Installed {
                Outcome::Succeeded
            } else {
                Outcome::Failed
            });
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Installs one model through the AI service, reporting percent done. The
/// service may still be starting when the job begins, so the first install
/// waits for it; `reached` stays false when it never answered.
fn install_service_model(
    id: &str,
    patient: bool,
    reached: &mut bool,
    observe: &mut dyn FnMut(u8),
) -> Result<(), String> {
    use super::local_ai_settings::control::Client;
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
                    return Err(local_ai::Failure::Unavailable.message(local_ai::Service::Inference));
                }
            }
        };
        *reached = true;
        let (updates, mut progress) = tokio::sync::watch::channel(None);
        let job = client.install(id, true, &updates);
        tokio::pin!(job);
        loop {
            tokio::select! {
                result = &mut job => return result.map_err(super::local_ai_settings::control::error_message),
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
fn recommended_worker() -> Result<(), String> {
    let plan =
        ai_recommended::read().ok_or_else(|| tr("shell-model-catalog-network").to_owned())?;
    let unavailable = || tr("shell-model-download-interrupted").to_owned();
    let runtime = runtime_path().ok_or_else(unavailable)?;
    let lock = std::fs::File::create(runtime.join("enzui-settings-model-download.lock"))
        .map_err(|error| error.to_string())?;
    lock.try_lock()
        .map_err(|_| tr("shell-model-download-active").to_owned())?;
    let worker = std::process::id();
    let start = started(worker).ok_or_else(unavailable)?;
    let reading = |model: &str| Reading {
        model: model.to_owned(),
        phase: Phase::Queued,
        worker,
        start,
    };
    let total = plan.bytes().max(1);
    let mut batch = reading(BATCH);
    batch.phase = Phase::Downloading { done: 0, total };
    let _ = batch.persist();
    let mut pending: Vec<Reading> = plan.items.iter().map(|item| reading(&item.id)).collect();
    for state in &pending {
        let _ = state.persist();
    }
    let job = Publisher::new("dev.enzui.Settings")
        .ok()
        .and_then(|publisher| {
            publisher
                .start_with_visibility(
                    status(tr("shell-model-downloading-all"), ""),
                    Visibility::Always,
                )
                .ok()
        });
    let catalog = local_ai::read_model_catalog();
    let mut finished = 0u64;
    let mut failure = None;
    let mut reached = false;
    let mut waited = false;
    for (item, state) in plan.items.iter().zip(&mut pending) {
        if let Some(job) = &job {
            let _ = job.update(status(tr("shell-model-downloading-all"), &item.title));
        }
        let mut advance = |done: u64| {
            let done = (finished + done.min(item.bytes)).min(total);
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
        state.phase = Phase::Downloading { done: 0, total: 0 };
        let _ = state.persist();
        let result = match item.source {
            ai_recommended::Source::Catalog => catalog
                .iter()
                .find(|offer| offer.id == item.id && !offer.needs_runtime)
                .ok_or_else(|| tr("shell-model-catalog-network").to_owned())
                .and_then(|offer| {
                    let make_default = !offer.streaming;
                    fetch(offer, make_default, state, &mut |phase| {
                        if let Phase::Downloading { done, .. } = phase {
                            advance(*done);
                        }
                    })
                }),
            ai_recommended::Source::Service => {
                let patient = !std::mem::replace(&mut waited, true) || reached;
                install_service_model(&item.id, patient, &mut reached, &mut |percent| {
                    advance(item.bytes * u64::from(percent) / 100);
                })
            }
        };
        advance(item.bytes);
        finished += item.bytes;
        state.phase = match result {
            Ok(()) => Phase::Installed,
            Err(error) => {
                failure.get_or_insert_with(|| error.clone());
                Phase::Failed(error)
            }
        };
        let _ = state.persist();
    }
    batch.phase = failure.clone().map_or(Phase::Installed, Phase::Failed);
    let _ = batch.persist();
    if let Some(job) = job {
        let _ = job.finish(if failure.is_none() {
            Outcome::Succeeded
        } else {
            Outcome::Failed
        });
    }
    failure.map_or(Ok(()), Err)
}

pub(super) fn cli(args: &[OsString]) -> Option<ExitCode> {
    let command = args.first()?.to_str()?;
    let rest = args.get(1..)?;
    match (command, rest) {
        ("--queue-recommended", []) => return Some(report_exit(queue_recommended())),
        ("--model-download-worker", [flag]) if flag == "--recommended" => {
            return Some(report_exit(recommended_worker()));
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
            let _ = writeln!(std::io::stderr(), "enzui-settings: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    fn offer(id: &str, speech: bool, streaming: bool) -> super::local_ai::ModelOffer {
        super::local_ai::ModelOffer {
            id: id.into(),
            title: id.into(),
            size: String::new(),
            description: String::new(),
            speech,
            streaming,
            needs_runtime: false,
            added: false,
            default: false,
            removable: false,
        }
    }

    fn check(ids: &[&str]) -> Result<Vec<String>, String> {
        let catalog = vec![
            offer("lfm3", false, false),
            offer("qwen", false, false),
            offer("whisper-base", true, false),
            offer("kroko-en-streaming", true, true),
            offer("silero-vad", true, true),
        ];
        let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
        super::check_choices(&ids, catalog)
            .map(|offers| offers.into_iter().map(|offer| offer.id).collect())
    }

    #[test]
    fn one_job_fetches_a_selection_and_the_voice_typing_files() {
        let all = ["lfm3", "whisper-base", "kroko-en-streaming", "silero-vad"];
        assert_eq!(check(&all).unwrap(), all);
        assert!(check(&["kroko-en-streaming", "silero-vad"]).is_ok());
        assert!(check(&["lfm3", "qwen"]).is_err(), "two text models");
        assert!(check(&["lfm3", "lfm3"]).is_err());
        assert!(check(&["lfm3", "missing"]).is_err());
        assert!(check(&[]).is_err());
    }
}
