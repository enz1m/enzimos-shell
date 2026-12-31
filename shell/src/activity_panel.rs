//! What the bar's activity item and its panel show, apart from drawing them:
//! which jobs, in what order, with which actions, and how tall the panel is.
//!
//! Failures stay until the user dismisses them, even after the service lets
//! them go. Requests the user sent are remembered until the publisher answers
//! with a new state, so a button cannot be pressed twice for one request.

use crate::activity::{Job, Outcome, Reply, Request, Snapshot, State, Unit};
use crate::{i18n::tr, local_ai::download::Reading, tr};
use std::collections::HashSet;

/// The most failures kept after the service dropped them.
const MAX_KEPT: usize = 8;
/// Step jobs with more stages than this draw a plain bar instead of blocks.
pub const MAX_STEP_BLOCKS: u64 = 12;

/// An action button's state for one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The publisher does not offer it.
    Unavailable,
    /// Offered and not yet asked for.
    Offered,
    /// Asked for; waiting for the publisher.
    Pending,
}

/// How a row's job stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Row<'a> {
    pub job: &'a Job,
    pub phase: Phase,
    pub cancel: Action,
    pub retry: Action,
    /// Failures stay until dismissed.
    pub dismiss: bool,
}

/// How far a job has come, for the meter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Meter {
    Fraction(f32),
    /// Finished stages and their total; the next one is in progress.
    Steps {
        done: u64,
        total: u64,
    },
    Indeterminate,
}

/// The short figure beside the bar meter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figure {
    Percent(u8),
    /// The stage in progress, counted from one, and the total.
    Step {
        current: u64,
        total: u64,
    },
}

/// Shell-side state the service does not keep.
#[derive(Clone, Debug, Default)]
pub struct Tray {
    /// The service generation the live ids below belong to.
    generation: String,
    /// Failures the service no longer lists, under `generation/id` keys.
    kept: Vec<Job>,
    /// Dismissed rows, as `generation/id` keys, so a restarted service's ids stay unaffected.
    dismissed: HashSet<String>,
    cancelling: HashSet<String>,
    retrying: HashSet<String>,
}

impl Tray {
    /// A live job's key across service generations; a kept failure's id already is one.
    fn key(&self, id: &str) -> String {
        format!("{}/{id}", self.generation)
    }

    /// Follows the service from `previous` to `next`: keeps failures it dropped,
    /// drops kept copies of jobs it lists again and forgets requests the
    /// publisher has answered with a new state.
    pub fn sync(&mut self, previous: Option<&Snapshot>, next: &Snapshot) {
        if let Some(previous) = previous {
            let same = previous.generation == next.generation;
            let dropped = previous
                .jobs
                .iter()
                .filter(|job| !same || !next.jobs.iter().any(|live| live.id == job.id));
            self.keep(dropped, &previous.generation);
            if same {
                self.take_back(previous, next);
            }
        }
        if self.generation != next.generation {
            // Requests and ids of another service run mean nothing here.
            self.cancelling.clear();
            self.retrying.clear();
            self.generation.clone_from(&next.generation);
        }
        // After a reconnect to the same service its live rows replace their kept copies.
        let live: HashSet<String> = next.jobs.iter().map(|job| self.key(&job.id)).collect();
        self.kept.retain(|job| !live.contains(&job.id));
        self.cancelling.retain(|id| {
            next.jobs
                .iter()
                .any(|job| job.id == *id && job.outcome.is_none())
        });
        self.retrying.retain(|id| {
            next.jobs
                .iter()
                .any(|job| job.id == *id && job.outcome == Some(Outcome::Failed))
        });
        let kept = &self.kept;
        self.dismissed
            .retain(|key| live.contains(key) || kept.iter().any(|job| job.id == *key));
    }

    /// A publisher takes a failure back with a cancelled job of the same label.
    fn take_back(&mut self, previous: &Snapshot, next: &Snapshot) {
        for taken in next.jobs.iter().filter(|job| {
            job.outcome == Some(Outcome::Cancelled)
                && !previous
                    .jobs
                    .iter()
                    .any(|known| known.id == job.id && known.outcome == job.outcome)
        }) {
            let same = |job: &Job| {
                job.outcome == Some(Outcome::Failed)
                    && job.peer_pid == taken.peer_pid
                    && job.app_id == taken.app_id
                    && job.work.label == taken.work.label
            };
            self.kept.retain(|job| !same(job));
            for job in previous.jobs.iter().filter(|job| same(job)) {
                self.dismissed.insert(self.key(&job.id));
            }
        }
    }

    /// The service went away: its failures stay, its requests are void.
    pub fn cleared(&mut self, previous: Option<&Snapshot>) {
        if let Some(previous) = previous {
            self.keep(previous.jobs.iter(), &previous.generation);
        }
        self.cancelling.clear();
        self.retrying.clear();
    }

    fn keep<'a>(&mut self, jobs: impl Iterator<Item = &'a Job>, generation: &str) {
        for job in jobs {
            let id = format!("{generation}/{}", job.id);
            // A failure withdrawn for a retry is replaced by the new attempt.
            let retried = generation == self.generation && self.retrying.contains(&job.id);
            if job.outcome != Some(Outcome::Failed) || self.dismissed.contains(&id) || retried {
                continue;
            }
            if self.kept.iter().any(|kept| kept.id == id) {
                continue;
            }
            let mut kept = job.clone();
            kept.id = id;
            kept.work.retryable = false;
            kept.work.cancellable = false;
            self.kept.push(kept);
        }
        if self.kept.len() > MAX_KEPT {
            let excess = self.kept.len() - MAX_KEPT;
            self.kept.drain(..excess);
        }
    }

    /// The rows to show: failures first, then running work, then completions.
    /// `visible` is the service's work after the reveal gate and focus filter.
    #[must_use]
    pub fn rows<'a>(&'a self, visible: &[&'a Job]) -> Vec<Row<'a>> {
        let mut rows: Vec<Row<'a>> = visible
            .iter()
            .copied()
            .filter(|job| !self.dismissed.contains(&self.key(&job.id)))
            .chain(self.kept.iter())
            .filter(|job| job.outcome != Some(Outcome::Cancelled))
            .map(|job| self.row(job))
            .collect();
        rows.sort_by_key(|row| match row.phase {
            Phase::Failed => 0,
            Phase::Running => 1,
            Phase::Done => 2,
        });
        rows
    }

    fn row<'a>(&self, job: &'a Job) -> Row<'a> {
        let phase = match job.outcome {
            None => Phase::Running,
            Some(Outcome::Failed) => Phase::Failed,
            Some(_) => Phase::Done,
        };
        let state = |offered: bool, asked: &HashSet<String>| {
            if !offered {
                Action::Unavailable
            } else if asked.contains(&job.id) {
                Action::Pending
            } else {
                Action::Offered
            }
        };
        Row {
            job,
            phase,
            cancel: state(
                phase == Phase::Running && job.work.cancellable,
                &self.cancelling,
            ),
            retry: state(phase == Phase::Failed && job.work.retryable, &self.retrying),
            dismiss: phase == Phase::Failed,
        }
    }

    /// Records a request before it is sent; false when it is already pending.
    pub fn ask(&mut self, request: Request, id: &str) -> bool {
        match request {
            Request::Cancel => self.cancelling.insert(id.to_owned()),
            Request::Retry => self.retrying.insert(id.to_owned()),
        }
    }

    /// A refused request can be asked again.
    pub fn answered(&mut self, reply: &Reply) {
        if reply.error.is_some() {
            self.forget(reply.request, &reply.id);
        }
    }

    /// Forgets a request that could not be sent.
    pub fn forget(&mut self, request: Request, id: &str) {
        match request {
            Request::Cancel => self.cancelling.remove(id),
            Request::Retry => self.retrying.remove(id),
        };
    }

    /// Dismisses a row by the id it shows: a live job's or a kept failure's.
    pub fn dismiss(&mut self, id: &str) {
        let before = self.kept.len();
        self.kept.retain(|job| job.id != id);
        if self.kept.len() == before {
            self.dismissed.insert(self.key(id));
        }
    }

    /// Drops failures a later success settled. `symbol` tells system updates and
    /// backups apart; only the Shell publishes those for Settings.
    pub fn settled(&mut self, symbol: &str, snapshot: Option<&Snapshot>) {
        let failed = |job: &Job| {
            job.peer_pid == std::process::id()
                && job.app_id == "dev.enzim.Settings"
                && job.work.symbol.as_deref() == Some(symbol)
                && job.outcome == Some(Outcome::Failed)
        };
        self.kept.retain(|job| !failed(job));
        if let Some(snapshot) = snapshot {
            for job in &snapshot.jobs {
                if failed(job) {
                    self.dismiss(&job.id);
                }
            }
        }
    }

    /// Whether a failed model download is shown.
    pub fn failed_download(&self, snapshot: &Snapshot) -> bool {
        self.kept.iter().any(failed_download)
            || snapshot
                .jobs
                .iter()
                .any(|job| failed_download(job) && !self.dismissed.contains(&self.key(&job.id)))
    }

    /// Drops the failures of model downloads that were started again since:
    /// each model keeps only its newest `readings`, so a failure counts while
    /// one of them still names the worker that failed.
    pub fn downloads_settled(&mut self, snapshot: &Snapshot, readings: &[Reading]) {
        let settled = |job: &Job| {
            failed_download(job)
                && !readings
                    .iter()
                    .any(|reading| reading.worker == job.peer_pid && reading.stopped())
        };
        self.kept.retain(|job| !settled(job));
        for job in snapshot.jobs.iter().filter(|job| settled(job)) {
            self.dismiss(&job.id);
        }
    }

    /// Dismisses every finished row among `visible` and the kept failures.
    pub fn clear(&mut self, visible: &[&Job]) {
        let finished: Vec<String> = self
            .rows(visible)
            .iter()
            .filter(|row| row.phase != Phase::Running)
            .map(|row| row.job.id.clone())
            .collect();
        for id in finished {
            self.dismiss(&id);
        }
    }

    /// Dismisses every failure among `visible` and the kept ones, except those
    /// that wait for a retry: the user has seen them.
    pub fn seen(&mut self, visible: &[&Job]) {
        let failed: Vec<String> = self
            .rows(visible)
            .iter()
            .filter(|row| row.phase == Phase::Failed && row.retry != Action::Pending)
            .map(|row| row.job.id.clone())
            .collect();
        for id in failed {
            self.dismiss(&id);
        }
    }

    /// Whether any kept failure remains, so the bar item stays even without service work.
    #[must_use]
    pub fn has_kept(&self) -> bool {
        !self.kept.is_empty()
    }
}

fn failed_download(job: &Job) -> bool {
    job.app_id == "dev.enzim.Settings"
        && job.outcome == Some(Outcome::Failed)
        && job.work.label == tr("shell-model-download-failed")
}

/// Whether the job's label already says that it failed. Store and Settings name
/// what did not happen and give the reason as the detail.
#[must_use]
pub fn names_failure(job: &Job) -> bool {
    matches!(
        job.app_id.as_str(),
        "dev.enzim.Store" | "dev.enzim.Settings"
    ) && !job.work.detail.is_empty()
}

/// Why a job failed, or where to look when its publisher does not say.
#[must_use]
pub fn failure_reason(job: &Job) -> String {
    if !job.work.detail.is_empty() {
        return job.work.detail.clone();
    }
    match crate::search::catalogue::app_identity(&job.app_id).0 {
        Some(app) => tr!("shell-failed-see-app", "app" => app),
        None => tr("shell-live-failed-generic").into(),
    }
}

/// What several failures of one app are called together. The Store marks what
/// it did by the symbol.
#[must_use]
pub fn failed_together(job: &Job, count: usize) -> String {
    match (job.app_id.as_str(), job.work.symbol.as_deref()) {
        ("dev.enzim.Store", Some("arrow-down-to-line")) => {
            tr!("shell-apps-not-updated", "count" => count)
        }
        ("dev.enzim.Store", Some("download")) => tr!("shell-apps-not-installed", "count" => count),
        ("dev.enzim.Store", Some("trash-2")) => tr!("shell-apps-not-removed", "count" => count),
        _ => tr!("shell-tasks-not-finished", "count" => count),
    }
}

/// How many lines a failure's reason takes, two at most.
#[must_use]
pub fn reason_lines(reason: &str) -> u16 {
    // Letters of the East Asian scripts are twice as wide.
    let wide = |c: char| usize::from(('\u{1100}'..'\u{fff0}').contains(&c)) + 1;
    1 + u16::from(reason.chars().map(wide).sum::<usize>() > REASON_LINE)
}

/// The meter for one job: step blocks for short staged work, a fraction for
/// measured work, otherwise indeterminate.
#[must_use]
pub fn meter(job: &Job) -> Meter {
    match job.work.progress {
        Some(p) if p.unit == Unit::Steps && (2..=MAX_STEP_BLOCKS).contains(&p.total) => {
            Meter::Steps {
                done: p.done.min(p.total),
                total: p.total,
            }
        }
        Some(p) => Meter::Fraction((p.done as f64 / p.total as f64).clamp(0.0, 1.0) as f32),
        None => Meter::Indeterminate,
    }
}

/// The figure beside the meter: the stage in progress for step blocks, else a percentage.
#[must_use]
pub fn figure(job: &Job) -> Option<Figure> {
    if job.outcome.is_some() {
        return None;
    }
    match meter(job) {
        Meter::Steps { done, total } => Some(Figure::Step {
            current: (done + 1).min(total),
            total,
        }),
        Meter::Fraction(fraction) => Some(Figure::Percent((fraction * 100.0).floor() as u8)),
        Meter::Indeterminate => None,
    }
}

/// Sizes the panel's layout uses, in logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    /// Line box of the body text.
    pub body: f32,
    /// Line box of the secondary text.
    pub small: f32,
    /// Height of a small button.
    pub button: f32,
    /// Panel inset on each side.
    pub inset: f32,
    /// Gap between the header and the group.
    pub gap: f32,
}

/// Letters of a failure's reason that fit in one line of the panel.
const REASON_LINE: usize = 42;
/// Row inner padding, top and bottom.
pub const ROW_PADDING: f32 = 12.0;
/// Space between a row's lines.
pub const LINE_GAP: f32 = 2.0;
/// Space above a running row's meter and above a failure's buttons.
pub const METER_GAP: f32 = 10.0;
pub const METER_HEIGHT: f32 = 4.0;
/// Space between the meter and the line below it.
pub const FOOT_GAP: f32 = 8.0;
/// Height of the header row.
pub const HEADER: f32 = 24.0;
/// The panel never grows past this; more rows scroll.
pub const MAX_PANEL_HEIGHT: f32 = 560.0;

/// Whether a running row has a line under its meter: time left, paused, or Cancel.
/// Without any of them the row ends at its meter instead of an empty line.
#[must_use]
pub fn has_foot(row: &Row<'_>) -> bool {
    row.phase == Phase::Running
        && (row.cancel != Action::Unavailable
            || row.job.work.eta_ms.is_some()
            || row.job.work.state == State::Paused)
}

/// One row's height; it matches the layout in the Shell's panel view.
#[must_use]
pub fn row_height(row: &Row<'_>, m: Metrics) -> f32 {
    let detail = !row.job.work.detail.is_empty();
    // Lines: title, optional detail, then the phase's own parts.
    let mut lines = vec![m.body];
    if row.phase == Phase::Failed {
        lines.push(f32::from(reason_lines(&failure_reason(row.job))) * m.small);
    } else if detail {
        lines.push(m.small);
    }
    match row.phase {
        Phase::Running => {
            lines.extend([METER_GAP, METER_HEIGHT]);
            if has_foot(row) {
                lines.extend([FOOT_GAP, m.button]);
            }
        }
        Phase::Failed => {
            lines.extend([METER_GAP, m.button]);
        }
        Phase::Done => {}
    }
    let gaps = (lines.len() - 1) as f32 * LINE_GAP;
    ROW_PADDING * 2.0 + lines.iter().sum::<f32>() + gaps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{Progress, Visibility, Work};
    use std::time::Instant;

    fn job(id: &str, outcome: Option<Outcome>) -> Job {
        Job {
            id: id.into(),
            app_id: "dev.enzim.Settings".into(),
            peer_pid: 7,
            work: Work {
                visibility: Visibility::Always,
                job: id.into(),
                label: "Downloading AI model".into(),
                detail: "Llama 3.2 3B".into(),
                state: State::Running,
                progress: Some(Progress {
                    done: 42,
                    total: 100,
                    unit: Unit::Bytes,
                }),
                eta_ms: Some(240_000),
                window_token: None,
                cancellable: true,
                retryable: true,
                symbol: Some("download".into()),
            },
            outcome,
            age_ms: 0,
        }
    }

    fn snapshot(generation: &str, jobs: Vec<Job>) -> Snapshot {
        Snapshot {
            generation: generation.into(),
            revision: 1,
            jobs,
            received: Instant::now(),
        }
    }

    #[test]
    fn a_repeated_model_download_replaces_its_failure() {
        use crate::local_ai::download::Phase;
        let reading = |model: &str, worker, phase| Reading {
            model: model.into(),
            phase,
            worker,
            start: 1,
            members: Vec::new(),
        };
        let failed = || Phase::Failed("busy".into());
        let mut download = job("1:a", Some(Outcome::Failed));
        download.work.label = tr("shell-model-download-failed").into();
        let mut other = job("1:b", Some(Outcome::Failed));
        other.work.label = "Another failure".into();
        let failures = snapshot("g1", vec![download, other]);
        let gone = snapshot("g1", vec![]);
        let mut tray = Tray::default();
        tray.sync(None, &failures);
        tray.sync(Some(&failures), &gone);
        let first = [
            reading("recommended", 7, failed()),
            reading("ocr", 7, failed()),
        ];
        tray.downloads_settled(&gone, &first);
        assert_eq!(tray.rows(&[]).len(), 2);
        let again = [
            reading("recommended", 9, Phase::Installed),
            reading("ocr", 9, Phase::Installed),
        ];
        tray.downloads_settled(&gone, &again);
        let left: Vec<_> = tray
            .rows(&[])
            .iter()
            .map(|row| row.job.id.clone())
            .collect();
        assert_eq!(left, ["g1/1:b"]);
    }

    #[test]
    fn update_retry_clears_live_and_retained_update_failures_only() {
        let mut tray = Tray::default();
        let mut update = job("1:a", Some(Outcome::Failed));
        update.peer_pid = std::process::id();
        update.work.symbol = Some("refresh-cw".into());
        let mut other = update.clone();
        other.work.symbol = Some("archive".into());
        other.id = "1:b".into();
        let previous = snapshot("g1", vec![update.clone(), other]);
        tray.sync(None, &previous);
        update.id = "1:c".into();
        let current = snapshot("g1", vec![update]);
        tray.sync(Some(&previous), &current);
        tray.settled("refresh-cw", Some(&current));
        assert_eq!(tray.rows(&[&current.jobs[0]]).len(), 1);
        tray.sync(Some(&current), &snapshot("g1", vec![]));
        assert_eq!(tray.rows(&[])[0].job.id, "g1/1:b");
    }

    #[test]
    fn failures_outlive_the_service_until_dismissed() {
        let mut tray = Tray::default();
        let failed = snapshot("g1", vec![job("1:a", Some(Outcome::Failed))]);
        tray.sync(None, &failed);
        let empty = snapshot("g1", vec![]);
        tray.sync(Some(&failed), &empty);
        let rows = tray.rows(&[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].phase, Phase::Failed);
        // The service no longer has it, so nothing can retry it.
        assert_eq!(rows[0].retry, Action::Unavailable);
        assert!(rows[0].dismiss && tray.has_kept());
        let id = rows[0].job.id.clone();
        tray.dismiss(&id);
        assert!(tray.rows(&[]).is_empty() && !tray.has_kept());
        // A dismissed live failure is not kept when the service drops it.
        let again = snapshot("g1", vec![job("1:b", Some(Outcome::Failed))]);
        tray.sync(Some(&empty), &again);
        tray.dismiss("1:b");
        tray.sync(Some(&again), &empty);
        assert!(tray.rows(&[]).is_empty());
    }

    #[test]
    fn a_failure_leaves_once_seen_or_taken_back_by_its_publisher() {
        let mut tray = Tray::default();
        let store = |id, label: &str, outcome| {
            let mut job = job(id, outcome);
            job.app_id = "dev.enzim.Store".into();
            job.work.label = label.into();
            job.work.retryable = false;
            job
        };
        let failed = snapshot(
            "g1",
            vec![
                store("1:a", "Maps not removed", Some(Outcome::Failed)),
                store("1:b", "Mail not removed", Some(Outcome::Failed)),
            ],
        );
        tray.sync(None, &failed);
        let gone = snapshot("g1", vec![store("1:c", "Update", None)]);
        tray.sync(Some(&failed), &gone);
        assert_eq!(tray.rows(&[]).len(), 2);
        // Its publisher takes one back, and the same fails again at once.
        let again = snapshot(
            "g1",
            vec![
                store("1:d", "Maps not removed", Some(Outcome::Cancelled)),
                store("1:e", "Maps not removed", Some(Outcome::Failed)),
            ],
        );
        tray.sync(Some(&gone), &again);
        tray.sync(Some(&again), &snapshot("g1", vec![]));
        let left: Vec<_> = tray
            .rows(&[])
            .iter()
            .map(|row| row.job.id.clone())
            .collect();
        assert_eq!(left, ["g1/1:b", "g1/1:e"]);
        tray.clear(&[]);

        let failed = snapshot(
            "g1",
            vec![
                job("1:c", Some(Outcome::Failed)),
                job("1:d", Some(Outcome::Failed)),
            ],
        );
        let jobs: Vec<&Job> = failed.jobs.iter().collect();
        tray.sync(None, &failed);
        assert!(tray.ask(Request::Retry, "1:d"));
        tray.seen(&jobs);
        let left: Vec<_> = tray
            .rows(&jobs)
            .iter()
            .map(|row| row.job.id.clone())
            .collect();
        assert_eq!(left, ["1:d"]);
    }

    #[test]
    fn a_reconnect_to_the_same_service_shows_a_live_failure_once() {
        let mut tray = Tray::default();
        let failed = snapshot("g1", vec![job("1:a", Some(Outcome::Failed))]);
        tray.sync(None, &failed);
        // The subscription drops; the failure is kept meanwhile.
        tray.cleared(Some(&failed));
        assert_eq!(tray.rows(&[]).len(), 1);
        // The same service is back and still offers the retry.
        let back = snapshot("g1", vec![job("1:a", Some(Outcome::Failed))]);
        tray.sync(None, &back);
        let rows = tray.rows(&[&back.jobs[0]]);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].job.id.as_str(), rows[0].retry),
            ("1:a", Action::Offered)
        );
        // Dismissing it leaves nothing behind.
        tray.dismiss("1:a");
        assert!(tray.rows(&[&back.jobs[0]]).is_empty() && !tray.has_kept());
    }

    #[test]
    fn a_dismissal_never_hides_a_restarted_services_job() {
        let mut tray = Tray::default();
        let old = snapshot("g1", vec![job("1:a", Some(Outcome::Succeeded))]);
        tray.sync(None, &old);
        tray.dismiss("1:a");
        assert!(tray.rows(&[&old.jobs[0]]).is_empty());
        tray.cleared(Some(&old));
        // A new service run hands out the same id to unrelated work.
        let new = snapshot("g2", vec![job("1:a", None)]);
        tray.sync(None, &new);
        let rows = tray.rows(&[&new.jobs[0]]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].phase, Phase::Running);
    }

    #[test]
    fn requests_stay_pending_until_the_publisher_answers() {
        let mut tray = Tray::default();
        let running = snapshot("g1", vec![job("1:a", None)]);
        tray.sync(None, &running);
        assert_eq!(tray.rows(&[&running.jobs[0]])[0].cancel, Action::Offered);
        assert!(tray.ask(Request::Cancel, "1:a"));
        assert!(
            !tray.ask(Request::Cancel, "1:a"),
            "a second press asks nothing"
        );
        assert_eq!(tray.rows(&[&running.jobs[0]])[0].cancel, Action::Pending);
        // Delivered is not done: still pending while the job runs.
        tray.answered(&Reply {
            request: Request::Cancel,
            id: "1:a".into(),
            error: None,
        });
        tray.sync(Some(&running), &running);
        assert_eq!(tray.rows(&[&running.jobs[0]])[0].cancel, Action::Pending);
        // A refusal makes it available again.
        tray.answered(&Reply {
            request: Request::Cancel,
            id: "1:a".into(),
            error: Some("finished_job".into()),
        });
        assert_eq!(tray.rows(&[&running.jobs[0]])[0].cancel, Action::Offered);
        // The publisher's own outcome ends the request; a cancellation leaves no row.
        tray.ask(Request::Cancel, "1:a");
        let cancelled = snapshot("g1", vec![job("1:a", Some(Outcome::Cancelled))]);
        tray.sync(Some(&running), &cancelled);
        assert!(tray.rows(&[&cancelled.jobs[0]]).is_empty());
        assert!(tray.cancelling.is_empty());
    }
}
