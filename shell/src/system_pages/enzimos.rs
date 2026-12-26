use super::*;
use enzimos_shell::i18n::tr;
use enzimos_shell::system_settings::enzimos::{RecoveryJob, RecoveryPreparation, RollingUpdate};
use enzimos_shell::system_settings::{Backed, LongJob};
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use iced::widget::{Space, column};

impl SettingsApp {
    pub(super) fn enzimos_placeholder<'a, T>(
        &self,
        reading: Option<&Backed<T>>,
        routes: &[&'static str],
    ) -> Element<'a, Parent> {
        let first = match reading {
            None => self.loading_row(),
            Some(Backed::Missing) => self.info_row(
                "info",
                tr("shell-not-available-on-this-system"),
                tr("shell-these-settings-come-from-the-enzimos-system-service"),
            ),
            Some(Backed::Refused(message)) => self.backups_unread_row(
                "circle-alert",
                tr("shell-could-not-read-these-settings"),
                message.clone(),
            ),
            Some(Backed::Ready(_)) => Space::new().into(),
        };
        let mut rows = column![self.mark_setting(routes[0], first)].spacing(2);
        for route in &routes[1..] {
            rows = rows.push(self.mark_setting(route, Space::new()));
        }
        rows.into()
    }
    pub(super) fn job_row<'a>(
        &self,
        job: LongJob,
        title: &'static str,
        idle: &'static str,
        start: &'static str,
        rolling: Option<&RollingUpdate>,
    ) -> Element<'a, Parent> {
        let state = self.system.jobs.get(&job);
        let writes = self.system_writes();
        let available = match rolling {
            Some(RollingUpdate::Available {
                count,
                removals,
                review_sha256,
                migration,
                ..
            }) => {
                let summary = if let Some(review) = migration {
                    tr!("shell-rolling-migration-review",
                        "arg0" => review.iso.clone(), "arg1" => *count, "arg2" => *removals,
                        "arg3" => review.overwrites, "arg4" => review.retired,
                        "arg5" => review.preserved)
                } else if *removals == 0 {
                    tr!("shell-rolling-updates-available", "arg0" => *count)
                } else {
                    tr!("shell-rolling-update-changes", "arg0" => *count, "arg1" => *removals)
                };
                Some((
                    format!(
                        "{}. {}",
                        summary.trim_end_matches('.'),
                        tr("shell-update-restart-after-install")
                    ),
                    Parent::System(Message::StartJob(job, Some(review_sha256.clone()))),
                ))
            }
            _ => None,
        };
        let start = if matches!(
            rolling,
            Some(RollingUpdate::Available {
                migration: Some(_),
                ..
            })
        ) {
            tr("shell-rolling-migration-start")
        } else {
            start
        };
        let running = JobState::Running;
        let state = if job == LongJob::InstallUpdates && rolling == Some(&RollingUpdate::InProgress)
        {
            Some(&running)
        } else {
            state
        };
        let (subtitle, button): (String, Option<(&str, Parent, bool)>) = match (job, state) {
            (_, Some(JobState::Preparing)) => (tr("shell-update-preparing-review").into(), None),
            (_, Some(JobState::AwaitingApproval)) => (
                available
                    .as_ref()
                    .map_or_else(|| idle.into(), |(summary, _)| summary.clone()),
                None,
            ),
            (_, Some(JobState::Running)) => (
                match job {
                    LongJob::InstallUpdates => {
                        tr("shell-installing-you-can-keep-working-this-can-take-several-minutes")
                            .into()
                    }
                    LongJob::BackupNow => tr("shell-backing-up-you-can-keep-working").into(),
                    LongJob::RetryRecovery => tr("shell-recovery-image-is-being-prepared").into(),
                    LongJob::RecoverUpdate => tr("shell-update-cleaning-up").into(),
                },
                None,
            ),
            (LongJob::InstallUpdates, _) if rolling == Some(&RollingUpdate::Restart) => (
                tr("shell-the-update-is-installed-as-a-new-version-restart-to-start-using-it")
                    .into(),
                Some((
                    tr("shell-restart-now"),
                    Parent::System(Message::Reboot),
                    writes,
                )),
            ),
            (LongJob::InstallUpdates, _) if rolling == Some(&RollingUpdate::ManualTrial) => (
                tr("shell-rolling-update-manual-boot").into(),
                Some((
                    tr("shell-restart-now"),
                    Parent::System(Message::Reboot),
                    writes,
                )),
            ),
            (LongJob::InstallUpdates, _) if rolling == Some(&RollingUpdate::Postponed) => {
                (tr("shell-rolling-update-postponed").into(), None)
            }
            (LongJob::InstallUpdates, Some(JobState::Done(Ok(false)))) if rolling.is_none() => (
                tr("shell-enzimos-is-up-to-date").into(),
                Some((
                    tr("shell-check-again"),
                    Parent::System(Message::StartJob(job, None)),
                    writes,
                )),
            ),
            (LongJob::InstallUpdates, Some(JobState::Done(Ok(true)))) => (
                tr("shell-the-update-is-installed-as-a-new-version-restart-to-start-using-it")
                    .into(),
                Some((
                    tr("shell-restart-now"),
                    Parent::System(Message::Reboot),
                    writes,
                )),
            ),
            (LongJob::RetryRecovery, Some(JobState::Done(Ok(true)))) => {
                (tr("shell-recovery-image-is-ready").into(), None)
            }
            (LongJob::RecoverUpdate, Some(JobState::Done(Ok(_)))) => {
                (tr("shell-update-cleaned-up").into(), None)
            }
            (LongJob::BackupNow, Some(JobState::Done(Ok(_)))) => (
                tr("shell-the-backup-finished").into(),
                Some((start, Parent::System(Message::StartJob(job, None)), writes)),
            ),
            (_, Some(JobState::Done(Err(error)))) => match available {
                Some((summary, install)) => {
                    (format!("{error} {summary}"), Some((start, install, writes)))
                }
                None if rolling.is_none() => (
                    error.clone(),
                    Some((
                        tr("shell-try-again"),
                        Parent::System(Message::StartJob(job, None)),
                        writes,
                    )),
                ),
                None => (error.clone(), None),
            },
            (LongJob::InstallUpdates, _) if rolling == Some(&RollingUpdate::Current) => {
                (tr("shell-enzimos-is-up-to-date").into(), None)
            }
            (_, None | Some(JobState::Done(Ok(false)))) => match (rolling, available) {
                (_, Some((summary, install))) => (summary, Some((start, install, writes))),
                (Some(RollingUpdate::Failed(message)), _) => (
                    enzimos_shell::system_settings::enzimos::update_refusal_message(message)
                        .unwrap_or_else(|| tr("shell-rolling-update-check-failed"))
                        .into(),
                    None,
                ),
                (Some(RollingUpdate::Waiting), _) => {
                    (tr("shell-rolling-update-waiting-for-check").into(), None)
                }
                _ => (
                    idle.into(),
                    Some((start, Parent::System(Message::StartJob(job, None)), writes)),
                ),
            },
        };
        let mut row = crate::settings_app::settings_row(title).subtitle(subtitle);
        row = match job {
            LongJob::BackupNow => row.icon("hard-drive-upload"),
            LongJob::RetryRecovery | LongJob::RecoverUpdate => row.icon("life-buoy"),
            LongJob::InstallUpdates => row,
        };
        match button {
            Some((label, message, enabled)) => {
                let refreshing = job == LongJob::InstallUpdates
                    && self.system.checking_updates
                    && matches!(&message, Parent::System(Message::StartJob(..)));
                row = row.control(
                    enz_button(label, message)
                        .kind(if label == enzimos_shell::i18n::tr("shell-restart-now") {
                            ButtonKind::Primary
                        } else {
                            ButtonKind::Secondary
                        })
                        .size(ButtonSize::Sm)
                        .id(format!("enzimos-job-{job:?}").into())
                        .enabled(enabled && !refreshing)
                        .into_element(),
                );
            }
            None if matches!(state, Some(JobState::AwaitingApproval)) => {
                row = row.control(self.status_badge(
                    tr("shell-update-awaiting-administrator-approval"),
                    BadgeTone::Accent,
                ));
            }
            None if job == LongJob::BackupNow && matches!(state, Some(JobState::Running)) => {
                row = row.control(self.status_badge(tr("shell-working"), BadgeTone::Accent));
            }
            None => {}
        }
        if job == LongJob::InstallUpdates {
            return marked_row(row.into_element());
        }
        row.into_element()
    }
    pub(super) fn updates_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        self.live_updates_page(body)
    }
    /// The independent recovery image: whether it is ready, being prepared or
    /// needs another attempt.
    pub(super) fn recovery_row<'a>(&self) -> Element<'a, Parent> {
        let ready = || {
            crate::settings_app::settings_row(tr("shell-live-recovery-title"))
                .subtitle(tr("shell-live-recovery-detail"))
                .subtitle_wrap(true)
                .icon("life-buoy")
                .into_element()
        };
        let Some(Reading::Updates(Backed::Ready(state))) = self.reading(Panel::Updates) else {
            return ready();
        };
        let preparing = state.recovery_job.is_some_and(RecoveryJob::is_active);
        if (!preparing && state.recovery_preparation == RecoveryPreparation::Retryable)
            || self
                .system
                .jobs
                .get(&LongJob::RetryRecovery)
                .is_some_and(JobState::is_active)
        {
            self.job_row(
                LongJob::RetryRecovery,
                tr("shell-recovery-preparation-interrupted"),
                tr("shell-retry-recovery-preparation-description"),
                tr("shell-retry-recovery-preparation"),
                None,
            )
        } else if !preparing && state.recovery_preparation == RecoveryPreparation::Interrupted {
            self.info_row(
                "life-buoy",
                tr("shell-recovery-preparation-interrupted"),
                tr("shell-recovery-preparation-review-required"),
            )
        } else if state.recovery_job == Some(RecoveryJob::PublicationFailed) {
            self.info_row(
                "circle-alert",
                tr("shell-recovery-environment-publication-failed"),
                tr("shell-recovery-environment-may-be-unavailable-at-startup"),
            )
        } else if state.recovery_job == Some(RecoveryJob::NoSpace) {
            self.info_row(
                "circle-alert",
                tr("shell-recovery-environment-not-updated-no-space"),
                tr("shell-recovery-environment-may-be-unavailable-at-startup"),
            )
        } else if state.recovery_job == Some(RecoveryJob::PublishEnvironment) {
            self.info_row(
                "life-buoy",
                tr("shell-recovery-environment-is-being-published"),
                tr("shell-updates-wait-until-it-is-ready"),
            )
        } else if state.recovery_images_ready && !preparing {
            ready()
        } else {
            self.info_row(
                "life-buoy",
                tr("shell-recovery-image-is-being-prepared"),
                tr("shell-updates-wait-until-it-is-ready"),
            )
        }
    }
}

pub(super) fn marked_row<'a>(row: Element<'a, Parent>) -> Element<'a, Parent> {
    let tokens = crate::settings_app::settings_row_tokens();
    iced::widget::row![
        iced::widget::container(
            iced::widget::container(
                enzimos_shell::brand::mark(tokens.icon_size + 2.0).into_element()
            )
            .center_x(tokens.icon_slot)
        )
        .padding(iced::Padding::ZERO.left(tokens.padding_x)),
        row
    ]
    .align_y(iced::Alignment::Center)
    .into()
}
