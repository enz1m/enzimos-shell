//! What the bar's activity item and its panel show, apart from drawing them:
//! which jobs, in what order, with which actions, and how tall the panel is.
//!
//! Failures stay until the user dismisses them, even after the service lets
//! them go. Requests the user sent are remembered until the publisher answers
//! with a new state, so a button cannot be pressed twice for one request.

use crate::activity::{Job, Outcome, Reply, Request, Snapshot, State, Unit};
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

/// What the bar item shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Bar<'a> {
    Running {
        lead: &'a Job,
        /// One track per running job, at most three.
        tracks: Vec<Meter>,
        count: usize,
    },
    Done(&'a Job),
    Failed(&'a Job),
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

    /// Whether any kept failure remains, so the bar item stays even without service work.
    #[must_use]
    pub fn has_kept(&self) -> bool {
        !self.kept.is_empty()
    }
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

/// What the bar item shows for `rows`: a failure first, then running work.
#[must_use]
pub fn bar<'a>(rows: &[Row<'a>]) -> Option<Bar<'a>> {
    if let Some(row) = rows.iter().find(|row| row.phase == Phase::Failed) {
        return Some(Bar::Failed(row.job));
    }
    let running: Vec<&Row<'a>> = rows
        .iter()
        .filter(|row| row.phase == Phase::Running)
        .collect();
    if let Some(lead) = running.first() {
        return Some(Bar::Running {
            lead: lead.job,
            tracks: running.iter().take(3).map(|row| meter(row.job)).collect(),
            count: running.len(),
        });
    }
    rows.iter()
        .find(|row| row.phase == Phase::Done)
        .map(|row| Bar::Done(row.job))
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
    if detail {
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

/// The panel's height: it hugs its rows up to [`MAX_PANEL_HEIGHT`].
#[must_use]
pub fn panel_height(rows: &[Row<'_>], m: Metrics) -> f32 {
    let content = if rows.is_empty() {
        m.body
    } else {
        rows.iter().map(|row| row_height(row, m)).sum::<f32>() + (rows.len() - 1) as f32
    };
    (m.inset * 2.0 + HEADER + m.gap + content)
        .min(MAX_PANEL_HEIGHT)
        .ceil()
}

/// Whether the running lead's figure counts down, so the panel needs a clock.
#[must_use]
pub fn counting(rows: &[Row<'_>]) -> bool {
    rows.iter().any(|row| {
        row.phase == Phase::Running
            && row.job.work.state == State::Running
            && row.job.work.eta_ms.is_some()
    })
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

    fn metrics() -> Metrics {
        Metrics {
            body: 18.0,
            small: 16.0,
            button: 22.0,
            inset: 16.0,
            gap: 12.0,
        }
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
    fn a_new_service_generation_keeps_failures_under_their_own_ids() {
        let mut tray = Tray::default();
        let old = snapshot("g1", vec![job("1:a", Some(Outcome::Failed))]);
        let new = snapshot("g2", vec![job("1:a", None)]);
        tray.sync(Some(&old), &new);
        let rows = tray.rows(&[&new.jobs[0]]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].job.id, "g1/1:a");
        assert_eq!(rows[1].job.id, "1:a");
        tray.cleared(Some(&new));
        assert_eq!(tray.rows(&[]).len(), 1);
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

    #[test]
    fn a_retried_failure_is_not_kept() {
        let mut tray = Tray::default();
        let failed = snapshot("g1", vec![job("1:a", Some(Outcome::Failed))]);
        tray.sync(None, &failed);
        assert!(tray.ask(Request::Retry, "1:a"));
        assert_eq!(tray.rows(&[&failed.jobs[0]])[0].retry, Action::Pending);
        // The publisher withdraws the failure and starts a new attempt.
        let next = snapshot("g1", vec![job("1:b", None)]);
        tray.sync(Some(&failed), &next);
        let rows = tray.rows(&[&next.jobs[0]]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].phase, Phase::Running);
        assert!(!tray.has_kept());
    }

    #[test]
    fn a_row_with_nothing_to_say_under_its_meter_ends_there() {
        let tray = Tray::default();
        let m = metrics();
        let mut setup = job("1:a", None);
        setup.work.cancellable = false;
        setup.work.eta_ms = None;
        setup.work.detail.clear();
        let rows = tray.rows(&[&setup]);
        assert!(!has_foot(&rows[0]));
        // 12 + 18 + 2 + 10 + 2 + 4 + 12
        assert_eq!(row_height(&rows[0], m), 60.0);
        setup.work.state = State::Paused;
        assert!(has_foot(&tray.rows(&[&setup])[0]));
    }

    #[test]
    fn actions_follow_the_publishers_offer() {
        let tray = Tray::default();
        let mut plain = job("1:a", None);
        plain.work.cancellable = false;
        let mut failed = job("1:b", Some(Outcome::Failed));
        failed.work.retryable = false;
        let done = job("1:c", Some(Outcome::Succeeded));
        let retryable = job("1:d", Some(Outcome::Failed));
        let rows = tray.rows(&[&done, &plain, &failed, &retryable]);
        let phases: Vec<_> = rows
            .iter()
            .map(|row| (row.job.id.as_str(), row.phase))
            .collect();
        assert_eq!(
            phases,
            [
                ("1:b", Phase::Failed),
                ("1:d", Phase::Failed),
                ("1:a", Phase::Running),
                ("1:c", Phase::Done)
            ]
        );
        assert_eq!(rows[0].retry, Action::Unavailable);
        assert_eq!(rows[1].retry, Action::Offered);
        assert_eq!(rows[2].cancel, Action::Unavailable);
        assert!(!rows[3].dismiss && rows[3].cancel == Action::Unavailable);
    }

    #[test]
    fn clear_dismisses_finished_rows_only() {
        let mut tray = Tray::default();
        let jobs = [
            job("1:a", None),
            job("1:b", Some(Outcome::Failed)),
            job("1:c", Some(Outcome::Succeeded)),
        ];
        let refs: Vec<&Job> = jobs.iter().collect();
        assert_eq!(tray.rows(&refs).len(), 3);
        tray.clear(&refs);
        let left = tray.rows(&refs);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].job.id, "1:a");
    }

    #[test]
    fn meters_and_figures() {
        let mut steps = job("1:a", None);
        steps.work.progress = Some(Progress {
            done: 2,
            total: 7,
            unit: Unit::Steps,
        });
        assert_eq!(meter(&steps), Meter::Steps { done: 2, total: 7 });
        assert_eq!(
            figure(&steps),
            Some(Figure::Step {
                current: 3,
                total: 7
            })
        );
        // Dock progress arrives as a thousand steps: a plain bar, not blocks.
        steps.work.progress = Some(Progress {
            done: 420,
            total: 1000,
            unit: Unit::Steps,
        });
        assert_eq!(figure(&steps), Some(Figure::Percent(42)));
        let mut unknown = job("1:b", None);
        unknown.work.progress = None;
        assert_eq!(meter(&unknown), Meter::Indeterminate);
        assert_eq!(figure(&unknown), None);
        assert_eq!(figure(&job("1:c", Some(Outcome::Succeeded))), None);
    }

    #[test]
    fn the_bar_shows_a_failure_first_then_running_work() {
        let tray = Tray::default();
        let a = job("1:a", None);
        let b = job("1:b", None);
        let mut c = job("1:c", None);
        c.work.progress = None;
        let d = job("1:d", None);
        let rows = tray.rows(&[&a, &b, &c, &d]);
        match bar(&rows) {
            Some(Bar::Running {
                lead,
                tracks,
                count,
            }) => {
                assert_eq!(lead.id, "1:a");
                assert_eq!(count, 4);
                assert_eq!(tracks.len(), 3);
                assert_eq!(tracks[2], Meter::Indeterminate);
            }
            other => panic!("{other:?}"),
        }
        let failed = job("1:e", Some(Outcome::Failed));
        let rows = tray.rows(&[&a, &failed]);
        assert!(matches!(bar(&rows), Some(Bar::Failed(job)) if job.id == "1:e"));
        let done = job("1:f", Some(Outcome::Succeeded));
        assert!(matches!(bar(&tray.rows(&[&done])), Some(Bar::Done(_))));
        assert_eq!(bar(&[]), None);
    }

    #[test]
    fn the_panel_hugs_its_rows() {
        let tray = Tray::default();
        let m = metrics();
        let running = job("1:a", None);
        let one = tray.rows(&[&running]);
        // 12 + 18 + 2 + 16 + 2 + 10 + 2 + 4 + 2 + 8 + 2 + 22 + 12
        assert_eq!(row_height(&one[0], m), 112.0);
        assert_eq!(panel_height(&one, m), 16.0 * 2.0 + 24.0 + 12.0 + 112.0);
        let failed = job("1:b", Some(Outcome::Failed));
        let mut done = job("1:c", Some(Outcome::Succeeded));
        done.work.detail.clear();
        let three = tray.rows(&[&running, &failed, &done]);
        let heights: Vec<f32> = three.iter().map(|row| row_height(row, m)).collect();
        assert_eq!(heights, [96.0, 112.0, 42.0]);
        assert_eq!(panel_height(&three, m), 32.0 + 36.0 + 250.0 + 2.0);
        let many: Vec<Job> = (0..12).map(|i| job(&format!("1:{i}"), None)).collect();
        let refs: Vec<&Job> = many.iter().collect();
        assert_eq!(panel_height(&tray.rows(&refs), m), MAX_PANEL_HEIGHT);
    }
}
