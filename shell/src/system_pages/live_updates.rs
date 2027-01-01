use super::*;
use enzimos_shell::backup_activity::Running;
use enzimos_shell::i18n::tr;
use enzimos_shell::system_settings::enzimos::PendingInstall;
use enzimos_shell::system_settings::live_updates::{
    Activation, Check, Installed, Outcome, Overview, Point, PointState, Progress, Provider, Repair,
    Review, Switching, failure_message, restart_detail, service_busy,
};
use enzimos_shell::system_settings::{SetupWork, update_blocker};
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use iced::widget::{Space, column, row};

/// Live updates and dated restore points on the Updates page.
#[derive(Default)]
pub(super) struct LiveUpdates {
    /// `Some(Ok(None))`: this system has no update provider.
    overview: Option<Result<Option<Overview>, String>>,
    loading: bool,
    epoch: u64,
    checking: bool,
    pub(super) check_on_open: bool,
    waiting: Option<Waiting>,
    successful: Option<i64>,
    // A check can finish with the same digest and an earlier wall clock.
    checked_provider: Option<Provider>,
    check_error: Option<String>,
    install: Option<UpdateJobPhase>,
    outcome: Option<Result<Installed, String>>,
    install_review: Option<String>,
    /// The last install stopped because the updates changed. The check that
    /// follows it keeps this, so the new list says why nothing was installed.
    changed: bool,
    /// The install whose result is unknown; only its own receipt settles it.
    pending: Option<PendingInstall>,
    /// Failed reads in a row while an install is pending, for the back-off.
    failed_reads: u32,
    show_packages: bool,
    expanded: Option<String>,
    confirm_keep: Option<String>,
    confirm_prune: bool,
    /// A restore or repair action that is running.
    working: Option<String>,
    notice: Option<Result<String, String>>,
    session_started: Option<i64>,
    session_locked: bool,
    /// The next check may download on a metered connection.
    download_metered: Option<u64>,
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum Waiting {
    Setup(SetupWork),
    /// The backup, and when the service last refused because of it.
    Backup(Running, std::time::Instant),
    Service,
}

/// The backup status only explains a refusal. The service is asked again after
/// this time even while that status says a backup is running.
const ASK_DURING_BACKUP: std::time::Duration = std::time::Duration::from_secs(600);

impl Waiting {
    /// Every refused check leaves a plan with the service, and a backup can take hours.
    fn delay(&self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::Setup(_) => 2,
            Self::Service => 10,
            Self::Backup(..) => 15,
        })
    }
}

fn waiting_backup(backup: Running) -> Waiting {
    Waiting::Backup(backup, std::time::Instant::now())
}

/// A provider reading and when this login session started.
type LiveRead = (Option<Result<Overview, String>>, Option<i64>);

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum LiveMessage {
    Read(u64, Box<LiveRead>),
    Check,
    /// Check again and download the update on a metered connection.
    DownloadMetered(u64),
    Checked(Result<(), String>),
    Waiting(Waiting),
    RetryCheck,
    Install(String),
    Phase(UpdateJobPhase),
    Installed(Result<Installed, String>, Option<PendingInstall>),
    ShowPackages(bool),
    Expand(Option<String>),
    Try(String),
    Keep(Option<String>),
    KeepConfirmed(String),
    /// Leave an interrupted update: keep this version and restart into it.
    GoBack(String),
    Confirm(String),
    Repair,
    Adopt,
    Prune(bool),
    PruneConfirmed,
    Done(Result<String, String>),
    SignOut,
    Restart,
    Confirmation(Result<(), String>),
    /// Start the updated Settings in place of this one.
    RestartSettings,
    Refresh,
    Session(enzimos_shell::session_activity::State),
    Poll(u64),
}

fn wrap(message: LiveMessage) -> Parent {
    Parent::System(Message::Live(message))
}

impl LiveUpdates {
    fn installing(&self, overview: &Overview) -> bool {
        overview.installing() || matches!(self.install, Some(UpdateJobPhase::Installing))
    }

    /// Whether the last install stopped because the updates changed. A Settings
    /// window opened afterwards learns it from the job.
    fn list_changed(&self, overview: &Overview) -> bool {
        self.changed || overview.last == Some(Outcome::Failed("review-changed".into()))
    }

    fn busy(&self) -> bool {
        self.checking || self.install.is_some() || self.working.is_some()
    }
}

fn stale(view: &Overview) -> bool {
    view.provider == Provider::Managed
        && view.checked.is_none_or(|at| {
            !(0..=86400).contains(&chrono::Utc::now().timestamp().saturating_sub(at))
        })
}

fn when_text(seconds: Option<i64>, clock_24h: bool) -> Option<String> {
    let when = chrono::DateTime::from_timestamp(seconds?, 0)?.with_timezone(&chrono::Local);
    Some(format!(
        "{}, {}",
        enzimos_shell::i18n::date(when.date_naive(), false),
        enzimos_shell::i18n::time(&when, clock_24h)
    ))
}

/// A bar that moves without a value when the service reports none.
fn progress_bar<'a>(progress: Option<&Progress>) -> Element<'a, Parent> {
    use enzui_widgets::progress_bar::{enz_progress_bar, enz_progress_bar_sampled};
    let bar = match progress.and_then(|progress| progress.permille) {
        Some(permille) => enz_progress_bar(f32::from(permille) / 1000.0),
        None => enz_progress_bar_sampled(enzui_widgets::gauge::Sampled::Unsampled),
    };
    iced::widget::container(bar.busy(true).into_element())
        .width(120)
        .into()
}

fn point_summary(point: &Point) -> String {
    let mut parts = vec![if point.baseline {
        tr("shell-live-point-initial-system").to_owned()
    } else if point.changes == 0 {
        tr("shell-live-point-before-update").to_owned()
    } else {
        tr!("shell-live-point-before-updates", "count" => point.changes)
    }];
    if point.kernel_changed
        && let Some(kernel) = &point.kernel
    {
        parts.push(tr!("shell-live-point-kernel", "version" => kernel.clone()));
    }
    if point.interrupted {
        parts.push(tr("shell-live-point-unfinished").to_owned());
    }
    parts.join(" · ")
}

impl SettingsApp {
    pub(super) fn live_loaded(&self) -> bool {
        self.system.live.overview.is_some()
    }

    /// What the Updates page has waiting, when the Shell also posts a notice for it.
    pub(in crate::settings_app) fn updates_attention(&self) -> Option<String> {
        use enzimos_shell::notifications::maintenance::{Update, update};
        let Some(Ok(Some(view))) = &self.system.live.overview else {
            return None;
        };
        Some(match update(view)? {
            Update::Available { count, .. } if count > 0 => {
                tr!("shell-live-available-title", "count" => count)
            }
            Update::Restart { .. } | Update::RepairRestart { .. } => {
                tr("shell-live-restart-title").to_owned()
            }
            Update::ChangesMissing { .. } => tr("shell-live-changes-missing-title").to_owned(),
            _ => tr("shell-updates-need-attention").to_owned(),
        })
    }

    pub(in crate::settings_app) fn live_read(&mut self, force: bool) -> Task<Parent> {
        let state = &mut self.system.live;
        if state.loading || !(force || state.overview.is_none()) {
            return Task::none();
        }
        let Some(epoch) = state.epoch.checked_add(1) else {
            return Task::none();
        };
        state.epoch = epoch;
        state.loading = true;
        let backend = self.system.backend.clone();
        Task::perform(
            async move {
                let overview = match backend.live_updates().await {
                    Some(Ok(mut view)) => tokio::task::spawn_blocking(move || {
                        view.read_installed(std::path::Path::new("/var/lib/pacman/local"));
                        Ok(view)
                    })
                    .await
                    .ok(),
                    unread => unread,
                };
                let session = if overview.is_some() {
                    backend.session_started().await
                } else {
                    None
                };
                (overview, session)
            },
            move |read| wrap(LiveMessage::Read(epoch, Box::new(read))),
        )
    }

    fn live_poll(&self) -> Task<Parent> {
        self.live_poll_after(std::time::Duration::from_secs(2))
    }

    fn live_poll_after(&self, delay: std::time::Duration) -> Task<Parent> {
        let epoch = self.system.live.epoch;
        Task::perform(async move { tokio::time::sleep(delay).await }, move |()| {
            wrap(LiveMessage::Poll(epoch))
        })
    }

    pub(super) fn live_message(&mut self, message: LiveMessage) -> Task<Parent> {
        let writes = self.system_writes();
        let backend = self.system.backend.clone();
        let provider = match &self.system.live.overview {
            Some(Ok(Some(overview))) => Some(overview.provider),
            _ => None,
        };
        let busy = self.system.live.busy();
        let metered_updates = self.settings.metered_updates;
        let mutating = matches!(
            message,
            LiveMessage::Check
                | LiveMessage::DownloadMetered(_)
                | LiveMessage::Install(_)
                | LiveMessage::Try(_)
                | LiveMessage::KeepConfirmed(_)
                | LiveMessage::GoBack(_)
                | LiveMessage::Confirm(_)
                | LiveMessage::Repair
                | LiveMessage::Adopt
                | LiveMessage::PruneConfirmed
                | LiveMessage::SignOut
                | LiveMessage::Restart
        );
        if matches!(
            message,
            LiveMessage::Check | LiveMessage::DownloadMetered(_) | LiveMessage::Install(_)
        ) && matches!(&self.system.live.overview,Some(Ok(Some(view))) if view.recovery_required)
        {
            return Task::none();
        }
        if mutating && (!writes || busy || provider.is_none()) {
            if !writes {
                self.error = Some(tr("shell-system-changes-are-off-in-this-preview").into());
            }
            return Task::none();
        }
        let provider = provider.unwrap_or(Provider::Managed);
        let state = &mut self.system.live;
        match message {
            LiveMessage::Read(epoch, read) => {
                let (overview, session) = *read;
                if epoch != state.epoch {
                    return Task::none();
                }
                state.loading = false;
                if matches!(&overview, Some(Err(_))) {
                    // An update that replaces the service still shows how far it is,
                    // also to a Settings window opened after it began.
                    let previous = state
                        .overview
                        .as_ref()
                        .and_then(|o| o.as_ref().ok())
                        .and_then(Option::as_ref);
                    if let Some(view) = Overview::unavailable(previous) {
                        state.overview = Some(Ok(Some(view)));
                        state.failed_reads = 0;
                        return self.live_poll();
                    }
                    // It has ended and the new service has not answered yet.
                    if let Some(Ok(Some(view))) = &mut state.overview
                        && view.running
                        && state.failed_reads < SERVICE_RETURNS
                    {
                        view.progress = None;
                        state.failed_reads += 1;
                        return self.live_poll();
                    }
                }
                if (state.checking || state.install.is_some() || state.outcome.is_some())
                    && !matches!(&overview, Some(Ok(_)))
                {
                    // The running update may replace its own service. Keep the last
                    // good view and keep reading, less often over time, until the
                    // restarted service answers. A system with no provider left
                    // has nothing more to report.
                    if state.install.is_some() || state.checking {
                        return self.live_poll();
                    }
                    if state.pending.is_some() && overview.is_some() {
                        state.failed_reads = state.failed_reads.saturating_add(1);
                        let delay = pending_read_delay(state.failed_reads);
                        return self.live_poll_after(delay);
                    }
                    // With no provider left there is nothing to poll, but the
                    // pending request stays: only its own receipt settles it.
                    return Task::none();
                }
                state.failed_reads = 0;
                if let Some(Ok(view)) = &overview
                    && let Some(pending) = &state.pending
                    && let Some(settled) = view.receipt_result(pending)
                {
                    state.outcome = Some(settled);
                    state.pending = None;
                }
                state.session_started = session;
                let poll = overview
                    .as_ref()
                    .is_some_and(|o| o.as_ref().is_ok_and(Overview::needs_poll));
                if let Some(Ok(view)) = &overview
                    && matches!(
                        view.review,
                        Review::UpToDate
                            | Review::Available { .. }
                            | Review::Metered { .. }
                            | Review::Postponed
                            | Review::InsufficientEfiSpace
                    )
                {
                    state.successful = view.checked.or(state.successful);
                }
                let refresh = std::mem::take(&mut state.check_on_open)
                    && self.page == Category::Updates
                    && writes
                    && !state.busy()
                    && state.pending.is_none()
                    && matches!(&overview, Some(Ok(view)) if stale(view)
                        && !view.running
                        && !view.preview
                        && !view.recovery_required
                        && !view.restart_required()
                        && !view.interrupted
                        && !view.incomplete
                        && view.repair.is_none()
                        && view.switching.is_none());
                state.overview = Some(overview.transpose());
                if refresh {
                    return self.live_message(LiveMessage::Check);
                }
                if poll || state.install.is_some() || state.checking {
                    return self.live_poll();
                }
                Task::none()
            }
            LiveMessage::Poll(epoch) => {
                if epoch != state.epoch || self.page != Category::Updates {
                    return Task::none();
                }
                let switching = matches!(&state.overview, Some(Ok(Some(o))) if o.switching == Some(Switching::Waiting));
                if switching {
                    // Recovery progress is read separately from the live provider.
                    return Task::batch([self.live_read(true), self.read_panel(true)]);
                }
                self.live_read(true)
            }
            LiveMessage::DownloadMetered(bytes) => {
                state.download_metered = Some(bytes);
                self.live_message(LiveMessage::Check)
            }
            LiveMessage::Check => {
                let limit = state.download_metered;
                let allow_metered = metered_updates || limit.is_some();
                let refused = match &state.waiting {
                    Some(Waiting::Backup(_, refused)) => Some(*refused),
                    _ => None,
                };
                state.checking = true;
                state.check_error = None;
                state.outcome = None;
                state.notice = None;
                let run = Task::perform(
                    async move {
                        if provider == Provider::Managed
                            && let Some(work) = update_blocker().await
                        {
                            return LiveMessage::Waiting(Waiting::Setup(work));
                        }
                        if let Some(refused) = refused
                            && refused.elapsed() < ASK_DURING_BACKUP
                            && let Some(backup) = backend.running_backup().await
                        {
                            return LiveMessage::Waiting(Waiting::Backup(backup, refused));
                        }
                        let result = match backend.check_once(provider, allow_metered, limit).await
                        {
                            Ok(Check::Busy) => {
                                return LiveMessage::Waiting(
                                    backend
                                        .running_backup()
                                        .await
                                        .map_or(Waiting::Service, waiting_backup),
                                );
                            }
                            Ok(Check::Finished) => Ok(()),
                            Err(error) => Err(error),
                        };
                        // Setup can take the package lock after the initial probe.
                        if result.is_err()
                            && provider == Provider::Managed
                            && let Some(work) = update_blocker().await
                        {
                            return LiveMessage::Waiting(Waiting::Setup(work));
                        }
                        LiveMessage::Checked(result)
                    },
                    wrap,
                );
                Task::batch([run, self.live_poll()])
            }
            LiveMessage::Waiting(work) => {
                let delay = work.delay();
                state.waiting = Some(work);
                state.install = None;
                state.checking = true;
                Task::perform(tokio::time::sleep(delay), |()| {
                    wrap(LiveMessage::RetryCheck)
                })
            }
            LiveMessage::RetryCheck => {
                state.checking = false;
                if !writes
                    || self.page != Category::Updates
                    || !matches!(&state.overview, Some(Ok(Some(o))) if o.provider == Provider::Managed && !o.running && !o.preview && !o.recovery_required && !o.restart_required())
                {
                    state.waiting = None;
                    state.download_metered = None;
                    return Task::none();
                }
                self.live_message(LiveMessage::Check)
            }
            LiveMessage::Checked(result) => {
                state.download_metered = None;
                state.waiting = None;
                state.checking = false;
                if result.is_ok() {
                    state.checked_provider = Some(provider);
                }
                state.check_error = result.err();
                // Discard any read begun before the check ended.
                state.epoch = state.epoch.saturating_add(1);
                state.loading = false;
                self.live_read(true)
            }
            LiveMessage::Install(review) => {
                state.install_review = Some(review.clone());
                state.checked_provider = None;
                state.install = Some(UpdateJobPhase::AwaitingApproval);
                state.outcome = None;
                state.changed = false;
                state.notice = None;
                let poll = self.live_poll();
                let run = Task::run(
                    iced::stream::channel(4, async move |mut events| {
                        use iced::futures::SinkExt as _;
                        let mut pending = None;
                        let mut retries = 0;
                        let result = loop {
                            let result = backend
                                .live_install(
                                    provider,
                                    &review,
                                    |phase| {
                                        let _ = events.try_send(LiveMessage::Phase(phase));
                                    },
                                    &mut pending,
                                )
                                .await;
                            if retries == 5
                                || pending.is_some()
                                || !matches!(&result, Err(message) if service_busy(message))
                            {
                                break result;
                            }
                            retries += 1;
                            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        };
                        let ended = match &result {
                            Err(message) if service_busy(message) => backend
                                .running_backup()
                                .await
                                .map(|backup| LiveMessage::Waiting(waiting_backup(backup))),
                            _ => None,
                        };
                        let ended = ended.unwrap_or(LiveMessage::Installed(result, pending));
                        let _ = events.send(ended).await;
                    }),
                    wrap,
                );
                Task::batch([run, poll])
            }
            LiveMessage::Phase(phase) => {
                if state.install.is_some() {
                    state.install = Some(phase);
                }
                Task::none()
            }
            LiveMessage::Installed(result, pending) => {
                state.install = None;
                // An unconfirmed install stays pending until its own receipt
                // arrives or a newer unconfirmed install replaces it; an attempt
                // that ends without one leaves it in place.
                if pending.is_some() {
                    state.pending = pending;
                }
                state.failed_reads = 0;
                // Discard any read begun before the terminal response.
                state.epoch = state.epoch.saturating_add(1);
                state.loading = false;
                if let Some(Ok(Some(view))) = &mut state.overview {
                    view.running = false;
                    view.progress = None;
                }
                state.changed = matches!(result, Ok(Installed::ReviewChanged));
                state.outcome = Some(result);
                if state.changed {
                    return self.live_message(LiveMessage::Check);
                }
                self.live_read(true)
            }
            LiveMessage::ShowPackages(open) => {
                state.show_packages = open;
                Task::none()
            }
            LiveMessage::Expand(id) => {
                state.confirm_keep = None;
                state.expanded = if state.expanded == id { None } else { id };
                Task::none()
            }
            LiveMessage::Keep(id) => {
                state.confirm_keep = id;
                Task::none()
            }
            LiveMessage::Try(id) => {
                state.working = Some(id.clone());
                state.notice = None;
                Task::perform(
                    async move {
                        backend.live_try(&id, "linux").await.map(|once| {
                            if once {
                                tr("shell-live-try-selected").to_owned()
                            } else {
                                tr("shell-live-try-manual").to_owned()
                            }
                        })
                    },
                    |result| wrap(LiveMessage::Done(result)),
                )
            }
            LiveMessage::KeepConfirmed(id) => {
                state.working = Some(id.clone());
                state.confirm_keep = None;
                state.notice = None;
                Task::perform(
                    async move {
                        backend.live_keep(&id).await.map(|once| {
                            if once {
                                tr("shell-live-keep-selected").to_owned()
                            } else {
                                tr("shell-live-keep-manual").to_owned()
                            }
                        })
                    },
                    |result| wrap(LiveMessage::Done(result)),
                )
            }
            LiveMessage::GoBack(id) => {
                state.working = Some(id.clone());
                state.notice = None;
                Task::future(async move { backend.live_keep(&id).await }).then(|result| {
                    let restart = matches!(result, Ok(true));
                    let notice = result.map(|once| {
                        tr(if once {
                            "shell-live-keep-selected"
                        } else {
                            "shell-live-keep-manual"
                        })
                        .to_owned()
                    });
                    let done = Task::done(wrap(LiveMessage::Done(notice)));
                    if restart {
                        done.chain(Task::done(Parent::System(Message::Reboot)))
                    } else {
                        done
                    }
                })
            }
            LiveMessage::Confirm(id) => {
                state.working = Some(id.clone());
                state.notice = None;
                Task::perform(
                    async move {
                        backend
                            .live_confirm(&id)
                            .await
                            .map(|()| tr("shell-live-kept").to_owned())
                    },
                    |result| wrap(LiveMessage::Done(result)),
                )
            }
            LiveMessage::Repair => {
                state.working = Some("repair".into());
                state.notice = None;
                Task::perform(
                    async move {
                        backend.live_repair().await.and_then(|finished| {
                            if finished {
                                Ok(tr("shell-live-repaired").to_owned())
                            } else {
                                Err(tr("shell-live-repair-needs-restore").to_owned())
                            }
                        })
                    },
                    |result| wrap(LiveMessage::Done(result)),
                )
            }
            LiveMessage::Adopt => {
                state.working = Some("adopt".into());
                state.notice = None;
                Task::perform(
                    async move {
                        backend.live_adopt().await.and_then(|switched| {
                            if switched {
                                Ok(tr("shell-live-switched").to_owned())
                            } else {
                                Err(tr("shell-live-switch-not-yet").to_owned())
                            }
                        })
                    },
                    |result| wrap(LiveMessage::Done(result)),
                )
            }
            LiveMessage::Prune(open) => {
                state.confirm_prune = open;
                Task::none()
            }
            LiveMessage::PruneConfirmed => {
                state.working = Some("prune".into());
                state.confirm_prune = false;
                state.outcome = None;
                state.notice = None;
                Task::perform(
                    async move {
                        backend.live_prune().await.map(|removed| {
                            if removed > 0 {
                                tr("shell-live-pruned").to_owned()
                            } else {
                                tr("shell-live-prune-none").to_owned()
                            }
                        })
                    },
                    |result| wrap(LiveMessage::Done(result)),
                )
            }
            LiveMessage::Done(result) => {
                state.working = None;
                state.expanded = None;
                state.notice = Some(result);
                self.live_read(true)
            }
            LiveMessage::RestartSettings => {
                let error = enzimos_shell::system_settings::live_updates::restart_self(Some(
                    self.page.page(),
                ));
                state.notice = Some(Err(error.to_string()));
                Task::none()
            }
            LiveMessage::SignOut | LiveMessage::Restart => {
                let restart = matches!(message, LiveMessage::Restart);
                state.notice = None;
                Task::perform(
                    async move { backend.confirm_update(restart).await },
                    |result| wrap(LiveMessage::Confirmation(result)),
                )
            }
            LiveMessage::Confirmation(result) => {
                state.notice = result.err().map(Err);
                Task::none()
            }
            LiveMessage::Refresh => {
                if self.page == Category::Updates
                    && !state.busy()
                    && (matches!(state.overview, Some(Err(_) | Ok(None)) | None)
                        || matches!(&state.overview,Some(Ok(Some(view))) if view.damage.is_some() || view.incomplete))
                {
                    return self.live_read(true);
                }
                Task::none()
            }
            LiveMessage::Session(activity) => {
                use enzimos_shell::session_activity::State as Activity;
                match activity {
                    Activity::Locked => {
                        state.session_locked = true;
                        Task::none()
                    }
                    Activity::Active => {
                        let was_locked = std::mem::take(&mut state.session_locked);
                        if self.page == Category::Updates
                            && !state.busy()
                            && (was_locked
                                || matches!(state.overview, Some(Err(_) | Ok(None)) | None))
                        {
                            return self.live_read(true);
                        }
                        Task::none()
                    }
                    _ => Task::none(),
                }
            }
        }
    }

    pub(super) fn live_restart_detail(&self) -> &'static str {
        restart_detail(
            matches!(&self.system.live.overview, Some(Ok(Some(view))) if view.depthcharge),
        )
    }

    /// The switch from the earlier updater, before live updates are available.
    fn switching_row<'a>(&'a self, switching: Switching) -> Element<'a, Parent> {
        let state = &self.system.live;
        let detail = match switching {
            Switching::Waiting => "shell-live-switching-waiting",
            Switching::Space => "shell-live-switching-space",
            Switching::Unfinished => "shell-live-switching-unfinished",
            Switching::Blocked => "shell-live-switching-blocked",
        };
        let subtitle = match &state.notice {
            Some(Err(message)) => message.clone(),
            _ => tr(detail).to_owned(),
        };
        let row = crate::settings_app::settings_row(tr("shell-live-switching-title"))
            .icon(if switching == Switching::Waiting {
                "refresh-cw"
            } else {
                "circle-alert"
            })
            .subtitle(subtitle)
            .subtitle_wrap(true);
        if switching == Switching::Waiting {
            return row.into_element();
        }
        row.action(
            if state.working.as_deref() == Some("adopt") {
                tr("shell-updates-checking")
            } else {
                tr("shell-try-again")
            },
            wrap(LiveMessage::Adopt),
        )
        .enabled(self.system_writes() && !state.busy())
        .into_element()
    }

    /// Why the last install stopped, above the list the check after it found.
    fn live_changed_row<'a>(&'a self, overview: &'a Overview) -> Option<Element<'a, Parent>> {
        let state = &self.system.live;
        (state.list_changed(overview)
            && state.outcome.is_none()
            && !state.busy()
            && !overview.running
            && !overview.restart_required()
            && !matches!(overview.review, Review::UpToDate | Review::Postponed))
        .then(|| {
            crate::settings_app::settings_row(tr("shell-live-changed-title"))
                .icon("circle-alert")
                .subtitle(tr("shell-live-changed-detail"))
                .subtitle_wrap(true)
                .into_element()
        })
    }

    fn live_status_row<'a>(&'a self, overview: &'a Overview) -> Element<'a, Parent> {
        let state = &self.system.live;
        let writes = self.system_writes() && !state.busy();
        let clock = self.settings.session.clock_24h;
        let available = match &overview.review {
            Review::Available { review_sha256, .. } => review_sha256.clone(),
            _ => None,
        };
        let primary = |label: &'a str, message: Parent, enabled: bool| -> Element<'a, Parent> {
            enz_button(label, message)
                .kind(ButtonKind::Primary)
                .size(ButtonSize::Sm)
                .id("live-update-action".into())
                .enabled(enabled)
                .into_element()
        };
        let secondary = |label: &'a str, message: Parent, enabled: bool| -> Element<'a, Parent> {
            enz_button(label, message)
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id("live-update-action".into())
                .enabled(enabled)
                .into_element()
        };
        let retry = || match &available {
            Some(review) => wrap(LiveMessage::Install(review.clone())),
            None => wrap(LiveMessage::Check),
        };
        let (title, subtitle, control): (String, String, Option<Element<'a, Parent>>) =
            if matches!(state.install, Some(UpdateJobPhase::AwaitingApproval)) && !overview.running
            {
                (
                    tr("shell-live-install-title").into(),
                    tr("shell-live-awaiting-approval").into(),
                    Some(self.status_badge(
                        tr("shell-update-awaiting-administrator-approval"),
                        BadgeTone::Accent,
                    )),
                )
            } else if overview.unread && !overview.checking() && !overview.installing() {
                (
                    tr("shell-live-section").into(),
                    tr("shell-live-keep-working").into(),
                    Some(progress_bar(None)),
                )
            } else if overview.checking() && state.install.is_none() {
                (
                    tr("shell-updates-checking").into(),
                    format!(
                        "{} {}",
                        Progress::text(overview.progress.as_ref()),
                        tr("shell-live-keep-working")
                    ),
                    Some(progress_bar(overview.progress.as_ref())),
                )
            } else if let Some(Waiting::Service) = state.waiting {
                (
                    tr("shell-check-waiting-service").into(),
                    tr("shell-live-keep-working").into(),
                    None,
                )
            } else if let Some(Waiting::Backup(backup, _)) = &state.waiting {
                (
                    tr("shell-check-waiting-backup").into(),
                    format!(
                        "{} {}",
                        backup.status().detail,
                        tr("shell-check-after-backup")
                    ),
                    None,
                )
            } else if let Some(Waiting::Setup(work)) = &state.waiting {
                let key = match work {
                    SetupWork::RecoveryImage => "shell-recovery-image-is-being-prepared",
                    SetupWork::RecoveryEnvironment => {
                        "shell-recovery-environment-is-being-published"
                    }
                    SetupWork::Acceleration => "shell-setup-acceleration",
                };
                (tr(key).into(), tr("shell-check-after-setup").into(), None)
            } else if state.checking && !overview.running {
                (
                    tr("shell-updates-checking").into(),
                    tr("shell-live-keep-working").into(),
                    Some(progress_bar(None)),
                )
            } else if state.installing(overview) {
                (
                    tr("shell-live-installing-title").into(),
                    format!(
                        "{} {}",
                        Progress::text(overview.progress.as_ref()),
                        tr("shell-live-keep-working")
                    ),
                    Some(progress_bar(overview.progress.as_ref())),
                )
            } else if let Some(error) = &state.check_error {
                (
                    tr("shell-live-check-failed-title").into(),
                    error.clone(),
                    None,
                )
            } else if overview.recovery_required {
                (
                    tr("shell-runtime-incomplete").into(),
                    tr("shell-runtime-recovery").into(),
                    None,
                )
            } else if let Some(point) = overview.way_back() {
                (
                    tr("shell-live-interrupted-title").into(),
                    tr("shell-live-interrupted-preview-detail").into(),
                    Some(primary(
                        tr("shell-live-interrupted-go-back"),
                        wrap(LiveMessage::GoBack(point.id.clone())),
                        writes,
                    )),
                )
            } else if overview.interrupted
                && !overview.preview
                && overview.review == Review::NotChecked
            {
                (
                    tr("shell-live-interrupted-title").into(),
                    tr("shell-live-interrupted-detail").into(),
                    None,
                )
            } else if let Some(repair) = overview.repair {
                (
                    tr(match repair {
                        Repair::BootFiles => "shell-live-boot-files-title",
                        Repair::HookChangedRoot => "shell-live-hook-changed-title",
                    })
                    .into(),
                    tr(match repair {
                        Repair::BootFiles => "shell-live-boot-files-detail",
                        Repair::HookChangedRoot => "shell-live-hook-changed-detail",
                    })
                    .into(),
                    Some(primary(
                        tr("shell-live-repair"),
                        wrap(LiveMessage::Repair),
                        writes,
                    )),
                )
            } else if overview.last == Some(Outcome::Interrupted)
                && state.checked_provider != Some(overview.provider)
                && state.outcome.is_none()
                && state.pending.is_none()
            {
                let host = overview.provider == Provider::Host;
                (
                    tr(if host {
                        "shell-live-interrupted-title"
                    } else {
                        "shell-live-failed-title"
                    })
                    .into(),
                    tr(if host {
                        "shell-live-interrupted-host"
                    } else {
                        "shell-live-failed-generic"
                    })
                    .into(),
                    Some(secondary(
                        tr("shell-try-again"),
                        wrap(LiveMessage::Check),
                        writes,
                    )),
                )
            } else if matches!(state.outcome, Some(Ok(Installed::AppliedRestart))) {
                (
                    tr("shell-live-restart-title").into(),
                    restart_detail(overview.depthcharge).into(),
                    Some(primary(
                        tr("shell-restart-now"),
                        wrap(LiveMessage::Restart),
                        writes,
                    )),
                )
            } else if let Some(Activation::Restart(reasons)) = &overview.activation {
                let words = reasons
                    .iter()
                    .map(|reason| reason.sentence())
                    .collect::<Vec<_>>()
                    .join(" ");
                (
                    tr(if overview.repair_pending {
                        "shell-runtime-restart"
                    } else {
                        "shell-live-restart-title"
                    })
                    .into(),
                    if overview.depthcharge {
                        restart_detail(true).to_owned()
                    } else {
                        format!("{words} {}", tr("shell-live-failed-restart-first"))
                    },
                    Some(primary(
                        tr("shell-restart-now"),
                        wrap(LiveMessage::Restart),
                        writes,
                    )),
                )
            } else if let Some(Activation::SignOut(applied)) = &overview.activation
                && match (state.session_started, applied) {
                    (Some(started), Some(applied)) => started <= *applied,
                    _ => true,
                }
            {
                (
                    tr("shell-live-sign-out-title").into(),
                    tr("shell-live-sign-out-detail").into(),
                    Some(primary(
                        tr("shell-sign-out"),
                        wrap(LiveMessage::SignOut),
                        writes,
                    )),
                )
            } else if let Some(Err(message)) = &state.outcome
                && (available.is_none() || available == state.install_review)
            {
                let action = if message == tr("shell-live-failed-restart-first") {
                    primary(tr("shell-restart-now"), wrap(LiveMessage::Restart), writes)
                } else if overview.removable_points > 0
                    && (message == tr("shell-live-failed-retention")
                        || message == tr("shell-live-failed-boot-space"))
                {
                    primary(
                        tr("shell-live-prune-action"),
                        wrap(LiveMessage::Prune(true)),
                        writes,
                    )
                } else {
                    secondary(tr("shell-try-again"), retry(), writes)
                };
                (
                    tr("shell-live-failed-title").into(),
                    message.clone(),
                    Some(action),
                )
            } else if let Some(Outcome::Failed(raw)) = &overview.last
                && !state.list_changed(overview)
                && state.pending.is_none()
                && available
                    .as_deref()
                    .is_some_and(|digest| overview.receipt["review_sha256"] == digest)
                && state.outcome.is_none()
            {
                let message = failure_message(raw);
                let action = if message == tr("shell-live-failed-restart-first") {
                    primary(tr("shell-restart-now"), wrap(LiveMessage::Restart), writes)
                } else if overview.removable_points > 0
                    && (message == tr("shell-live-failed-retention")
                        || message == tr("shell-live-failed-boot-space"))
                {
                    primary(
                        tr("shell-live-prune-action"),
                        wrap(LiveMessage::Prune(true)),
                        writes,
                    )
                } else {
                    secondary(tr("shell-try-again"), retry(), writes)
                };
                (tr("shell-live-failed-title").into(), message, Some(action))
            } else if let Some(Ok(Installed::ReviewChanged)) = &state.outcome
                && available.is_none()
            {
                (
                    tr("shell-live-changed-title").into(),
                    tr("shell-live-changed-detail").into(),
                    Some(secondary(
                        tr("shell-live-review-again"),
                        wrap(LiveMessage::Check),
                        writes,
                    )),
                )
            } else if overview.incomplete
                && !matches!(
                    overview.review,
                    Review::Available { .. } | Review::Metered { .. }
                )
            {
                (
                    tr("shell-runtime-incomplete").into(),
                    overview.damage.map_or_else(
                        || tr("shell-runtime-retry").to_owned(),
                        |d| d.detail().to_owned(),
                    ),
                    Some(primary(
                        tr("shell-try-again"),
                        wrap(LiveMessage::Check),
                        writes,
                    )),
                )
            } else if let Some(damage) = overview.damage
                && !overview.incomplete
                && !matches!(
                    overview.review,
                    Review::Metered { .. } | Review::InsufficientEfiSpace
                )
                && (overview.runtime_action.is_none() || available.is_none())
            {
                (
                    tr("shell-runtime-damaged").into(),
                    damage.detail().into(),
                    Some(primary(
                        tr("shell-runtime-check"),
                        wrap(LiveMessage::Check),
                        writes,
                    )),
                )
            } else if let Some(Ok(Installed::NothingToDo)) = &state.outcome {
                (
                    tr("shell-live-nothing-title").into(),
                    tr("shell-live-nothing-detail").into(),
                    None,
                )
            } else if let Review::Available {
                count,
                removals,
                held,
                download_bytes,
                predicted,
                review_sha256,
                ..
            } = &overview.review
            {
                let mut detail = Vec::new();
                if let Some(damage) = overview.damage.filter(|_| !overview.incomplete) {
                    detail.push(damage.detail().trim_end_matches('.').to_owned());
                }
                if *removals > 0 {
                    detail.push(tr!("shell-live-removals", "count" => *removals));
                }
                detail.extend(held.iter().cloned());
                match download_bytes {
                    Some(0) => detail.push(tr("shell-live-downloaded").to_owned()),
                    Some(bytes) => detail.push(enzimos_shell::disks::size_text(*bytes)),
                    None => {}
                }
                let action = if let Some(digest) = review_sha256 {
                    detail.push(
                        match predicted {
                            Some(Activation::Restart(_)) => tr("shell-live-predict-restart"),
                            Some(Activation::SignOut(_)) => tr("shell-live-predict-sign-out"),
                            None => tr("shell-live-predict-none"),
                        }
                        .to_owned(),
                    );
                    let label = if overview.runtime_action == Some("shell-runtime-install")
                        && *count == 1
                        && *removals == 0
                    {
                        "shell-live-repair"
                    } else {
                        overview.runtime_action.unwrap_or("shell-install-updates")
                    };
                    primary(
                        tr(label),
                        wrap(LiveMessage::Install(digest.clone())),
                        writes,
                    )
                } else {
                    primary(tr("shell-download-only"), wrap(LiveMessage::Check), writes)
                };
                (
                    tr!("shell-live-available-title", "count" => *count),
                    detail.join(" · "),
                    Some(action),
                )
            } else if let Review::Metered {
                count,
                download_bytes,
            } = &overview.review
            {
                let mut detail = Vec::new();
                if let Some(bytes) = download_bytes.filter(|&bytes| bytes > 0) {
                    detail.push(enzimos_shell::disks::size_text(bytes));
                }
                detail.push(tr("shell-live-metered-detail").to_owned());
                (
                    tr!("shell-live-available-title", "count" => *count),
                    detail.join(" · "),
                    Some(primary(
                        tr("shell-live-download"),
                        wrap(LiveMessage::DownloadMetered(download_bytes.unwrap_or(0))),
                        writes,
                    )),
                )
            } else if overview.review == Review::InsufficientEfiSpace {
                (
                    tr("shell-live-efi-space-title").into(),
                    tr("shell-update-refused-efi-space").into(),
                    Some(secondary(
                        tr("shell-try-again"),
                        wrap(LiveMessage::Check),
                        writes,
                    )),
                )
            } else if matches!(state.outcome, Some(Ok(Installed::Applied)))
                || (overview.last == Some(Outcome::Applied) && state.pending.is_none())
            {
                (
                    tr("shell-live-applied-title").into(),
                    tr("shell-live-applied-detail").into(),
                    None,
                )
            } else {
                match &overview.review {
                    Review::UpToDate if stale(overview) => (
                        tr("shell-check-for-updates").into(),
                        when_text(overview.checked, clock).map_or_else(
                            || tr("shell-update-never-checked").to_owned(),
                            |date| tr!("shell-live-last-checked", "date" => date),
                        ),
                        None,
                    ),
                    Review::UpToDate => (
                        tr("shell-live-up-to-date-title").into(),
                        when_text(overview.last_applied, clock).map_or_else(
                            || tr("shell-live-up-to-date-detail").to_owned(),
                            |date| tr!("shell-live-last-updated", "date" => date),
                        ),
                        None,
                    ),
                    Review::Postponed => (
                        tr("shell-live-postponed-title").into(),
                        tr("shell-live-postponed-detail").into(),
                        None,
                    ),
                    Review::Failed => (
                        tr("shell-live-check-failed-title").into(),
                        tr("shell-live-check-failed-detail").into(),
                        Some(secondary(
                            tr("shell-try-again"),
                            wrap(LiveMessage::Check),
                            writes,
                        )),
                    ),
                    _ => (
                        tr("shell-live-not-checked-title").into(),
                        tr("shell-live-not-checked-detail").into(),
                        None,
                    ),
                }
            };
        let mut status = crate::settings_app::settings_row(title)
            .subtitle(subtitle)
            .subtitle_wrap(true);
        if overview.provider == Provider::Host {
            status = status.icon("package");
        }
        if let Some(control) = control {
            status = status.control(control);
        }
        let status = status.into_element();
        if overview.provider == Provider::Managed {
            let status = super::enzimos::marked_row(status);
            if overview.incomplete
                && !overview.recovery_required
                && !overview.preview
                && !overview.restart_required()
                && !overview.running
                && matches!(
                    overview.review,
                    Review::Available { .. } | Review::Metered { .. }
                )
            {
                let mut detail = String::new();
                if let Some(damage) = overview.damage {
                    detail.push_str(damage.detail());
                    detail.push(' ');
                }
                detail.push_str(tr("shell-runtime-unverified"));
                let warning = crate::settings_app::settings_row(tr("shell-runtime-incomplete"))
                    .icon("circle-alert")
                    .subtitle(detail)
                    .subtitle_wrap(true)
                    .control(
                        enz_button(tr("shell-try-again"), wrap(LiveMessage::Check))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("runtime-retry".into())
                            .enabled(writes)
                            .into_element(),
                    )
                    .into_element();
                return column![warning, status].spacing(2).into();
            }
            status
        } else {
            status
        }
    }

    fn live_point_rows<'a>(
        &'a self,
        overview: &'a Overview,
        mut rows: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let state = &self.system.live;
        let clock = self.settings.session.clock_24h;
        let writes = self.system_writes() && !state.busy() && !overview.running;
        if !overview
            .points
            .iter()
            .any(|p| p.state == PointState::Current)
        {
            let restored_from = overview
                .restored
                .as_ref()
                .filter(|restored| !restored.awaiting_keep)
                .and_then(|restored| overview.points.iter().find(|p| p.id == restored.source))
                .and_then(|point| when_text(point.when, clock));
            let detail = match restored_from {
                Some(date) => tr!("shell-live-restored-to", "date" => date),
                None => when_text(overview.last_applied, clock).map_or_else(
                    || tr("shell-live-this-system-detail").to_owned(),
                    |date| tr!("shell-live-last-updated", "date" => date),
                ),
            };
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-live-this-system"))
                    .subtitle(detail)
                    .icon("monitor")
                    .control(self.status_badge(tr("shell-live-state-current"), BadgeTone::Success))
                    .into_element(),
            );
        }
        if overview.points.is_empty() {
            rows = rows.push(self.info_row(
                "history",
                tr("shell-live-no-points"),
                tr("shell-live-no-points-detail"),
            ));
        }
        for point in &overview.points {
            let date = when_text(point.when, clock)
                .unwrap_or_else(|| tr("shell-live-date-unavailable").to_owned());
            let (label, tone) = match point.state {
                PointState::Current => (tr("shell-live-state-current"), BadgeTone::Success),
                PointState::ReadyAfterRestart => (tr("shell-live-state-ready"), BadgeTone::Accent),
                PointState::DidntStart => (tr("shell-live-state-didnt-start"), BadgeTone::Warning),
                PointState::Previous => (tr("shell-live-state-previous"), BadgeTone::Default),
            };
            let open = state.expanded.as_deref() == Some(point.id.as_str());
            let mut controls = row![self.status_badge(label, tone)]
                .spacing(8)
                .align_y(iced::Alignment::Center);
            if point.state != PointState::Current {
                controls = controls.push(
                    enz_button(
                        tr(if open {
                            "shell-live-point-close"
                        } else {
                            "shell-live-point-options"
                        }),
                        wrap(LiveMessage::Expand(Some(point.id.clone()))),
                    )
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id(format!("live-point-{}", point.id).into())
                    .into_element(),
                );
            }
            rows = rows.push(
                crate::settings_app::settings_row(date.clone())
                    .subtitle(point_summary(point))
                    .icon("history")
                    .control(controls)
                    .into_element(),
            );
            if !open {
                continue;
            }
            let working = state.working.as_deref() == Some(point.id.as_str());
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-live-try-title"))
                    .subtitle(tr("shell-live-try-detail"))
                    .subtitle_wrap(true)
                    .icon("play")
                    .control(
                        enz_button(
                            tr("shell-live-try-action"),
                            wrap(LiveMessage::Try(point.id.clone())),
                        )
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id("live-point-try".into())
                        .enabled(writes)
                        .into_element(),
                    )
                    .into_element(),
            );
            if state.confirm_keep.as_deref() == Some(point.id.as_str()) {
                rows = rows.push(
                    crate::settings_app::settings_row(
                        tr!("shell-live-keep-question", "date" => date.clone()),
                    )
                    .subtitle(tr("shell-live-keep-consequence"))
                    .subtitle_wrap(true)
                    .icon("triangle-alert")
                    .into_element(),
                );
                rows = rows.push(
                    row![
                        Space::new().width(iced::Length::Fill),
                        enz_button(tr("shell-cancel"), wrap(LiveMessage::Keep(None)))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("live-keep-cancel".into())
                            .into_element(),
                        enz_button(
                            tr("shell-live-keep-action"),
                            wrap(LiveMessage::KeepConfirmed(point.id.clone()))
                        )
                        .kind(ButtonKind::Primary)
                        .size(ButtonSize::Sm)
                        .id("live-keep-accept".into())
                        .enabled(writes)
                        .into_element(),
                    ]
                    .spacing(8)
                    .padding([4, 12]),
                );
            } else {
                rows = rows.push(
                    crate::settings_app::settings_row(tr("shell-live-keep-title"))
                        .subtitle(tr!("shell-live-keep-detail", "date" => date))
                        .subtitle_wrap(true)
                        .icon("undo-2")
                        .control(
                            enz_button(
                                tr(if working {
                                    "shell-working"
                                } else {
                                    "shell-live-keep-action-ellipsis"
                                }),
                                wrap(LiveMessage::Keep(Some(point.id.clone()))),
                            )
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("live-point-keep".into())
                            .enabled(writes)
                            .into_element(),
                        )
                        .into_element(),
                );
            }
        }
        rows
    }

    pub(super) fn live_updates_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let state = &self.system.live;
        let drivers = || self.drivers_available().then(|| self.drivers_card());
        let overview = match &state.overview {
            Some(Ok(Some(overview))) => overview,
            Some(Ok(None)) => {
                return body
                    .push(
                        self.section_card_for(
                            "updates/install",
                            self.mark_setting(
                                "updates/install",
                                crate::settings_app::settings_row(tr("shell-live-unavailable"))
                                    .icon("circle-alert")
                                    .subtitle(tr("shell-live-unavailable-detail"))
                                    .subtitle_wrap(true)
                                    .into_element(),
                            ),
                        )
                        .title(tr("shell-live-section"))
                        .into_element(),
                    )
                    .extend(drivers())
                    .push(self.firmware_card());
            }
            Some(Err(message)) => {
                return body
                    .push(
                        self.section_card_for(
                            "updates/install",
                            self.mark_setting(
                                "updates/install",
                                crate::settings_app::settings_row(tr(
                                    "shell-could-not-read-these-settings",
                                ))
                                .icon("circle-alert")
                                .subtitle(message.clone())
                                .subtitle_wrap(true)
                                .action(tr("shell-try-again"), wrap(LiveMessage::Refresh))
                                .into_element(),
                            ),
                        )
                        .title(tr("shell-live-section"))
                        .into_element(),
                    )
                    .extend(drivers())
                    .push(self.firmware_card());
            }
            _ => {
                return body
                    .push(
                        self.section_card_for(
                            "updates/install",
                            self.mark_setting("updates/install", self.loading_row()),
                        )
                        .title(tr("shell-live-section"))
                        .into_element(),
                    )
                    .extend(drivers())
                    .push(self.firmware_card());
            }
        };
        let unread = match overview.switching {
            Some(switching) => Some(self.switching_row(switching)),
            None => overview.unread.then(|| self.live_status_row(overview)),
        };
        if let Some(row) = unread {
            return body
                .push(
                    self.section_card_for(
                        "updates/install",
                        column![
                            self.mark_setting("updates/install", row),
                            self.mark_setting("updates/recovery", self.recovery_row())
                        ]
                        .spacing(2),
                    )
                    .title(tr("shell-live-section"))
                    .into_element(),
                )
                .extend(drivers())
                .push(self.firmware_card());
        }
        let clock = self.settings.session.clock_24h;
        let writes = self.system_writes();
        let checked = when_text(state.successful, clock).map_or_else(
            || tr("shell-update-never-checked").to_owned(),
            |date| tr!("shell-live-last-checked", "date" => date),
        );
        let check = self.mark_setting(
            "updates/check",
            crate::settings_app::settings_row(tr("shell-check-for-updates"))
                .icon("refresh-cw")
                .subtitle(checked)
                .subtitle_wrap(true)
                .action(
                    if state.checking {
                        tr("shell-updates-checking")
                    } else {
                        tr("shell-update-check-now")
                    },
                    wrap(LiveMessage::Check),
                )
                .enabled(
                    writes
                        && !state.busy()
                        && !overview.running
                        && !overview.preview
                        && !overview.recovery_required
                        && !overview.restart_required(),
                )
                .into_element(),
        );
        let mut updates = column![check]
            .push(self.live_changed_row(overview))
            .push(self.mark_setting("updates/install", self.live_status_row(overview)))
            .spacing(2);
        // An update replaced Settings itself; services that check their
        // caller's installed executable refuse this process until it restarts.
        if enzimos_shell::system_settings::live_updates::executable_replaced() {
            updates = updates.push(
                crate::settings_app::settings_row(tr("shell-settings-updated-title"))
                    .icon("refresh-cw")
                    .subtitle(tr("shell-settings-restart-detail"))
                    .subtitle_wrap(true)
                    .action(
                        tr("shell-settings-restart"),
                        wrap(LiveMessage::RestartSettings),
                    )
                    .into_element(),
            );
        }
        if let Review::Available {
            count,
            removals,
            packages,
            removed,
            ..
        } = &overview.review
            && (!packages.is_empty() || !removed.is_empty())
            && !overview.running
            && state.install.is_none()
        {
            let open = state.show_packages;
            updates = updates.push(
                crate::settings_app::settings_row(tr("shell-update-package-details"))
                    .icon("package")
                    .disclosure(open, wrap(LiveMessage::ShowPackages(!open)))
                    .into_element(),
            );
            if open {
                for package in removed {
                    updates = updates.push(self.info_row(
                        "minus",
                        package.name.clone(),
                        tr!("shell-update-package-removal", "arg0" => package.version.clone()),
                    ));
                }
                for package in packages {
                    let change = match &package.installed {
                        Some(installed) if *installed != package.version => {
                            format!("{installed} → {}", package.version)
                        }
                        _ => tr!("shell-update-package-target", "arg0" => package.version.clone()),
                    };
                    updates = updates.push(self.info_row("package", package.name.clone(), change));
                }
                let remaining = count
                    .saturating_sub(packages.len() as u64)
                    .saturating_add(removals.saturating_sub(removed.len() as u64));
                if remaining > 0 {
                    updates = updates.push(
                        crate::settings_app::settings_row(
                            tr!("shell-update-package-remaining", "arg0" => remaining),
                        )
                        .into_element(),
                    );
                }
            }
        }
        // Host updates download in their own service, which ignores this choice.
        if overview.provider == Provider::Managed {
            updates = updates.push(self.switch_setting(
                "updates/metered",
                self.settings.metered_updates,
                |on| Parent::Change(enzimos_shell::settings::Change::MeteredUpdates(on)),
            ));
        }
        let mut card = self
            .section_card_for("updates/install", updates)
            .title(tr("shell-live-section"));
        if overview.provider == Provider::Host {
            card = card.description(tr("shell-live-host-description"));
        }
        let mut body = body;
        if let Some(notice) = &state.notice {
            body = body.push(match notice {
                Ok(text) => enz_banner(text.clone())
                    .tone(BannerTone::Info)
                    .into_element(),
                Err(text) => enz_banner(text.clone())
                    .tone(BannerTone::Warning)
                    .into_element(),
            });
        }
        if overview.changes_missing {
            body = body.push(
                enz_banner(tr("shell-live-changes-missing-title"))
                    .body(overview.missing_detail())
                    .tone(BannerTone::Warning)
                    .into_element(),
            );
        }
        // An interrupted update has its own way back.
        if overview.preview && overview.way_back().is_none() {
            let preview_point = overview
                .points
                .iter()
                .find(|point| point.state == PointState::Current);
            let title = preview_point
                .and_then(|point| when_text(point.when, clock))
                .map_or_else(
                    || tr("shell-live-preview-title").to_owned(),
                    |date| tr!("shell-live-preview-title-dated", "date" => date),
                );
            let mut preview_controls = row![].spacing(8).align_y(iced::Alignment::Center);
            if let Some(point) = preview_point {
                preview_controls = preview_controls.push(
                    enz_button(
                        tr("shell-live-keep-action"),
                        wrap(LiveMessage::KeepConfirmed(point.id.clone())),
                    )
                    .kind(ButtonKind::Primary)
                    .size(ButtonSize::Sm)
                    .id("live-preview-keep".into())
                    .enabled(writes && !state.busy())
                    .into_element(),
                );
            }
            preview_controls = preview_controls.push(
                enz_button(
                    tr("shell-live-return-current"),
                    Parent::System(Message::Reboot),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id("live-preview-return".into())
                .enabled(writes && !state.busy())
                .into_element(),
            );
            body = body.push(
                self.section_card_for(
                    "updates/preview",
                    column![
                        enz_banner(title)
                            .body(tr("shell-live-preview-detail"))
                            .tone(BannerTone::Info)
                            .into_element(),
                        row![Space::new().width(iced::Length::Fill), preview_controls]
                            .padding([4, 12]),
                    ]
                    .spacing(8),
                )
                .into_element(),
            );
        }
        body = body.push(card.into_element());
        if overview.provider == Provider::Managed && !overview.depthcharge {
            let mut points = column![].spacing(2);
            if state.confirm_prune && overview.removable_points > 0 && !overview.preview {
                points = points.push(
                    crate::settings_app::settings_row(tr("shell-live-prune-question"))
                        .subtitle(tr!(
                            "shell-live-prune-consequence",
                            "removable" => overview.removable_points
                        ))
                        .subtitle_wrap(true)
                        .icon("triangle-alert")
                        .into_element(),
                );
                points = points.push(
                    row![
                        Space::new().width(iced::Length::Fill),
                        enz_button(tr("shell-cancel"), wrap(LiveMessage::Prune(false)))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("live-prune-cancel".into())
                            .into_element(),
                        enz_button(
                            tr("shell-live-prune-confirm"),
                            wrap(LiveMessage::PruneConfirmed)
                        )
                        .kind(ButtonKind::Primary)
                        .size(ButtonSize::Sm)
                        .id("live-prune-accept".into())
                        .enabled(writes && !state.busy() && !overview.running)
                        .into_element(),
                    ]
                    .spacing(8)
                    .padding([4, 12]),
                );
            }
            if let Some(restored) = overview.restored.as_ref().filter(|r| r.awaiting_keep) {
                let source = overview
                    .points
                    .iter()
                    .find(|point| point.id == restored.source)
                    .and_then(|point| when_text(point.when, clock))
                    .unwrap_or_else(|| tr("shell-live-date-unavailable").to_owned());
                points = points.push(
                    crate::settings_app::settings_row(
                        tr!("shell-live-restored-title", "date" => source),
                    )
                    .subtitle(tr("shell-live-restored-detail"))
                    .subtitle_wrap(true)
                    .icon("history")
                    .control(
                        enz_button(
                            tr("shell-live-keep-action"),
                            wrap(LiveMessage::Confirm(restored.id.clone())),
                        )
                        .kind(ButtonKind::Primary)
                        .size(ButtonSize::Sm)
                        .id("live-restored-keep".into())
                        .enabled(writes && !state.busy())
                        .into_element(),
                    )
                    .into_element(),
                );
            }
            points = self.live_point_rows(overview, points);
            let space = match overview.boot_free {
                Some(bytes) => {
                    tr!("shell-live-space-free", "size" => enzimos_shell::disks::size_text(bytes))
                }
                None => tr("shell-live-space-unknown").to_owned(),
            };
            let mut space_row = crate::settings_app::settings_row(
                tr!("shell-live-keeps", "count" => overview.keep),
            )
            .icon("hard-drive")
            .subtitle(space);
            if overview.removable_points > 0 && !overview.preview && !state.confirm_prune {
                space_row = space_row.control(
                    enz_button(
                        tr("shell-live-prune-action"),
                        wrap(LiveMessage::Prune(true)),
                    )
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id("live-prune-open".into())
                    .enabled(writes && !state.busy() && !overview.running)
                    .into_element(),
                );
            }
            points = points.push(space_row.into_element());
            points = points.push(self.mark_setting("updates/recovery", self.recovery_row()));
            body = body.push(
                self.section_card_for(
                    "updates/generations",
                    self.mark_setting("updates/generations", points),
                )
                .title(tr("shell-live-points-section"))
                .description(tr("shell-live-points-description"))
                .into_element(),
            );
        }
        body.extend(drivers()).push(self.firmware_card())
    }
}

/// Failed reads in a row before a service that an update replaced counts as gone.
const SERVICE_RETURNS: u32 = 30;

/// How long to wait before reading again after `failed` reads in a row while
/// an install's result is unknown: from 2 s, doubling, at most a minute.
fn pending_read_delay(failed: u32) -> std::time::Duration {
    std::time::Duration::from_secs((2u64 << failed.min(5)).min(60))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_app::Store;
    use serde_json::json;

    fn app() -> (SettingsApp, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let mut app =
            SettingsApp::model(Store::at(directory.path().join("settings.json")).unwrap());
        app.live_system_backend();
        (app, directory)
    }

    fn unchecked() -> Overview {
        Overview::managed(&json!({"schema":1,"mode":"managed","preview":false,"stage":null,
            "status":{"interrupted":false},"keep":3,"removable_points":0,"boot_free_bytes":400_000_000u64,
            "review":null,"points":[],"activation":null,"job":null,"restored":null,"repair":null}))
        .unwrap()
    }

    #[tokio::test]
    async fn a_finished_check_unblocks_both_interrupted_providers_despite_clock_skew() {
        for provider in [Provider::Host, Provider::Managed] {
            let (mut app, _dir) = app();
            let status = json!({
                "mode": "managed", "status": {"interrupted": false},
                "job": {"phase": if provider == Provider::Host { "running" } else { "interrupted" },
                        "boot_id": std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap().trim(),
                        "utc_seconds": 200, "review_sha256": "a".repeat(64)},
                "review": {"status": "available", "count": 1, "removal_count": 0,
                           "checked_seconds": 100, "review_sha256": "a".repeat(64)}
            });
            let view = match provider {
                Provider::Host => Overview::host(&status),
                Provider::Managed => Overview::managed(&status).unwrap(),
            };
            assert_eq!(view.last, Some(Outcome::Interrupted));
            app.system.live.overview = Some(Ok(Some(view.clone())));
            let can_install = |app: &SettingsApp| {
                labels(app.live_status_row(&view))
                    .iter()
                    .any(|label| label.contains(tr("shell-install-updates")))
            };
            assert!(!can_install(&app));
            let _ = app.live_message(LiveMessage::Checked(Ok(())));
            assert!(can_install(&app));
        }
    }

    #[tokio::test]
    async fn a_new_review_replaces_the_failed_install_action() {
        let (mut app, _dir) = app();
        let view = Overview::managed(&json!({
            "mode":"managed", "status":{"interrupted":false},
            "job":{"phase":"failed", "result":"failed", "review_sha256":"a".repeat(64),
                   "boot_id":std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap().trim()},
            "review":{"status":"available","count":1,"removal_count":1,"held":["consumer"],
                      "held_removals":["consumer"],"review_sha256":"b".repeat(64)}
        })).unwrap();
        app.system.live.install_review = Some("a".repeat(64));
        for error in [None, Some(Err("Old error".into()))] {
            app.system.live.outcome = error;
            let row = labels(app.live_status_row(&view));
            assert!(row.iter().any(|label| label.contains("consumer")));
            assert!(
                row.iter()
                    .any(|label| label.contains(tr("shell-install-updates")))
            );
            assert!(
                !row.iter()
                    .any(|label| label.contains(tr("shell-try-again")))
            );
        }
    }

    #[tokio::test]
    async fn a_changed_list_says_why_nothing_was_installed() {
        let (mut app, _dir) = app();
        let view = Overview::managed(&json!({
            "mode": "managed", "status": {"interrupted": false},
            "job": {"phase": "failed", "result": "review-changed", "utc_seconds": 200,
                    "boot_id": std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap().trim(),
                    "review_sha256": "a".repeat(64)},
            "review": {"status": "available", "count": 1, "removal_count": 0,
                       "checked_seconds": 300, "review_sha256": "b".repeat(64)}
        }))
        .unwrap();
        app.system.live.overview = Some(Ok(Some(view.clone())));
        let _ = app.live_message(LiveMessage::Installed(Ok(Installed::ReviewChanged), None));
        assert!(app.system.live.checking);
        let _ = app.live_message(LiveMessage::Checked(Ok(())));
        assert!(
            labels(app.live_changed_row(&view).unwrap())
                .iter()
                .any(|label| label.contains(tr("shell-live-changed-detail")))
        );
        assert!(
            labels(app.live_status_row(&view))
                .iter()
                .any(|label| label.contains(tr("shell-install-updates")))
        );
        app.system.live.check_error = Some("No connection".into());
        assert!(app.live_changed_row(&view).is_some());
        let shown = labels(app.live_status_row(&view));
        assert!(shown.iter().any(|label| label.contains("No connection")));
        assert!(
            !shown
                .iter()
                .any(|label| label.contains(tr("shell-install-updates")))
        );
        let _ = app.live_message(LiveMessage::Install("b".repeat(64)));
        assert!(!app.system.live.changed);
    }

    #[tokio::test]
    async fn opening_updates_checks_an_old_review_only_once() {
        let (mut app, _dir) = app();
        app.page = Category::Updates;
        app.system.live.check_on_open = true;
        let mut view = unchecked();
        view.checked = Some(chrono::Utc::now().timestamp() - 86401);
        view.review = Review::UpToDate;
        assert!(
            !labels(app.live_status_row(&view))
                .iter()
                .any(|label| label.contains(tr("shell-live-up-to-date-title")))
        );
        let read = || Box::new((Some(Ok(view.clone())), None));
        let _ = app.live_message(LiveMessage::Read(app.system.live.epoch, read()));
        assert!(app.system.live.checking);
        let _ = app.live_message(LiveMessage::Checked(Err("offline".into())));
        let _ = app.live_message(LiveMessage::Read(app.system.live.epoch, read()));
        assert!(!app.system.live.checking);
    }

    #[tokio::test]
    async fn busy_update_check_retries_until_the_page_is_left() {
        let (mut app, _dir) = app();
        app.page = Category::Updates;
        app.system.live.overview = Some(Ok(Some(unchecked())));
        let _ = app.live_message(LiveMessage::DownloadMetered(512));
        let _ = app.live_message(LiveMessage::Waiting(Waiting::Service));
        let _ = app.live_message(LiveMessage::RetryCheck);
        assert!(app.system.live.checking && app.system.live.download_metered == Some(512));
        assert!(app.system.live.check_error.is_none());
        app.page = Category::Backups;
        let _ = app.live_message(LiveMessage::RetryCheck);
        assert!(!app.system.live.checking && app.system.live.download_metered.is_none());
        assert!(app.system.live.waiting.is_none());
    }

    fn labels(element: Element<'_, Parent>) -> Vec<String> {
        use enzui_core::collect::SemanticsCollector;
        use iced::advanced::{
            layout::{Limits, Measure as _},
            renderer,
            widget::Tree,
        };
        use iced::{Rectangle, Size};
        let renderer =
            iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
                renderer::Settings::default(),
                Some("tiny-skia"),
            ))
            .unwrap();
        let size = Size::new(900.0, 2000.0);
        let mut element = element;
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        tree.diff(&mut *widget);
        let node = widget.measure_snapshot(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
        let mut semantics = SemanticsCollector::new();
        widget.operate(
            &mut tree,
            iced::advanced::Layout::of(&node),
            &Rectangle::with_size(size),
            &renderer,
            &mut semantics,
        );
        semantics
            .collected()
            .iter()
            .filter_map(|node| node.semantics.label.clone())
            .collect()
    }

    #[test]
    fn incomplete_runtime_keeps_the_ordinary_update_and_retry_visible() {
        let (app, _directory) = app();
        for damaged in [json!(["enzimos-desktop-runtime"]), json!([])] {
            let view = Overview::managed(&json!({"schema":1,"mode":"managed","preview":false,
                "status":{"interrupted":false},"points":[],
                "runtime":{"damaged":damaged,"unverified":["enzimos-native-runtime"]},
                "review":{"status":"available","count":1,"removal_count":0,"review_sha256":"b".repeat(64)}})).unwrap();
            let mut unsafe_view = view.clone();
            unsafe_view.recovery_required = true;
            let unsafe_labels = labels(app.live_status_row(&unsafe_view));
            assert!(
                !unsafe_labels
                    .iter()
                    .any(|label| label.contains(tr("shell-install-updates")))
            );
            let rendered = labels(app.live_status_row(&view));
            for key in [
                "shell-install-updates",
                "shell-runtime-incomplete",
                "shell-try-again",
            ] {
                assert!(
                    rendered.iter().any(|label| label.contains(tr(key))),
                    "{key}: {rendered:?}"
                );
            }
            assert!(
                !rendered
                    .iter()
                    .any(|label| label.contains(tr("shell-runtime-check")))
            );
        }
    }

    #[test]
    fn pending_restart_preempts_install_and_success_survives_a_stale_poll() {
        let (mut app, _directory) = app();
        let mut view = unchecked();
        view.review = Review::Available {
            count: 1,
            removals: 0,
            held: vec![],
            download_bytes: None,
            packages: vec![],
            removed: vec![],
            review_sha256: Some("a".repeat(64)),
            predicted: None,
        };
        view.activation = Some(Activation::Restart(vec![]));
        let pending = labels(app.live_status_row(&view));
        assert!(
            pending
                .iter()
                .any(|label| label.contains(tr("shell-live-failed-restart-first"))),
            "{pending:?}"
        );
        assert!(
            pending
                .iter()
                .any(|label| label.contains(tr("shell-restart-now")))
        );
        view.running = true;
        view.progress = Progress::staged(&json!("downloading"));
        app.system.live.overview = Some(Ok(Some(view.clone())));
        let old = app.system.live.epoch;
        let _ = app.live_message(LiveMessage::Installed(Ok(Installed::AppliedRestart), None));
        let _ = app.live_message(LiveMessage::Read(old, Box::new((Some(Ok(view)), None))));
        let Some(Ok(Some(current))) = &app.system.live.overview else {
            panic!()
        };
        assert!(!current.running);
        let done = labels(app.live_status_row(current));
        assert!(
            done.iter()
                .any(|label| label.contains(tr("shell-live-restart-title"))),
            "{done:?}"
        );
        assert!(
            !done
                .iter()
                .any(|label| label.contains(tr("shell-live-stage-downloading")))
        );
    }

    #[test]
    fn an_earlier_success_is_not_shown_while_an_install_is_unconfirmed() {
        let (mut app, _directory) = app();
        let mut view = unchecked();
        view.last = Some(Outcome::Applied);
        app.system.live.overview = Some(Ok(Some(view.clone())));
        let pending = PendingInstall::new("request-b", &"a".repeat(64), 100);
        let uncertain = enzimos_shell::system_settings::enzimos::Refusal::Uncertain.message();
        let _ = app.live_message(LiveMessage::Installed(Err(uncertain), Some(pending)));
        let read = |app: &mut SettingsApp, overview: Option<Result<Overview, String>>| {
            let epoch = app.system.live.epoch;
            let _ = app.live_message(LiveMessage::Read(epoch, Box::new((overview, None))));
        };
        let applied = |app: &SettingsApp, view: &Overview| {
            labels(app.live_status_row(view))
                .iter()
                .any(|label| label.contains(tr("shell-live-applied-title")))
        };
        read(&mut app, None);
        let _ = app.live_message(LiveMessage::Check);
        let _ = app.live_message(LiveMessage::Checked(Ok(())));
        assert!(!applied(&app, &view));
        let receipt = |id: &str| {
            json!({"request_id":id,"review_sha256":"a".repeat(64),"phase":"complete",
                "result":"applied","utc_seconds":200})
        };
        let mut earlier = view.clone();
        earlier.receipt = receipt("request-a");
        read(&mut app, Some(Ok(earlier.clone())));
        assert!(!applied(&app, &earlier));
        let mut own = view;
        own.receipt = receipt("request-b");
        read(&mut app, Some(Ok(own.clone())));
        assert!(applied(&app, &own));
    }

    #[test]
    fn a_failed_retry_keeps_the_earlier_install_pending() {
        let (mut app, _directory) = app();
        let mut view = unchecked();
        view.last = Some(Outcome::Applied);
        view.review = Review::UpToDate;
        app.system.live.overview = Some(Ok(Some(view.clone())));
        let pending = PendingInstall::new("request-b", &"a".repeat(64), 100);
        let uncertain = enzimos_shell::system_settings::enzimos::Refusal::Uncertain.message();
        let _ = app.live_message(LiveMessage::Installed(Err(uncertain), Some(pending)));
        let _ = app.live_message(LiveMessage::Installed(Err("not planned".into()), None));
        let _ = app.live_message(LiveMessage::Check);
        let _ = app.live_message(LiveMessage::Checked(Ok(())));
        let receipt = |id: &str| {
            json!({"request_id":id,"review_sha256":"a".repeat(64),"phase":"complete",
                "result":"applied","utc_seconds":200})
        };
        let applied = |app: &SettingsApp, view: &Overview| {
            labels(app.live_status_row(view))
                .iter()
                .any(|label| label.contains(tr("shell-live-applied-title")))
        };
        let mut earlier = view.clone();
        earlier.receipt = receipt("request-a");
        let epoch = app.system.live.epoch;
        let _ = app.live_message(LiveMessage::Read(
            epoch,
            Box::new((Some(Ok(earlier.clone())), None)),
        ));
        assert!(!applied(&app, &earlier));
        let mut own = view;
        own.receipt = receipt("request-b");
        let epoch = app.system.live.epoch;
        let _ = app.live_message(LiveMessage::Read(
            epoch,
            Box::new((Some(Ok(own.clone())), None)),
        ));
        assert!(applied(&app, &own));
    }
}
