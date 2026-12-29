#[path = "backups_view.rs"]
mod view;

use super::*;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::server_link;
use enzimos_shell::tr;
mod setup;
mod share;
use enzimos_shell::system_settings::backups::{
    BackupPreset, BackupRetention, Cleanup, CleanupState, Place, Point, RestorePlan,
    RestoreProgress, Restored, Retention, Snapshot, SnapshotKind, restore_id,
};
use enzimos_shell::system_settings::{
    Backed, LongJob,
    enzimos::{Lists, Safety},
};
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use enzui_widgets::text_field::enz_text_field;
use enzui_widgets::toolbar_icon::enz_toolbar_icon;
use enzui_widgets::view_switcher::{SwitcherPage, enz_view_switcher};
use iced::widget::row;

const SHORT_LIST: usize = 6;
/// Snapshots shown before "Show all": the newest few say enough.
const SHORT_SNAPSHOTS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings_app) struct Earlier {
    server: String,
    device: String,
    repository: server_link::Repository,
}

async fn available_earlier() -> Result<Vec<Earlier>, String> {
    let mut result = Vec::new();
    for server in server_link::list().await.map_err(|e| e.message())? {
        if server.removed || !server.backups_ready || !server_link::has(&server.features, "backups")
        {
            continue;
        }
        for repository in server.backups {
            if !repository.own && repository.used_bytes > 0 && repository.id != server.device_id {
                result.push(Earlier {
                    server: server.id.clone(),
                    device: server.device_id.clone(),
                    repository,
                });
            }
        }
    }
    Ok(result)
}

#[derive(Default)]
pub(super) struct Backups {
    earlier: Vec<Earlier>,
    opening: bool,
    opened: Option<(Earlier, String, Vec<Point>)>,
    earlier_error: Option<String>,
    system_tab: bool,
    all_snapshots: bool,
    all_points: bool,
    restore: Option<RestoreForm>,
    working: Option<String>,
    outcome: Option<Outcome>,
    retention: Option<RetentionForm>,
    cleanup_details: bool,
    asking: bool,
    /// The card that says how it went.
    outcome_on: &'static str,
    recovery_busy: bool,
    recovery_delivery: Option<enzimos_shell::system_settings::backup_recovery::Delivered>,
    recovery_notice: Option<String>,
    setup: setup::Setup,
    share: share::Share,
    running_checked: Option<std::time::Instant>,
    /// The lists that open drives are being read.
    pub(super) listing: bool,
    /// The page was read again meanwhile, so the lists are too.
    list_again: bool,
}

struct RestoreForm {
    point: String,
    path: String,
    error: Option<String>,
    review: Option<RestorePlan>,
    /// Approved or waiting for the approval.
    running: bool,
    progress: Option<RestoreProgress>,
    stopping: bool,
    id: String,
}

struct RetentionForm {
    home: Option<Retention>,
    backup: Option<BackupRetention>,
    preset: BackupPreset,
}

#[derive(Clone, Debug)]
enum Outcome {
    Restored(Restored),
    Copied,
    Snapshot(u64),
    Kept,
    Failed(String),
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum BackupsMessage {
    SystemTab(bool),
    AllSnapshots(bool),
    AllPoints(bool),
    Earlier(Vec<Earlier>),
    OpenEarlier(Earlier),
    OpenedEarlier(Earlier, Result<(String, Vec<Point>), String>),
    LeaveEarlier,
    OpenRestore(String),
    Path(String),
    CloseRestore,
    Restore,
    Planned(Result<RestorePlan, String>),
    RestoreProgress(RestoreProgress),
    StopRestore,
    RestoreStopSent,
    Restored(Result<Restored, String>),
    SnapshotNow,
    SnapshotTaken(Result<u64, String>),
    EditRetention(Option<bool>),
    Count(usize, u32),
    CleanupAutomatic(bool),
    CleanupPreset(BackupPreset),
    CleanupDetails(bool),
    ApplyRetention,
    RetentionApplied(Result<(), String>),
    CopyToShare(String),
    CopiedToShare(Result<(), String>),
    ShowFolder(std::path::PathBuf),
    OpenSystemRecovery,
    Dismiss,
    RecoveryDeliver(enzimos_shell::system_settings::backup_recovery::Delivery),
    RecoveryDelivered(Result<enzimos_shell::system_settings::backup_recovery::Delivered, String>),
    RecoveryConfirm,
    RecoveryConfirmed(Result<(), String>),
    Setup(setup::SetupMessage),
    Share(share::ShareMessage),
    RunningChecked(Option<serde_json::Value>),
    Listed(Lists),
    ReadAgain,
}

/// Opens the network share set-up for a Files location.
pub(in crate::settings_app) fn share_for(id: String) -> Parent {
    send(BackupsMessage::Share(share::ShareMessage::OpenFor(id)))
}

fn send(message: BackupsMessage) -> Parent {
    Parent::System(Message::Backups(message))
}

fn moment(text: &str) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|time| time.with_timezone(&chrono::Local))
        .ok()
        .or_else(|| {
            let naive = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
                .or_else(|_| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M"))
                .ok()?;
            chrono::Local.from_local_datetime(&naive).earliest()
        })
}

/// Whether a time this many minutes ago is told as "2 hours ago" and not as a date.
fn relative(minutes: i64) -> bool {
    (-60 * 24..60 * 48).contains(&minutes)
}

pub(in crate::settings_app) fn when(text: &str, now: chrono::DateTime<chrono::Local>) -> String {
    let Some(time) = moment(text) else {
        return text.to_owned();
    };
    let minutes = (now - time).num_minutes();
    match minutes {
        m if !relative(m) => format!(
            "{}, {}",
            i18n::date(time.date_naive(), false),
            i18n::time(&time, true)
        ),
        m if m < -59 => i18n::count("relative-future-hours", -m / 60),
        m if m < 0 => i18n::count("relative-future-minutes", -m),
        0 => tr("shell-just-now").into(),
        m if m < 60 => i18n::count("relative-past-minutes", m),
        m if m < 60 * 24 => i18n::count("relative-past-hours", m / 60),
        _ => tr!("relative-yesterday", "time" => i18n::time(&time, true)),
    }
}

/// `when` inside a sentence: relative words lose their capital, a date keeps
/// the capital of its month.
pub(in crate::settings_app) fn when_inside(
    text: &str,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    let shown = when(text, now);
    if moment(text).is_some_and(|time| relative((now - time).num_minutes())) {
        shown.to_lowercase()
    } else {
        shown
    }
}

fn kind_label(kind: SnapshotKind) -> &'static str {
    match kind {
        SnapshotKind::Automatic => tr("shell-automatic"),
        SnapshotKind::Before => tr("shell-before-a-system-change"),
        SnapshotKind::After => tr("shell-after-a-system-change"),
        SnapshotKind::Manual => tr("shell-taken-by-hand"),
    }
}

fn place_label(place: Place) -> &'static str {
    match place {
        Place::Local => tr("shell-on-the-backup-drive"),
        Place::Remote => tr("shell-only-on-the-network-share"),
        Place::Both => tr("shell-on-the-backup-drive-and-the-network-share"),
    }
}

impl SettingsApp {
    pub(super) fn safety_now(&self) -> Option<Safety> {
        match self.reading(Panel::Safety) {
            Some(Reading::Safety(Backed::Ready(safety))) => Some(*safety),
            _ => None,
        }
    }
    pub(super) fn backup_read_blocked(&self, force: bool) -> bool {
        let state = &self.system.backups;
        state.working.is_some()
            || state.opening
            || state.asking
            || state.recovery_busy
            || state.setup.read_blocked(force)
            || state.share.busy()
            || (!force && (state.restore.is_some() || state.retention.is_some()))
    }

    /// While a backup started elsewhere runs, only its status is asked:
    /// listing recovery points would wait on the backup's lock.
    pub(super) fn backup_running_poll(&mut self) -> Task<Parent> {
        let state = &mut self.system.backups;
        if self.system.backend.demo
            || state
                .running_checked
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5))
        {
            return Task::none();
        }
        state.running_checked = Some(std::time::Instant::now());
        Task::perform(
            async {
                let backend = enzimos_shell::system_settings::enzimos::Backend::connect().await?;
                backend.query("backups").await.ok()
            },
            |status| send(BackupsMessage::RunningChecked(status)),
        )
    }

    pub(super) fn earlier_backups(&self) -> Task<Parent> {
        if self.system.backend.demo
            || !server_link::available()
            || !self.safety_now().is_some_and(|s| s.local_configured)
        {
            return Task::none();
        }
        Task::perform(available_earlier(), |result| {
            send(BackupsMessage::Earlier(result.unwrap_or_default()))
        })
    }

    /// Reads the lists that open drives. One read at a time: the backend
    /// refuses a second one while the drive is attached.
    pub(super) fn read_backup_lists(&mut self) -> Task<Parent> {
        let Some((points, candidates)) = self
            .safety_now()
            .map(|safety| (safety.lists_points, safety.lists_candidates))
            .filter(|(points, candidates)| *points || *candidates)
        else {
            return Task::none();
        };
        let state = &mut self.system.backups;
        if state.listing {
            state.list_again = true;
            return Task::none();
        }
        state.listing = true;
        state.list_again = false;
        let backend = self.system.backend.clone();
        Task::perform(
            async move { backend.safety_lists(points, candidates).await },
            |lists| send(BackupsMessage::Listed(lists)),
        )
    }

    fn backups_listed(&mut self, lists: Lists) -> Task<Parent> {
        let state = &mut self.system.backups;
        state.listing = false;
        let again = std::mem::take(&mut state.list_again);
        if let Some(Reading::Safety(Backed::Ready(safety))) =
            self.system.readings.get_mut(&Panel::Safety)
        {
            safety.set_lists(lists);
            self.system.backups.setup.listed(safety.candidates.as_ref());
        }
        if self.system.in_flight.is_none()
            && let Some((job, review)) = self.system.deferred_job.take()
        {
            return self.start_system_job(job, review);
        }
        let blocked = self.backup_read_blocked(true)
            || self.system.jobs.values().any(super::JobState::is_active);
        if again && !blocked {
            self.read_backup_lists()
        } else {
            Task::none()
        }
    }

    pub(super) fn backups_message(&mut self, message: BackupsMessage) -> Task<Parent> {
        let message = match message {
            BackupsMessage::RunningChecked(status) => {
                let Some(status) = status else {
                    return Task::none();
                };
                let running = enzimos_shell::backup_activity::Running::from_status(&status);
                let ended = running.is_none();
                if let Some(Reading::Safety(Backed::Ready(safety))) =
                    self.system.readings.get_mut(&Panel::Safety)
                {
                    safety.running = running;
                }
                return if ended {
                    self.read_system(true)
                } else {
                    Task::none()
                };
            }
            BackupsMessage::Listed(lists) => return self.backups_listed(lists),
            BackupsMessage::ReadAgain => {
                if let Some(Reading::Safety(Backed::Ready(safety))) =
                    self.system.readings.get_mut(&Panel::Safety)
                {
                    safety.points_error = None;
                    return self.read_backup_lists();
                }
                self.system.readings.remove(&Panel::Safety);
                return self.read_system(true);
            }
            BackupsMessage::Setup(message) => return self.backup_setup_message(message),
            BackupsMessage::Share(message) => return self.backup_share_message(message),
            message => message,
        };
        let safety = matches!(
            message,
            BackupsMessage::RecoveryDeliver(_)
                | BackupsMessage::EditRetention(Some(_))
                | BackupsMessage::ApplyRetention
        )
        .then(|| self.safety_now())
        .flatten();
        let offers = |operation: &str| safety.as_ref().is_some_and(|s| s.offers(operation));
        let backend = self.system.backend.clone();
        let state = &mut self.system.backups;
        match message {
            BackupsMessage::Setup(_)
            | BackupsMessage::Share(_)
            | BackupsMessage::Listed(_)
            | BackupsMessage::ReadAgain
            | BackupsMessage::RunningChecked(_) => unreachable!(),
            BackupsMessage::RecoveryDeliver(delivery) => {
                if state.recovery_busy {
                    return Task::none();
                }
                let state = &mut self.system.backups;
                state.recovery_busy = true;
                state.recovery_delivery = None;
                state.recovery_notice = None;
                return Task::perform(
                    async move {
                        backend
                            .deliver_backup_recovery(
                                delivery,
                                safety.and_then(|safety| safety.recovery_exclude_uuid),
                            )
                            .await
                    },
                    |result| send(BackupsMessage::RecoveryDelivered(result)),
                );
            }
            BackupsMessage::RecoveryDelivered(result) => {
                state.recovery_busy = false;
                match result {
                    Ok(delivered) => {
                        state.recovery_notice = Some(if delivered.printed {
                            tr("shell-print-job-submitted-check-the-paper-contains-the-complete-password-before-co")
                        } else {
                            tr("shell-recovery-password-saved-keep-that-drive-separately-from-your-computer-and-ba")
                        }.into());
                        state.recovery_delivery = Some(delivered);
                    }
                    Err(error) => state.recovery_notice = Some(error),
                }
                return self.read_system(true);
            }
            BackupsMessage::RecoveryConfirm => {
                if state.recovery_busy {
                    return Task::none();
                }
                let Some(delivered) = &state.recovery_delivery else {
                    return Task::none();
                };
                let ticket = delivered.ticket.clone();
                state.recovery_busy = true;
                return Task::perform(
                    async move { backend.confirm_backup_recovery(ticket).await },
                    |result| send(BackupsMessage::RecoveryConfirmed(result)),
                );
            }
            BackupsMessage::RecoveryConfirmed(result) => {
                state.recovery_busy = false;
                match result {
                    Ok(()) => {
                        state.recovery_delivery = None;
                        state.recovery_notice = Some(tr("shell-your-separate-copy-confirmation-is-recorded-automatic-backups-are-controlled").into());
                    }
                    Err(error) => state.recovery_notice = Some(error),
                }
                return self.read_system(true);
            }
            BackupsMessage::SystemTab(on) => state.system_tab = on,
            BackupsMessage::AllSnapshots(on) => state.all_snapshots = on,
            BackupsMessage::AllPoints(on) => state.all_points = on,
            BackupsMessage::Earlier(rows) => state.earlier = rows,
            BackupsMessage::OpenEarlier(source) => {
                if state.opening || state.working.is_some() || state.restore.is_some() {
                    return Task::none();
                }
                state.opening = true;
                state.earlier_error = None;
                state.outcome = None;
                let selected = source.clone();
                return Task::perform(
                    async move {
                        let missing = || tr("shell-that-recovery-point-is-not-known").to_owned();
                        if !available_earlier().await?.iter().any(|row| {
                            row.server == selected.server
                                && row.device == selected.device
                                && row.repository.id == selected.repository.id
                        }) {
                            return Err(missing());
                        }
                        let (mut share, identity) =
                            server_link::system_backup_destination(selected.server)
                                .await
                                .map_err(|e| e.message())?;
                        if share["repository"] != selected.device {
                            return Err(missing());
                        }
                        share["repository"] = serde_json::Value::String(selected.repository.id);
                        backend.older_backup_points(share, identity).await
                    },
                    move |result| send(BackupsMessage::OpenedEarlier(source, result)),
                );
            }
            BackupsMessage::OpenedEarlier(source, result) => {
                state.opening = false;
                state.all_points = false;
                match result {
                    Ok((token, points)) => state.opened = Some((source, token, points)),
                    Err(e) => state.earlier_error = Some(e),
                }
            }
            BackupsMessage::LeaveEarlier => {
                if state.working.is_none() && state.restore.is_none() {
                    state.opened = None;
                    state.all_points = false;
                    state.outcome = None;
                }
            }
            BackupsMessage::OpenRestore(point) => {
                state.outcome = None;
                state.restore = Some(RestoreForm {
                    point,
                    path: String::new(),
                    error: None,
                    review: None,
                    running: false,
                    progress: None,
                    stopping: false,
                    id: restore_id(),
                });
            }
            BackupsMessage::Path(text) => {
                // What is being looked up or restored stays what is shown.
                if let Some(form) = state.restore.as_mut()
                    && state.working.is_none()
                {
                    form.path = text.chars().take(4096).collect();
                    form.error = None;
                    form.review = None;
                }
            }
            BackupsMessage::CloseRestore => state.restore = None,
            BackupsMessage::Restore => {
                let Some(form) = state.restore.as_mut() else {
                    return Task::none();
                };
                if state.working.is_some() {
                    return Task::none();
                }
                let home = std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_default();
                if let Err(error) =
                    enzimos_shell::system_settings::backups::source_path(&home, &form.path)
                {
                    form.error = Some(error.into());
                    return Task::none();
                }
                state.working = Some(form.point.clone());
                if let Some(plan) = form.review.clone() {
                    use iced::futures::SinkExt;
                    form.running = true;
                    return Task::stream(iced::stream::channel(1, async move |mut output| {
                        let mut progress = output.clone();
                        let result = backend
                            .finish_restore(plan, |now| {
                                // A full channel only skips this one update.
                                let _ = progress.try_send(BackupsMessage::RestoreProgress(now));
                            })
                            .await;
                        let _ = output.send(BackupsMessage::Restored(result)).await;
                    }))
                    .map(send);
                }
                let earlier = state.opened.as_ref().map(|(_, token, _)| token.clone());
                let (point, path, id) = (form.point.clone(), form.path.clone(), form.id.clone());
                return Task::perform(
                    async move {
                        backend
                            .plan_restore(&point, &path, &id, earlier.as_deref())
                            .await
                    },
                    |result| send(BackupsMessage::Planned(result)),
                );
            }
            BackupsMessage::RestoreProgress(now) => {
                if let Some(form) = state.restore.as_mut() {
                    form.progress = Some(now);
                }
            }
            BackupsMessage::StopRestore => {
                if let Some(form) = state.restore.as_mut().filter(|form| !form.stopping)
                    && let Some(plan) = form.review.clone()
                {
                    form.stopping = true;
                    return Task::perform(async move { backend.stop_restore(plan).await }, |()| {
                        send(BackupsMessage::RestoreStopSent)
                    });
                }
            }
            // A restore that goes on, because the request was lost, can be
            // stopped again.
            BackupsMessage::RestoreStopSent => {
                if let Some(form) = state.restore.as_mut() {
                    form.stopping = false;
                }
            }
            BackupsMessage::Planned(result) => {
                state.working = None;
                if let Some(form) = state.restore.as_mut() {
                    match result {
                        Ok(plan) => form.review = Some(plan),
                        Err(error) => form.error = Some(error),
                    }
                }
            }
            BackupsMessage::Restored(result) => {
                state.working = None;
                state.outcome_on = "backups/points";
                match result {
                    Ok(restored) => {
                        state.restore = None;
                        state.outcome = Some(Outcome::Restored(restored));
                    }
                    Err(error) => {
                        // The name may be taken by now, so it is looked up again.
                        if let Some(form) = state.restore.as_mut() {
                            form.id = restore_id();
                            form.review = None;
                            form.running = false;
                            form.progress = None;
                            form.stopping = false;
                        }
                        state.outcome = Some(Outcome::Failed(error));
                    }
                }
            }
            BackupsMessage::CopyToShare(point) => {
                if state.working.is_some() {
                    return Task::none();
                }
                state.outcome = None;
                state.working = Some(point.clone());
                return Task::perform(
                    async move { backend.copy_to_share(&point).await },
                    |result| send(BackupsMessage::CopiedToShare(result)),
                );
            }
            BackupsMessage::CopiedToShare(result) => {
                state.working = None;
                state.outcome_on = "backups/points";
                state.outcome = Some(match result {
                    Ok(()) => Outcome::Copied,
                    Err(error) => Outcome::Failed(error),
                });
                return self.read_system(true);
            }
            BackupsMessage::OpenSystemRecovery => {
                if !backend.demo {
                    return Task::perform(
                        async {
                            let _ = tokio::process::Command::new("/usr/bin/enzimos-recovery")
                                .arg("--snapshots")
                                .status()
                                .await;
                        },
                        |()| Parent::Noop,
                    );
                }
            }
            BackupsMessage::ShowFolder(folder) => {
                return Task::perform(
                    async move {
                        let _ = tokio::process::Command::new("xdg-open")
                            .arg(folder)
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status()
                            .await;
                    },
                    |()| Parent::Noop,
                );
            }
            BackupsMessage::SnapshotNow => {
                if state.asking {
                    return Task::none();
                }
                state.asking = true;
                state.outcome = None;
                return Task::perform(async move { backend.snapshot_home().await }, |result| {
                    send(BackupsMessage::SnapshotTaken(result))
                });
            }
            BackupsMessage::SnapshotTaken(result) => {
                state.asking = false;
                state.outcome_on = "backups/history";
                state.outcome = Some(match result {
                    Ok(number) => Outcome::Snapshot(number),
                    Err(error) => Outcome::Failed(error),
                });
                return self.read_system(true);
            }
            BackupsMessage::EditRetention(open) => {
                state.retention = open.map(|home| RetentionForm {
                    home: safety
                        .as_ref()
                        .and_then(|s| s.home_retention)
                        .filter(|_| home),
                    backup: safety
                        .as_ref()
                        .and_then(|s| s.backup_retention)
                        .filter(|_| !home),
                    preset: safety
                        .as_ref()
                        .and_then(|s| s.backup_retention)
                        .map_or(BackupPreset::Custom, BackupRetention::preset),
                });
                state.outcome = None;
            }
            BackupsMessage::CleanupDetails(open) => state.cleanup_details = open,
            BackupsMessage::CleanupAutomatic(automatic) => {
                if !state.asking
                    && let Some(policy) = state.retention.as_mut().and_then(|f| f.backup.as_mut())
                {
                    policy.automatic = automatic;
                }
            }
            BackupsMessage::CleanupPreset(preset) => {
                if !state.asking
                    && let Some(form) = state.retention.as_mut()
                    && let Some(policy) = form.backup.as_mut()
                {
                    form.preset = preset;
                    if let Some(mut next) = preset.policy(policy.automatic) {
                        next.budget = policy.budget;
                        *policy = next;
                    }
                }
            }
            BackupsMessage::Count(index, value) => {
                if state.asking {
                    return Task::none();
                }
                if let Some(form) = state.retention.as_mut() {
                    let value = value.min(Retention::MAX);
                    match (index, form.home.as_mut()) {
                        (0, Some(home)) => home.hourly = value,
                        (1, Some(home)) => home.daily = value,
                        (2, Some(home)) => home.weekly = value,
                        (3, Some(home)) => home.monthly = value,
                        (4, Some(home)) => home.yearly = value,
                        (5, Some(home)) => home.manual = value,
                        (index @ 6..=10, _) => {
                            if let Some(policy) = form.backup.as_mut() {
                                match index {
                                    6 => policy.last = value.max(1),
                                    7 => policy.daily = value,
                                    8 => policy.weekly = value,
                                    9 => policy.monthly = value,
                                    _ => policy.yearly = value,
                                }
                                form.preset = BackupPreset::Custom;
                            }
                        }
                        _ => {}
                    }
                }
            }
            BackupsMessage::ApplyRetention => {
                let Some(form) = state.retention.as_ref() else {
                    return Task::none();
                };
                if state.asking {
                    return Task::none();
                }
                // Only what changed is sent, so one edit asks once.
                let home = form.home.filter(|home| {
                    safety.as_ref().and_then(|s| s.home_retention) != Some(*home)
                        && offers("home-retention-set")
                });
                let policy = form.backup.filter(|policy| {
                    policy.valid()
                        && safety.as_ref().and_then(|s| s.backup_retention) != Some(*policy)
                        && offers("backup-retention-set")
                });
                if home.is_none() && policy.is_none() {
                    state.retention = None;
                    return Task::none();
                }
                state.asking = true;
                return Task::perform(
                    async move {
                        if let Some(home) = home {
                            backend.set_home_retention(home).await?;
                        }
                        if let Some(policy) = policy {
                            backend.set_backup_retention(policy).await?;
                        }
                        Ok(())
                    },
                    |result| send(BackupsMessage::RetentionApplied(result)),
                );
            }
            BackupsMessage::RetentionApplied(result) => {
                state.asking = false;
                state.outcome_on = match &state.retention {
                    Some(form) if form.backup.is_some() => "backups/schedule",
                    _ => "backups/history",
                };
                match result {
                    Ok(()) => {
                        state.retention = None;
                        state.outcome = Some(Outcome::Kept);
                    }
                    Err(error) => state.outcome = Some(Outcome::Failed(error)),
                }
                return self.read_system(true);
            }
            BackupsMessage::Dismiss => state.outcome = None,
        }
        Task::none()
    }
}
