//! App updates that keep failing in the background, as one entry in the bar.
//!
//! The updater lists each app that failed, how many rounds in a row and why.
//! One failed round is no news: the next one often works.

use crate::activity::fit;
use crate::i18n::tr;
use crate::notifications::memory::{wake, watch_entries};
use crate::tr;
use enzui_activity::{Outcome, Publisher, Request, Status, Visibility};
use iced::futures::{StreamExt as _, stream::FuturesUnordered};
use std::path::{Path, PathBuf};
use std::time::Duration;

const STORE: &str = "dev.enzim.Store";
const LIST: &str = "flatpak-updates.failed";
const ROUNDS: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Failure {
    app: String,
    reason: String,
}

fn state() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
}

/// Where the updater keeps its lists: for the person and for the system.
fn folders() -> Vec<PathBuf> {
    state()
        .map(|state| state.join("enzim-store"))
        .into_iter()
        .chain([PathBuf::from("/var/lib/enzim-store")])
        .collect()
}

fn read(path: &Path) -> String {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.is_file() && meta.len() <= 64 * 1024)
        .and_then(|_| std::fs::read_to_string(path).ok())
        .unwrap_or_default()
}

fn parse(list: &str) -> Vec<Failure> {
    let mut failures: Vec<Failure> = Vec::new();
    for line in list.lines() {
        let mut words = line.split_whitespace();
        let (Some(app), Some(rounds), Some(reason)) = (words.next(), words.next(), words.next())
        else {
            continue;
        };
        if crate::web_apps::validate_flatpak_app_id(app)
            && rounds.parse().is_ok_and(|rounds: u32| rounds >= ROUNDS)
            && reason != "repository-unreachable"
            && !failures.iter().any(|known| known.app == app)
        {
            failures.push(Failure {
                app: app.to_owned(),
                reason: reason.to_owned(),
            });
        }
    }
    failures
}

fn reason(code: &str) -> &'static str {
    tr(match code {
        "out-of-space" => "shell-app-update-no-space",
        "runtime-unavailable" => "shell-app-update-needs-missing",
        "app-not-found" | "app-not-resolved" | "remote-not-found" => "shell-app-update-not-offered",
        "untrusted-source" => "shell-app-update-signature",
        "needs-newer-flatpak" => "shell-app-update-newer-system",
        "invalid-data" => "shell-app-update-bad-data",
        "not-authorized" => "shell-app-update-refused",
        "timed-out" => "shell-app-update-timed-out",
        "installed-source-changed" | "review-stale" => "shell-app-update-changed",
        _ => "shell-app-update-unknown",
    })
}

fn status(failures: &[Failure]) -> Status {
    let name = |failure: &Failure| {
        crate::search::catalogue::name_for_app_id(&failure.app)
            .unwrap_or_else(|| failure.app.clone())
    };
    let (label, detail) = if let [failure] = failures {
        (
            tr!("shell-app-not-updated", "name" => name(failure)),
            reason(&failure.reason).to_owned(),
        )
    } else {
        let first = failures.first().map(|failure| reason(&failure.reason));
        let same = failures
            .iter()
            .all(|failure| Some(reason(&failure.reason)) == first);
        (
            tr!("shell-apps-not-updated", "count" => failures.len()),
            match first {
                Some(reason) if same => reason.to_owned(),
                _ => failures.iter().map(name).collect::<Vec<_>>().join(", "),
            },
        )
    };
    Status {
        detail: fit(&detail, 160),
        ..Status::running(fit(&label, 96))
    }
}

/// Tells of a failure once: the apps already told of are remembered until
/// their updates work again.
fn untold(path: &Path, failures: &[Failure]) -> bool {
    let told = read(path);
    let known = |failure: &Failure| told.lines().any(|app| app == failure.app);
    let news = !failures.iter().all(known);
    let now: String = failures
        .iter()
        .map(|failure| format!("{}\n", failure.app))
        .collect();
    if now != told {
        let saved = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(path, now));
        if let Err(error) = saved {
            eprintln!("Failed app updates were not remembered: {error}");
            return false;
        }
    }
    news
}

/// Opens the app's page in Store, or the list of apps for several.
fn open(failures: &[Failure]) {
    let page = match failures {
        [failure] => format!("detail={}", failure.app),
        _ => "library".to_owned(),
    };
    let mut command = crate::app_scope::prefix(STORE);
    command.extend(["/usr/bin/enzim-store".to_owned(), page]);
    let Some((program, words)) = command.split_first() else {
        return;
    };
    let started = tokio::process::Command::new(program)
        .args(words)
        .envs(crate::i18n::application_environment())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match started {
        Ok(mut child) => {
            tokio::spawn(async move { child.wait().await });
        }
        Err(error) => eprintln!("Store did not open: {error}"),
    }
}

/// Keeps the bar's entry in step with the updater's lists. It never yields.
pub fn subscription() -> iced::Subscription<()> {
    iced::Subscription::run(|| {
        iced::stream::channel(1, |_: iced::futures::channel::mpsc::Sender<()>| follow())
    })
}

async fn follow() {
    let Some(told) = state().map(|state| state.join("enzimos/app-update-failures")) else {
        return;
    };
    let (retry, mut retries) = tokio::sync::mpsc::unbounded_channel::<()>();
    let mut publisher = None;
    let mut shown = None;
    loop {
        // Armed before reading, so a change in between is not missed.
        let mut watches = FuturesUnordered::new();
        for folder in folders() {
            if let Some(fd) = folder.ancestors().find_map(|dir| watch_entries(dir).ok()) {
                watches.push(async move { wake(&fd).await });
            }
        }
        let lists: String = folders().iter().map(|dir| read(&dir.join(LIST))).collect();
        let failures = parse(&lists);
        let news = untold(&told, &failures);
        if let Some((job, label, known)) = shown.take() {
            if !news && !failures.is_empty() {
                shown = Some((job, label, known));
            } else {
                withdraw(publisher.as_ref(), label);
            }
        }
        if news {
            if publisher.is_none() {
                publisher = Publisher::new(STORE).ok();
            }
            let status = status(&failures);
            let label = status.label.clone();
            if let Some(job) = publisher.as_ref().and_then(|publisher| {
                publisher
                    .start_with_visibility(status, Visibility::Always)
                    .ok()
            }) {
                let _ = job.set_symbol(Some("arrow-down-to-line"));
                let retry = retry.clone();
                job.on_request(move |request| {
                    if request == Request::Retry {
                        let _ = retry.send(());
                    }
                });
                let _ = job.set_retryable(true);
                let _ = job.finish(Outcome::Failed);
                shown = Some((job, label, failures));
            }
        }
        tokio::select! {
            Some(_) = watches.next() => {}
            Some(()) = retries.recv() => {
                if let Some((_job, label, failures)) = shown.take() {
                    withdraw(publisher.as_ref(), label);
                    open(&failures);
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Tells the bar that the failure with this label is over.
fn withdraw(publisher: Option<&Publisher>, label: String) {
    if let Some(job) = publisher.and_then(|p| p.start(Status::running(label)).ok()) {
        let _ = job.finish(Outcome::Cancelled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_that_failed_twice_is_told_of_once() {
        let list = "org.example.One 1 out-of-space\norg.example.Two 2 timed-out\n\
                    org.example.Three 5 repository-unreachable\nbroken\n";
        let failures = parse(list);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].app, "org.example.Two");
        let folder = tempfile::tempdir().unwrap();
        let told = folder.path().join("state/told");
        assert!(untold(&told, &failures));
        assert!(!untold(&told, &failures));
        // It worked in between.
        assert!(!untold(&told, &[]));
        assert!(untold(&told, &failures));
    }
}
