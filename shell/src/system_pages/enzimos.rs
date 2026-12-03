use super::*;
use enzui_shell::i18n::tr;
use enzui_shell::system_settings::enzimos::{RecoveryJob, RecoveryPreparation, UpdateRecovery};
use enzui_shell::system_settings::{
    Backed, LongJob,
    enzimos::{RollingUpdate, SystemState},
};
use enzui_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use iced::widget::{Space, column};

fn generation_title(generation: &enzui_shell::system_settings::enzimos::Generation) -> String {
    if generation.kernels.is_empty() {
        return generation.name.clone();
    }
    let kernel = generation
        .kernels
        .iter()
        .find(|kernel| *kernel == "linux")
        .unwrap_or(&generation.kernels[0]);
    format!("enzimOS {} {kernel}", generation.name)
}

/// What a version's boot state means to the person choosing between them.
fn generation_detail(state: &str, current: bool) -> String {
    match state {
        "booted" => tr("shell-the-version-you-are-using").to_owned(),
        "fallback" => tr("shell-kept-in-case-the-newer-one-has-problems").to_owned(),
        "selected" if !current => tr("shell-starts-after-the-next-restart").to_owned(),
        _ if current => tr("shell-the-version-you-are-using").to_owned(),
        other => other.replace(['-', '_'], " "),
    }
}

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
            Some(Backed::Refused(message)) => self.info_row(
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
                    enzui_shell::system_settings::enzimos::update_refusal_message(message)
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
                        .kind(if label == enzui_shell::i18n::tr("shell-restart-now") {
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
    fn generation_rows<'a>(&self, state: &SystemState) -> Element<'a, Parent> {
        let mut rows = column![].spacing(2);
        if state.generations.is_empty() {
            rows = rows.push(self.info_row(
                "package",
                tr("shell-the-initial-installation"),
                tr("shell-no-updates-have-been-installed-yet"),
            ));
        }
        let mut generations = state.generations.clone();
        generations.sort_by_key(|g| std::cmp::Reverse(g.ordinal));
        for generation in generations {
            let current = state.current_generation.as_deref() == Some(generation.name.as_str());
            let mut badges = iced::widget::row![].spacing(6);
            if current {
                badges = badges.push(self.status_badge(tr("shell-in-use"), BadgeTone::Success));
            }
            if !generation.confirmed {
                badges = badges
                    .push(self.status_badge(tr("shell-not-confirmed-yet"), BadgeTone::Warning));
            }
            let detail = generation_detail(&generation.state, current);
            let detail = if generation.ordinal > 0 {
                let version = tr!("shell-version-number", "arg0" => generation.ordinal.to_string());
                format!("{version} · {detail}")
            } else {
                detail
            };
            rows = rows.push(
                crate::settings_app::settings_row(generation_title(&generation))
                    .subtitle(detail)
                    .icon("package")
                    .control(badges)
                    .into_element(),
            );
        }
        rows.into()
    }
    pub(super) fn updates_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        if self.system.live.replaces_legacy() {
            return self.live_updates_page(body);
        }
        let reading = match self.reading(Panel::Updates) {
            Some(Reading::Updates(r)) => Some(r),
            _ => None,
        };
        let Some(Backed::Ready(state)) = &reading else {
            let routes = ["updates/install", "updates/generations", "updates/recovery"];
            return body
                .push(
                    self.section_card_for(
                        "updates/install",
                        self.enzimos_placeholder(reading.as_ref(), &routes),
                    )
                    .title(tr("shell-enzimos-section"))
                    .into_element(),
                )
                .push(self.firmware_card());
        };
        let last_check = state.last_update_check.map(|when| {
            let when = when.with_timezone(&chrono::Local);
            let date = enzui_shell::i18n::date(when.date_naive(), false);
            enzui_shell::tr!("shell-update-last-checked", "date" => date, "time" => enzui_shell::i18n::time(&when, self.settings.session.clock_24h))
        });
        let preparing = state.recovery_job.is_some_and(RecoveryJob::is_active);
        let installing = state.rolling_update == Some(RollingUpdate::InProgress);
        let detail = if preparing {
            tr("shell-updates-wait-until-it-is-ready").into()
        } else {
            match &self.system.update_check {
                Some(Err(message)) => message.clone(),
                _ => last_check.unwrap_or_else(|| tr("shell-update-never-checked").into()),
            }
        };
        let checking = self.system.checking_updates;
        let check = self.mark_setting(
            "updates/check",
            crate::settings_app::settings_row(tr("shell-check-for-updates"))
                .icon("refresh-cw")
                .subtitle(detail)
                .action(
                    if checking {
                        tr("shell-updates-checking")
                    } else {
                        tr("shell-update-check-now")
                    },
                    Parent::System(Message::CheckUpdates),
                )
                .enabled(
                    self.system_writes()
                        && !checking
                        && !preparing
                        && !installing
                        && !self
                            .system
                            .jobs
                            .get(&LongJob::InstallUpdates)
                            .is_some_and(JobState::is_active),
                )
                .into_element(),
        );
        let install = self.mark_setting(
            "updates/install",
            if preparing && !installing && !self.system.jobs.get(&LongJob::InstallUpdates).is_some_and(JobState::is_active) {
                self.info_row(
                    "package",
                    tr("shell-update-enzimos"),
                    tr("shell-updates-wait-until-it-is-ready"),
                )
            } else {
                self.job_row(
                LongJob::InstallUpdates,
                tr("shell-update-enzimos"),
                tr("shell-installs-the-latest-enzimos-as-a-new-version-the-current-one-stays-available"),
                tr("shell-install-updates"),
                    state.rolling_update.as_ref(),
                )
            },
        );
        let mut updates = column![check, install].spacing(2);
        let recovering = self.system.jobs.get(&LongJob::RecoverUpdate);
        if !installing
            && (matches!(
                state.update_recovery,
                UpdateRecovery::Recoverable | UpdateRecovery::BootFiles
            ) || recovering.is_some())
        {
            let (title, detail) = match state.update_recovery {
                UpdateRecovery::Recoverable => (
                    "shell-update-interrupted",
                    "shell-update-interrupted-description",
                ),
                _ => (
                    "shell-boot-files-cleanup",
                    "shell-boot-files-cleanup-description",
                ),
            };
            updates = updates.push(self.job_row(
                LongJob::RecoverUpdate,
                tr(title),
                tr(detail),
                tr("shell-update-clean-up"),
                None,
            ));
        } else if !installing && state.update_recovery == UpdateRecovery::ReviewRequired {
            updates = updates.push(self.info_row(
                "life-buoy",
                tr("shell-update-interrupted"),
                tr("shell-update-interrupted-review"),
            ));
        }
        if let Some(RollingUpdate::Available {
            count,
            removals,
            packages,
            removed_packages,
            ..
        }) = &state.rolling_update
            && (!packages.is_empty() || !removed_packages.is_empty())
        {
            let open = self.system.show_update_packages;
            updates = updates.push(
                crate::settings_app::settings_row(tr("shell-update-package-details"))
                    .icon("package")
                    .action(
                        tr(if open {
                            "shell-update-hide-packages"
                        } else {
                            "shell-update-show-packages"
                        }),
                        Parent::System(Message::ShowUpdatePackages(!open)),
                    )
                    .into_element(),
            );
            if open {
                for package in removed_packages {
                    updates = updates.push(self.info_row(
                        "minus",
                        package.name.clone(),
                        tr!("shell-update-package-removal", "arg0" => package.version.clone()),
                    ));
                }
                for package in packages {
                    updates = updates.push(self.info_row(
                        "package",
                        package.name.clone(),
                        tr!("shell-update-package-target", "arg0" => package.version.clone()),
                    ));
                }
                let remaining = count
                    .saturating_sub(packages.len() as u64)
                    .saturating_add(removals.saturating_sub(removed_packages.len() as u64));
                if remaining > 0 {
                    updates = updates.push(
                        crate::settings_app::settings_row(tr!(
                            "shell-update-package-remaining", "arg0" => remaining
                        ))
                        .into_element(),
                    );
                }
            }
        }
        let recovery = self.mark_setting(
            "updates/recovery",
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
            } else if state.recovery_job == Some(RecoveryJob::PublishEnvironment) {
                self.info_row(
                    "life-buoy",
                    tr("shell-recovery-environment-is-being-published"),
                    tr("shell-updates-wait-until-it-is-ready"),
                )
            } else if state.recovery_images_ready && !preparing {
                self.info_row(
                    "life-buoy",
                    tr("shell-recovery-image-is-ready"),
                    tr("shell-it-can-repair-this-system-if-an-update-goes-wrong"),
                )
            } else {
                self.info_row(
                    "life-buoy",
                    tr("shell-recovery-image-is-being-prepared"),
                    tr("shell-updates-wait-until-it-is-ready"),
                )
            },
        );
        body.push(
            self.section_card_for("updates/install", updates)
                .title(tr("shell-enzimos-section"))
                .into_element(),
        )
            .push(
                self.section_card_for("updates/generations", column![self.mark_setting("updates/generations", self.generation_rows(state)), recovery].spacing(2))
                    .title(tr("shell-versions"))
                    .description(tr("shell-each-update-is-a-separate-version-of-the-system-so-an-earlier-one-can-be-sta"))
                    .into_element(),
            )
            .push(self.firmware_card())
    }
}

pub(super) fn marked_row<'a>(row: Element<'a, Parent>) -> Element<'a, Parent> {
    let tokens = crate::settings_app::settings_row_tokens();
    iced::widget::row![
        iced::widget::container(
            iced::widget::container(
                enzui_shell::brand::mark(tokens.icon_size + 2.0).into_element()
            )
            .center_x(tokens.icon_slot)
        )
        .padding(iced::Padding::ZERO.left(tokens.padding_x)),
        row
    ]
    .align_y(iced::Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzui_shell::system_settings::enzimos::Generation;

    #[test]
    fn restore_point_uses_the_retained_boot_menu_title() {
        let generation = Generation {
            name: "old-api-0123456789abcdef0123456789abcdef".into(),
            ordinal: 1,
            kernels: vec!["linux-lts".into(), "linux".into()],
            ..Generation::default()
        };
        assert_eq!(
            generation_title(&generation),
            "enzimOS old-api-0123456789abcdef0123456789abcdef linux"
        );
    }
}
