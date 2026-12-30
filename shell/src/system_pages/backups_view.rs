use super::*;
use crate::settings_app::row_form::{OpenForm, RowForm, form_row};
use iced::widget::column;

impl SettingsApp {
    fn backups_overview<'a>(&self, safety: &Safety) -> Element<'a, Parent> {
        let now = chrono::Local::now();
        let job = self.system.jobs.get(&LongJob::BackupNow);
        let running = matches!(job, Some(JobState::Running)) || safety.running.is_some();
        let (icon, title, subtitle, badge) = if !safety.destination() {
            (
                "shield-alert",
                tr("shell-backups-are-not-set-up").to_owned(),
                if let Some(error) = &safety.history_error {
                    error.clone()
                } else if safety.home_history {
                    tr("shell-home-history-keeps-earlier-versions-on-this-computer-but-a-backup-on-another").to_owned()
                } else {
                    tr("shell-nothing-is-kept-anywhere-else-turn-on-home-history-and-add-a-backup-drive").to_owned()
                },
                Some((tr("shell-not-protected"), BadgeTone::Warning)),
            )
        } else if safety.share_only() && !safety.can_back_up() && !running {
            (
                "shield-alert",
                if safety.primary_reported {
                    tr("shell-share-not-ready")
                } else {
                    tr("shell-backups-need-a-drive")
                }
                .to_owned(),
                if safety.primary_reported {
                    tr("shell-share-not-ready-detail")
                } else {
                    tr("shell-backups-need-a-drive-detail")
                }
                .to_owned(),
                Some((tr("shell-not-protected"), BadgeTone::Warning)),
            )
        } else if safety.waiting_for_drive() && !running {
            let drive = safety
                .destination_label
                .clone()
                .unwrap_or_else(|| tr("shell-the-backup-drive").into());
            let since = safety
                .last_success
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|d| when(&d.to_rfc3339(), now));
            (
                "plug",
                tr!("shell-connect-to-back-up", "arg0" => drive),
                match since {
                    Some(since) => tr!("shell-waiting-for-drive-since", "arg0" => since),
                    None => tr("shell-waiting-for-drive").to_owned(),
                },
                Some((tr("shell-waiting-badge"), BadgeTone::Warning)),
            )
        } else if safety.failed_since_success() && !running {
            (
                "shield-x",
                tr("shell-the-last-backup-did-not-run").to_owned(),
                safety
                    .run_code
                    .as_deref()
                    .map(enzimos_shell::system_settings::backup_remote::error_message)
                    .unwrap_or_default(),
                Some((tr("shell-failed"), BadgeTone::Error)),
            )
        } else if running {
            (
                "refresh-cw",
                tr("shell-backing-up-now").to_owned(),
                tr("shell-you-can-keep-working-while-it-runs").to_owned(),
                Some((tr("shell-working"), BadgeTone::Accent)),
            )
        } else if let Some(last) = &safety.last_backup {
            let where_ = if safety.share_only() && safety.remote.to_server() {
                safety.remote.server_name().to_owned()
            } else if safety.share_only() {
                tr!("shell-share-on-server", "arg0" => safety.remote.share.clone(), "arg1" => safety.remote.server.clone())
            } else {
                safety
                    .destination_label
                    .clone()
                    .unwrap_or_else(|| tr("shell-the-backup-drive").into())
            };
            let next = match (&safety.next_run, safety.schedule_enabled) {
                (Some(next), true) => {
                    tr!("shell-next-backup-2", "arg0" => when_inside(next, now))
                }
                (_, false) => tr("shell-automatic-backups-are-off").into(),
                _ => String::new(),
            };
            match last.state.as_str() {
                "completed" if safety.copy_failed && !safety.share_only() => (
                    "shield-alert",
                    tr!("shell-last-backup", "arg0" => when_inside(&last.time, now)),
                    tr!("shell-backup-copy-failed", "drive" => where_, "server" => safety.remote.server_name().to_owned()),
                    Some((tr("shell-check"), BadgeTone::Warning)),
                ),
                "completed" if safety.points_error.is_some() && !safety.points_busy => (
                    "shield-alert",
                    tr!("shell-last-backup", "arg0" => when_inside(&last.time, now)),
                    next,
                    Some((tr("shell-check"), BadgeTone::Warning)),
                ),
                "completed" => (
                    "shield-check",
                    tr!("shell-last-backup", "arg0" => when_inside(&last.time, now)),
                    tr!("shell-kept-on", "arg0" => where_, "arg1" => next),
                    Some((tr("shell-protected"), BadgeTone::Success)),
                ),
                "uncertain" => (
                    "shield-question-mark",
                    tr("shell-the-last-backup-s-result-is-not-known").to_owned(),
                    tr("shell-it-may-or-may-not-have-finished-back-up-again-to-be-sure").to_owned(),
                    Some((tr("shell-check"), BadgeTone::Warning)),
                ),
                _ => (
                    "shield-x",
                    tr!("shell-the-last-backup-failed", "arg0" => when_inside(&last.time, now)),
                    tr!("shell-back-up-again-or-check", "arg0" => where_, "arg1" => next),
                    Some((tr("shell-failed"), BadgeTone::Error)),
                ),
            }
        } else {
            let schedule = if safety.schedule_enabled
                && safety.recovery_available
                && safety.recovery_copy_state != "user-attested"
            {
                tr(
                    "shell-automatic-backups-are-blocked-until-you-confirm-a-current-separate-recovery",
                )
            } else if safety.schedule_enabled {
                tr("shell-backups-run-automatically-every-day")
            } else {
                tr("shell-automatic-backups-are-off")
            };
            (
                "shield",
                tr("shell-backups-are-set-up").to_owned(),
                schedule.trim_start().to_owned(),
                None,
            )
        };
        let subtitle = if !running && safety.drive_still_in_use() {
            format!("{subtitle}\n{}", tr("shell-backup-drive-still-in-use"))
        } else {
            subtitle
        };
        let mut status = crate::settings_app::settings_row(title)
            .subtitle_wrap(true)
            .subtitle(subtitle)
            .icon(icon);
        let mut controls = row![].spacing(10).align_y(iced::Alignment::Center);
        if let Some((label, tone)) = badge {
            controls = controls.push(self.status_badge(label, tone));
        }
        let mut rows = column![].spacing(2);
        if !running && self.system.jobs.contains_key(&LongJob::BackupNow) {
            let status = status.control(controls).into_element();
            rows = rows.push(self.mark_setting("backups/overview", status));
            rows = rows.push(self.mark_setting(
                "backups/now",
                self.job_row(
                    LongJob::BackupNow,
                    tr("shell-back-up-now"),
                    tr("shell-makes-a-new-encrypted-backup-of-the-system-and-your-files"),
                    tr("shell-back-up-now"),
                    None,
                ),
            ));
            return rows.into();
        }
        let action = if !safety.destination() {
            Some((
                tr("shell-set-up-2"),
                Parent::Section("backups/schedule"),
                "backup-set-up",
                true,
            ))
        } else if safety.can_back_up() && !running {
            Some((
                tr("shell-back-up-now"),
                Parent::System(super::Message::StartJob(LongJob::BackupNow, None)),
                "backup-now",
                self.system_writes(),
            ))
        } else {
            None
        };
        if let Some((label, message, id, enabled)) = action {
            status = status.accessory_width(enzui_theme::text_scale::ui_px(200.0));
            controls = controls.push(
                enz_button(label, message)
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id(id.into())
                    .enabled(enabled)
                    .into_element(),
            );
        }
        rows.push(self.mark_setting(
            "backups/overview",
            self.anchor_setting("backups/now", status.control(controls).into_element()),
        ))
        .into()
    }

    /// Going back to an earlier system, whole.
    fn system_card<'a>(&self, safety: &Safety) -> Element<'a, Parent> {
        let mut rows = column![
            crate::settings_app::settings_row(tr("shell-go-back-to-an-earlier-system"))
                .subtitle(tr("shell-each-update-is-kept-as-its-own-version-start-an-earlier-one-from-updates-you"))
                .subtitle_wrap(true)
                .icon("rotate-ccw")
                .control(enz_button(tr("shell-versions"), Parent::Page(enzimos_shell::settings_catalog::Category::Updates)).id("backups-versions".into()).kind(ButtonKind::Secondary).size(ButtonSize::Sm).into_element())
                .into_element(),
            crate::settings_app::settings_row(tr("shell-system-snapshots"))
                .subtitle(tr("shell-system-snapshots-review-detail"))
                .subtitle_wrap(true)
                .icon("layers")
                .control(
                    enz_button(tr("shell-review"), send(BackupsMessage::OpenSystemRecovery))
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id("backup-system-recovery".into())
                        .enabled(self.system_writes())
                        .into_element(),
                )
                .into_element(),
        ]
        .spacing(2);
        if !safety.whole_system_restore {
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-backup-whole-system"))
                    .subtitle(tr("shell-backup-whole-system-reinstall"))
                    .subtitle_wrap(true)
                    .icon("archive")
                    .into_element(),
            );
        }
        self.section_card(rows)
            .title(tr("shell-the-whole-system"))
            .description(tr("shell-your-files-stay-as-they-are"))
            .into_element()
    }

    fn show_all<'a>(
        &self,
        all: bool,
        count: usize,
        id: &'static str,
        message: BackupsMessage,
    ) -> Element<'a, Parent> {
        let label = if all {
            tr("shell-show-fewer").to_owned()
        } else {
            tr!("shell-show-all-2", "arg0" => count.to_string())
        };
        iced::widget::container(
            enz_button(label, send(message))
                .id(id.into())
                .kind(ButtonKind::Ghost)
                .size(ButtonSize::Sm)
                .into_element(),
        )
        // The label lines up with the titles above, past the button's own padding.
        .padding(iced::Padding::ZERO.left(crate::settings_app::row_form::nested_inset()))
        .into()
    }

    fn snapshot_row<'a>(
        &self,
        snapshot: &Snapshot,
        now: chrono::DateTime<chrono::Local>,
    ) -> Element<'a, Parent> {
        // enzimOS's own descriptions read as plain words; an update hook's
        // description already says before or after what.
        let description = match snapshot.description.as_str() {
            d if d.starts_with("enzimOS required update fallback") => {
                tr("shell-before-an-update").to_owned()
            }
            "enzimOS home history" | "enzimOS backup source" => String::new(),
            d => d.to_owned(),
        };
        let subtitle = match (snapshot.kind, description.is_empty()) {
            (_, true) => kind_label(snapshot.kind).to_owned(),
            (SnapshotKind::Before | SnapshotKind::After, false) => description,
            (kind, false) => format!("{} · {}", kind_label(kind), description),
        };
        crate::settings_app::settings_row(when(&snapshot.date, now))
            .subtitle(subtitle)
            .icon(if snapshot.kind == SnapshotKind::Automatic {
                "history"
            } else {
                "bookmark"
            })
            .into_element()
    }

    fn snapshot_list<'a>(&self, safety: &Safety) -> Element<'a, Parent> {
        let state = &self.system.backups;
        let now = chrono::Local::now();
        let Some((system, home)) = &safety.lists else {
            let mut rows = column![].spacing(2);
            rows = rows.push(
                self.property_row(
                    tr("shell-home-snapshots"),
                    safety
                        .home_snapshots
                        .map_or_else(|| "—".to_owned(), |n| n.to_string()),
                ),
            );
            if let Some(latest) = &safety.latest_home {
                rows = rows
                    .push(self.property_row(tr("shell-latest-home-snapshot"), when(latest, now)));
            }
            rows = rows.push(
                self.property_row(
                    tr("shell-system-snapshots"),
                    safety
                        .root_snapshots
                        .map_or_else(|| "—".to_owned(), |n| n.to_string()),
                ),
            );
            return rows.into();
        };
        let tabs = enz_view_switcher(
            vec![
                SwitcherPage::new("home", enzimos_shell::tr!("shell-home-folder-2", "arg0" => enzimos_shell::i18n::argument(&(home.len())))),
                SwitcherPage::new("system", enzimos_shell::tr!("shell-system-2", "arg0" => enzimos_shell::i18n::argument(&(system.len())))),
            ],
            usize::from(state.system_tab),
            |index| send(BackupsMessage::SystemTab(index == 1)),
        )
        .stretch(true)
        .aria_label(tr("shell-snapshots-of"))
        .tab_id_prefix("backup-snapshots")
        .into_element();
        let list = if state.system_tab { system } else { home };
        let mut rows = column![iced::widget::container(tabs).padding(iced::Padding {
            top: 10.0,
            right: 10.0,
            bottom: 4.0,
            left: 10.0,
        })]
        .spacing(2);
        if list.is_empty() && (state.system_tab || safety.history_error.is_none()) {
            rows = rows.push(self.caption_row(if state.system_tab {
                tr("shell-no-system-snapshots-yet")
            } else if safety.home_history {
                tr("shell-the-first-snapshot-is-taken-within-the-hour")
            } else {
                tr("shell-turn-on-home-history-to-start-keeping-snapshots")
            }));
        }
        let shown = if state.all_snapshots {
            list.len()
        } else {
            list.len().min(SHORT_SNAPSHOTS)
        };
        for snapshot in &list[..shown] {
            rows = rows.push(self.snapshot_row(snapshot, now));
        }
        if list.len() > SHORT_SNAPSHOTS {
            rows = rows.push(self.show_all(
                state.all_snapshots,
                list.len(),
                "backups-all-snapshots",
                BackupsMessage::AllSnapshots(!state.all_snapshots),
            ));
        }
        rows.into()
    }

    fn point_row<'a>(
        &self,
        point: &Point,
        safety: &Safety,
        now: chrono::DateTime<chrono::Local>,
    ) -> Element<'a, Parent> {
        let state = &self.system.backups;
        let writes = self.system_writes();
        let busy = state.working.is_some() || state.opening;
        let mut subtitle = if state.opened.is_some() && point.place == Place::Remote {
            tr("shell-backups-on-server").to_owned()
        } else {
            place_label(point.place).to_owned()
        };
        if let Some(size) = point.size {
            subtitle = format!("{subtitle} · {}", super::developer::size_text(size));
        }
        if !point.complete {
            subtitle = tr!("shell-incomplete", "arg0" => subtitle.clone());
        }
        let id = point.id.get(..12).unwrap_or(&point.id);
        let form_open = (state.restore.as_ref()).is_some_and(|form| form.point == point.id);
        let mut actions = row![].spacing(6).align_y(iced::Alignment::Center);
        if state.working.as_deref() == Some(point.id.as_str()) && !form_open {
            actions = actions.push(self.status_badge(tr("shell-working"), BadgeTone::Accent));
        } else {
            if safety.remote_configured && point.place == Place::Local {
                actions = actions.push(
                    enz_toolbar_icon(
                        "cloud-upload",
                        send(BackupsMessage::CopyToShare(point.id.clone())),
                    )
                    .aria_label(tr("shell-copy-to-the-network-share"))
                    .tooltip(tr("shell-copy-to-the-network-share"))
                    .id(format!("backup-copy-{id}").into())
                    .enabled(writes && !busy)
                    .into_element(),
                );
            }
            actions = actions.push(
                enz_button(
                    tr("shell-restore"),
                    send(BackupsMessage::OpenRestore(point.id.clone())),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("backup-restore-{id}").into())
                .enabled(
                    writes
                        && !busy
                        && point.complete
                        && !form_open
                        && safety.offers("own-file-restore"),
                )
                .into_element(),
            );
        }
        crate::settings_app::settings_row(when(&point.time, now))
            .subtitle(subtitle)
            .icon("archive")
            .control(actions)
            .into_element()
    }

    pub(in crate::settings_app) fn backup_forms(&self) -> Vec<OpenForm> {
        let state = &self.system.backups;
        let shown = self.tab(enzimos_shell::settings_catalog::Category::Backups);
        let on = |tab: &str| shown == Some(tab);
        let restore = state
            .restore
            .as_ref()
            .filter(|_| on("backups/points"))
            .map(|form| OpenForm {
                name: format!("restore/{}", form.point),
                opener: format!(
                    "backup-restore-{}",
                    form.point.get(..12).unwrap_or(&form.point)
                ),
                busy: state.working.is_some(),
                close: send(BackupsMessage::CloseRestore),
            });
        let retention = state
            .retention
            .as_ref()
            .filter(|form| {
                on(if form.home.is_some() {
                    "backups/history"
                } else {
                    "backups/schedule"
                })
            })
            .map(|form| {
                let (name, opener) = if form.home.is_some() {
                    ("keep-snapshots", "backup-retention-change")
                } else {
                    ("keep-backups", "backup-keep-change")
                };
                OpenForm {
                    name: name.into(),
                    opener: opener.into(),
                    busy: state.asking,
                    close: send(BackupsMessage::EditRetention(None)),
                }
            });
        let setup = on("backups/schedule").then(|| {
            self.backup_setup_form()
                .into_iter()
                .chain(self.backup_share_form())
        });
        restore
            .into_iter()
            .chain(retention)
            .chain(setup.into_iter().flatten())
            .collect()
    }

    fn restore_form<'a>(
        &'a self,
        opener: Element<'a, Parent>,
        form: &'a RestoreForm,
    ) -> Element<'a, Parent> {
        let working = self.system.backups.working.is_some();
        let mut field = enz_text_field(
            enzimos_shell::i18n::current().text("shell-its-place-in-your-home-folder"),
            "Documents/report.odt",
            &form.path,
            |text| send(BackupsMessage::Path(text)),
        )
        .on_submit(send(BackupsMessage::Restore))
        .id("backup-restore-path".into())
        .enabled(!form.running);
        if let Some(error) = &form.error {
            field = field.error(error.as_str());
        }
        let caption = match &form.review {
            Some(plan) => {
                let place = &plan.place;
                let mut text = if place.moved {
                    tr!("shell-restore-to-home-instead", "folder" => place.original.clone(), "name" => place.name.clone())
                } else if place.original.is_empty() {
                    tr!("shell-restore-to-home", "name" => place.name.clone())
                } else {
                    tr!("shell-restore-to-folder", "folder" => place.original.clone(), "name" => place.name.clone())
                };
                if let Some(bytes) = plan.bytes {
                    text = format!("{} · {text}", super::super::developer::size_text(bytes));
                }
                text
            }
            None => tr("shell-restore-hint").into(),
        };
        let mut content = column![field.into_element(), self.caption(caption)].spacing(6);
        if form.running {
            let progress = form.progress;
            let fraction = progress.map_or(0.0, |now| now.bytes as f32 / now.total.max(1) as f32);
            content = content
                .push(enzui_widgets::progress_bar::enz_progress_bar(
                    fraction.clamp(0.0, 1.0),
                ))
                .push(self.caption(match progress {
                    Some(now) => tr!("shell-of",
                        "arg0" => super::super::developer::size_text(now.bytes),
                        "arg1" => super::super::developer::size_text(now.total)),
                    None => tr("shell-finding-it-in-the-backup").into(),
                }));
        }
        let label = match (working, &form.review) {
            (true, None) => tr("shell-checking"),
            (true, Some(_)) => tr("shell-restoring"),
            (false, None) => tr("shell-continue"),
            (false, Some(_)) => tr("shell-restore-2"),
        };
        let leave = if form.running {
            enz_button(tr("shell-stop"), send(BackupsMessage::StopRestore))
                .id("backup-restore-stop".into())
                .enabled(!form.stopping)
        } else {
            enz_button(tr("shell-cancel"), send(BackupsMessage::CloseRestore))
                .id("backups-restore-cancel".into())
                .enabled(!working)
        };
        RowForm::new(opener, content)
            .buttons(
                leave,
                enz_button(label, send(BackupsMessage::Restore))
                    .id("backup-restore-go".into())
                    .enabled(!working && !form.path.trim().is_empty() && self.system_writes()),
            )
            .view(self)
    }

    fn retention_row<'a>(&self, retention: Retention, safety: &Safety) -> Element<'a, Parent> {
        let state = &self.system.backups;
        let form = state.retention.as_ref().filter(|form| form.home.is_some());
        let parts: Vec<String> = [
            (retention.hourly, "hourly"),
            (retention.daily, "daily"),
            (retention.weekly, "weekly"),
            (retention.monthly, "monthly"),
            (retention.yearly, "yearly"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, kind)| format!("{n} {kind}"))
        .chain(std::iter::once(
            tr!("shell-taken-by-hand-2", "arg0" => format!("{:}", retention.manual)),
        ))
        .collect();
        let mut row = crate::settings_app::settings_row(tr("shell-snapshots-kept"))
            .subtitle(parts.join(", "))
            .subtitle_wrap(true)
            .icon("layers");
        if safety.offers("home-retention-set") {
            row = row.control(
                enz_button(
                    tr("shell-change-2"),
                    send(BackupsMessage::EditRetention(Some(true))),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id("backup-retention-change".into())
                .enabled(self.system_writes() && form.is_none())
                .into_element(),
            );
        }
        match form {
            Some(form) => self.retention_form(row.into_element(), form),
            None => row.into_element(),
        }
    }

    fn cleanup_row<'a>(
        &self,
        title: &'static str,
        cleanup: &Cleanup,
        now: chrono::DateTime<chrono::Local>,
    ) -> Element<'a, Parent> {
        let outcome = match cleanup.state {
            CleanupState::Removed => {
                tr!("shell-removed-old-backups", "arg0" => format!("{:}", cleanup.removed.unwrap_or(0)))
            }
            CleanupState::Unchanged => tr("shell-no-old-backups-needed-removal").to_owned(),
            CleanupState::Off => tr("shell-automatic-cleanup-was-off").to_owned(),
            CleanupState::Failed => {
                tr("shell-cleanup-could-not-finish-check-before-the-backup-drive-fills-up")
                    .to_owned()
            }
        };
        let at = chrono::DateTime::<chrono::Utc>::from_timestamp(cleanup.at_unix, 0)
            .map(|at| when(&at.to_rfc3339(), now));
        let mut row = crate::settings_app::settings_row(title)
            .subtitle(at.map_or_else(|| outcome.clone(), |at| format!("{outcome} · {at}")))
            .icon(if cleanup.state == CleanupState::Failed {
                "shield-alert"
            } else {
                "archive"
            });
        if cleanup.state == CleanupState::Failed && cleanup.reason.is_some() {
            row = row.control(
                enz_button(
                    if self.system.backups.cleanup_details {
                        tr("shell-hide-details")
                    } else {
                        tr("shell-details")
                    },
                    send(BackupsMessage::CleanupDetails(
                        !self.system.backups.cleanup_details,
                    )),
                )
                .id("backups-cleanup-details".into())
                .kind(ButtonKind::Quiet)
                .size(ButtonSize::Sm)
                .into_element(),
            );
        }
        let mut rows = column![row.into_element()];
        if self.system.backups.cleanup_details
            && let Some(reason) = &cleanup.reason
        {
            rows = rows.push(self.caption(reason.clone()));
        }
        rows.into()
    }

    fn retention_form<'a>(
        &self,
        opener: Element<'a, Parent>,
        form: &RetentionForm,
    ) -> Element<'a, Parent> {
        let asking = self.system.backups.asking;
        let stepper =
            |index: usize, title: &'static str, value: u32, min: u32| -> Element<'a, Parent> {
                form_row(title)
                    .control(
                        enzui_widgets::stepper::enz_stepper(
                            i32::try_from(value).unwrap_or(0),
                            move |v| send(BackupsMessage::Count(index, v.max(0) as u32)),
                        )
                        .min(i32::try_from(min).unwrap_or(0))
                        .max(Retention::MAX as i32)
                        .id(format!("backup-keep-{index}"))
                        .enabled(!asking)
                        .into_element(),
                    )
                    .into_element()
            };
        let mut rows = column![];
        if let Some(home) = form.home {
            rows = rows
                .push(self.caption(tr("shell-home-snapshots-kept-by-future-cleanup")))
                .push(stepper(0, tr("shell-hourly"), home.hourly, 0))
                .push(stepper(1, tr("shell-daily"), home.daily, 0))
                .push(stepper(2, tr("shell-weekly"), home.weekly, 0))
                .push(stepper(3, tr("shell-monthly"), home.monthly, 0))
                .push(stepper(4, tr("shell-yearly"), home.yearly, 0))
                .push(stepper(5, tr("shell-taken-by-hand"), home.manual, 1));
        }
        if let Some(policy) = form.backup {
            rows = rows.push(form_row(tr("shell-remove-old-backups-automatically"))
                .subtitle(tr("shell-cleanup-follows-successful-local-backups-and-network-copies-turning-it-off-c"))
                .switch(policy.automatic, |v| send(BackupsMessage::CleanupAutomatic(v))).enabled(!asking).into_element());
            let picker = enzui_widgets::combo_box::enz_combo_box(
                "",
                BackupPreset::ALL
                    .iter()
                    .map(|p| p.label().to_owned())
                    .collect(),
                Some(form.preset.label().to_owned()),
                |label| {
                    send(BackupsMessage::CleanupPreset(
                        BackupPreset::ALL
                            .into_iter()
                            .find(|p| p.label() == label)
                            .unwrap_or(BackupPreset::Custom),
                    ))
                },
            )
            .aria_label(enzimos_shell::i18n::tr("shell-backup-retention-preset"))
            .id("backup-retention-preset".into())
            .width(210)
            .enabled(!asking)
            .into_element();
            rows = rows.push(
                form_row(tr("shell-keep-backups"))
                    .control(picker)
                    .into_element(),
            );
            if form.preset == BackupPreset::Custom {
                rows = rows
                    .push(stepper(6, tr("shell-newest-backups"), policy.last, 1))
                    .push(stepper(7, tr("shell-daily-copies"), policy.daily, 0))
                    .push(stepper(8, tr("shell-weekly-copies"), policy.weekly, 0))
                    .push(stepper(9, tr("shell-monthly-copies"), policy.monthly, 0))
                    .push(stepper(10, tr("shell-yearly-copies"), policy.yearly, 0));
            }
            rows = rows.push(self.caption(tr("shell-keep-the-newest-backup-in-each-of-the-selected-day-week-month-and-year-bucke")));
        }
        let valid = form.home.is_none_or(Retention::valid)
            && form.backup.is_none_or(BackupRetention::valid);
        rows = rows.push(self.caption(if valid {
            tr("shell-fewer-applies-at-the-next-cleanup-and-can-remove-older-ones-then-nothing-is")
        } else {
            tr("shell-keep-at-least-one-snapshot-taken-by-hand-and-between-1-and-1000-timed-ones-i")
        }));
        RowForm::new(opener, rows)
            .buttons(
                enz_button(
                    tr("shell-cancel"),
                    send(BackupsMessage::EditRetention(None)),
                )
                .id("backups-retention-cancel".into())
                .enabled(!asking),
                enz_button(
                    if asking {
                        enzimos_shell::i18n::tr("shell-waiting")
                    } else {
                        enzimos_shell::i18n::tr("shell-apply")
                    },
                    send(BackupsMessage::ApplyRetention),
                )
                .id("backup-retention-apply".into())
                .enabled(!asking && valid && self.system_writes()),
            )
            .view(self)
    }

    fn outcome_banner<'a>(&self, card: &str) -> Option<Element<'a, Parent>> {
        let state = &self.system.backups;
        let outcome = state
            .outcome
            .as_ref()
            .filter(|_| state.outcome_on == card)?;
        let banner = match outcome {
            Outcome::Restored(item) => enz_banner(tr!("shell-restore-done", "name" => item.name.clone()))
                .tone(BannerTone::Success)
                .body(if item.moved {
                    tr!("shell-restore-done-home-instead", "folder" => item.original.clone())
                } else if item.original.is_empty() {
                    tr("shell-restore-done-home").into()
                } else {
                    tr!("shell-restore-done-folder", "folder" => item.original.clone())
                })
                .action_text(tr("shell-show-in-files"))
                .on_action(send(BackupsMessage::ShowFolder(item.folder.clone()))),
            Outcome::Copied => enz_banner(tr("shell-the-backup-was-copied-to-the-network-share")).tone(BannerTone::Success),
            Outcome::Snapshot(number) => enz_banner(tr!("shell-snapshot-of-your-home-folder-was-taken", "arg0" => format!("{:}", number))).tone(BannerTone::Success),
            Outcome::Kept => enz_banner(tr("shell-what-is-kept-was-changed"))
                .tone(BannerTone::Success)
                .body(tr("shell-it-applies-from-the-next-cleanup-nothing-kept-now-was-removed")),
            Outcome::Failed(error) => enz_banner(tr("shell-that-did-not-finish")).tone(BannerTone::Danger).body(error.clone()),
        };
        Some(
            banner
                .on_dismiss(send(BackupsMessage::Dismiss))
                .into_element(),
        )
    }

    pub(in crate::settings_app) fn safety_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let reading = match self.reading(Panel::Safety) {
            Some(Reading::Safety(r)) => Some(r),
            _ => None,
        };
        let Some(Backed::Ready(safety)) = &reading else {
            let routes = [
                "backups/overview",
                "backups/history",
                "backups/snapshots",
                "backups/destination",
                "backups/schedule",
                "backups/now",
                "backups/points",
                "backups/rules",
                "backups/space",
            ];
            return body.push(
                self.section_card_for(
                    "backups/overview",
                    self.enzimos_placeholder(reading.as_ref(), &routes),
                )
                .title(tr("shell-history-backups"))
                .into_element(),
            );
        };
        let page = enzimos_shell::settings_catalog::Category::Backups;
        let mut overview = column![self.backups_overview(safety)].spacing(2);
        if !safety.folders_left_out.is_empty() || safety.more_left_out {
            let mut paths = safety.folders_left_out.join("\n");
            if safety.more_left_out {
                paths.push('\n');
                paths.push_str(tr("shell-backup-more-left-out"));
            }
            overview = overview.push(self.info_row(
                "circle-alert",
                tr("shell-backup-folders-left-out"),
                paths,
            ));
        }
        let body = body
            .push(
                self.section_card_for("backups/overview", overview)
                    .into_element(),
            )
            .push(self.tab_bar(page));
        match self.tab(page) {
            Some("backups/schedule") => body
                .push(self.encrypted_backups_card(safety))
                .push(self.backup_rules_card(safety)),
            Some("backups/history") => body.push(self.snapshots_card(safety)),
            Some("backups/space") => body.push(self.backup_space_card(safety)),
            _ => body
                .push(self.restore_card(safety))
                .push(self.system_card(safety)),
        }
    }

    fn snapshots_card<'a>(&'a self, safety: &Safety) -> Element<'a, Parent> {
        let switch = match &safety.history_error {
            Some(error) => self.mark_setting("backups/history", self.caption_row(error.clone())),
            None => self.switch_setting("backups/history", safety.home_history, |on| {
                Self::request(Request::HomeHistory(on))
            }),
        };
        let mut history = column![switch].spacing(2);
        if safety.home_history
            && !safety.home_history_state.is_empty()
            && !matches!(safety.home_history_state.as_str(), "active" | "enabled")
        {
            history = history.push(self.caption_row(
                tr!("shell-home-history-is", "arg0" => safety.home_history_state.clone()),
            ));
        }
        if safety.home_history && safety.offers("home-history-create") {
            let asking = self.system.backups.asking;
            history = history.push(
                crate::settings_app::settings_row(tr("shell-take-a-snapshot-now"))
                    .subtitle(tr("shell-before-a-big-change-keep-the-home-folder-as-it-is"))
                    .subtitle_wrap(true)
                    .icon("camera")
                    .control(
                        enz_button(if asking { tr("shell-waiting") } else { tr("shell-take-snapshot") }, send(BackupsMessage::SnapshotNow))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("backup-snapshot-now".into())
                            .enabled(self.system_writes() && !asking)
                            .into_element(),
                    )
                    .into_element(),
            );
        }
        if let Some(retention) = safety.home_retention {
            history = history.push(self.retention_row(retention, safety));
        }
        if let Some(banner) = self.outcome_banner("backups/history") {
            history = history.push(iced::widget::container(banner).padding([6, 4]));
        }
        history = history.push(self.mark_setting("backups/snapshots", self.snapshot_list(safety)));
        self.section_card_for("backups/history", history)
            .title(tr("shell-snapshots"))
            .description(tr("shell-quick-snapshots-of-your-home-folder-and-of-the-system-kept-on-this-disk-they"))
            .into_element()
    }

    fn encrypted_backups_card<'a>(&'a self, safety: &Safety) -> Element<'a, Parent> {
        let now = chrono::Local::now();
        let mut backups = column![].spacing(2);
        let setup_offered = (safety.setup_available || self.system.backups.setup.job_present())
            && self.system.backups.setup.shown(safety.local_configured);
        if setup_offered {
            backups = backups
                .push(self.mark_setting("backups/destination", self.backup_setup_view(safety)));
        } else if safety.local_configured {
            backups = backups.push(
                self.mark_setting(
                    "backups/destination",
                    self.info_row(
                        "hard-drive",
                        tr("shell-backup-drive"),
                        safety
                            .destination_label
                            .clone()
                            .unwrap_or_else(|| tr("shell-a-backup-drive").to_owned()),
                    ),
                ),
            );
        } else {
            backups = backups.push(self.mark_setting(
                "backups/destination",
                self.info_row(
                    "hard-drive",
                    tr("shell-backup-drive"),
                    if safety.remote_configured {
                        tr("shell-backup-drive-optional")
                    } else {
                        tr("shell-none-yet")
                    },
                ),
            ));
        }
        backups = backups.push(self.backup_share_rows(safety));
        if !setup_offered && !safety.destination() {
            backups = backups.push(self.caption_row(tr("shell-the-system-service-does-not-offer-backup-drive-enrollment-in-settings-existi")));
        }
        let recovery = &self.system.backups;
        if safety.recovery_available {
            let attested = safety.recovery_copy_state == "user-attested";
            let detail = if recovery.recovery_busy {
                tr("shell-complete-the-recovery-password-dialog-to-continue")
            } else {
                match safety.recovery_copy_state.as_str() {
                    "user-attested" => tr("shell-recovery-saved-detail"),
                    "needs-review" => tr("shell-confirm-your-separate-recovery-copy"),
                    "stale" => tr("shell-save-a-new-recovery-copy"),
                    _ => tr(
                        "shell-you-need-this-password-if-your-computer-fails-save-it-on-a-separate-drive-or",
                    ),
                }
            };
            let delivery_enabled =
                self.system_writes() && safety.can_back_up() && !recovery.recovery_busy;
            let deliver = |label: &'static str, delivery, id: &'static str| {
                enz_button(label, send(BackupsMessage::RecoveryDeliver(delivery)))
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id(id.into())
                    .enabled(delivery_enabled)
                    .into_element()
            };
            use enzimos_shell::system_settings::backup_recovery::Delivery;
            backups = backups.push(
                crate::settings_app::settings_row(tr("shell-recovery-password"))
                    .subtitle(detail)
                    .subtitle_wrap(true)
                    .icon(if attested {
                        "shield-check"
                    } else {
                        "key-round"
                    })
                    .accessory_width(enzui_theme::text_scale::ui_px(240.0))
                    .control(
                        row![
                            deliver(
                                tr("shell-save-to-another-drive"),
                                Delivery::Save,
                                "backup-recovery-save"
                            ),
                            deliver(
                                tr("shell-print-2"),
                                Delivery::Print,
                                "backup-recovery-print"
                            ),
                        ]
                        .spacing(6),
                    )
                    .into_element(),
            );
            if let Some(notice) = &recovery.recovery_notice {
                backups = backups.push(
                    iced::widget::container(self.caption(notice.clone())).padding(iced::Padding {
                        top: 2.0,
                        right: 10.0,
                        bottom: 6.0,
                        left: crate::settings_app::row_form::text_inset(),
                    }),
                );
            }
            if recovery.recovery_delivery.is_some() {
                backups = backups.push(crate::settings_app::settings_row(tr("shell-i-have-the-complete-password-outside-this-computer"))
                .subtitle(tr("shell-only-confirm-after-checking-your-saved-file-or-printed-paper-this-asks-for-s"))
                .subtitle_wrap(true)
                .icon("shield-check")
                .control(enz_button(tr("shell-confirm-separate-copy"), send(BackupsMessage::RecoveryConfirm)).kind(ButtonKind::Secondary).size(ButtonSize::Sm).id("backup-recovery-confirm".into()).enabled(self.system_writes() && !recovery.recovery_busy).into_element()).into_element());
            }
        }
        // The share's own repository password was typed at setup, so a
        // share schedule needs no separate recovery confirmation.
        let can_schedule = safety.schedule_enabled
            || safety.can_back_up()
                && (safety.share_primary()
                    || safety.recovery_copy_state == "user-attested"
                    || !safety.recovery_available);
        let schedule_detail = if safety.schedule_enabled
            && safety.recovery_available
            && safety.recovery_copy_state != "user-attested"
        {
            tr("shell-backups-waiting-for-recovery-copy")
        } else if safety.schedule_enabled {
            if safety.next_run.is_some() {
                tr("shell-backups-run-automatically-every-day")
            } else {
                tr("shell-backups-start-after-restart")
            }
        } else if can_schedule {
            tr("shell-backups-off-detail")
        } else if !safety.destination() {
            tr("shell-set-up-a-backup-destination-first")
        } else {
            tr("shell-save-or-print-the-recovery-password-and-confirm-your-separate-copy-first")
        };
        backups = backups.push(
            self.mark_setting(
                "backups/schedule",
                crate::settings_app::settings_row(tr("shell-automatic-backups"))
                    .subtitle(schedule_detail)
                    .subtitle_wrap(true)
                    .icon("calendar-sync")
                    .id_prefix("backup-schedule")
                    .switch(safety.schedule_enabled, |on| {
                        Self::request(Request::BackupSchedule(on))
                    })
                    .enabled(self.system_writes() && can_schedule && !recovery.recovery_busy)
                    .into_element(),
            ),
        );
        if let (true, Some(next)) = (
            safety.schedule_enabled
                && (!safety.recovery_available || safety.recovery_copy_state == "user-attested"),
            &safety.next_run,
        ) {
            backups = backups.push(
                crate::settings_app::settings_row(tr("shell-next-backup"))
                    .subtitle(when(next, now))
                    .icon("clock")
                    .into_element(),
            );
        }
        if let Some(policy) = safety.backup_retention {
            let summary = tr!("shell-newest-daily-weekly-monthly-yearly", "arg0" => policy.preset().label().to_owned(), "arg1" => format!("{:}", policy.last), "arg2" => format!("{:}", policy.daily), "arg3" => format!("{:}", policy.weekly), "arg4" => format!("{:}", policy.monthly), "arg5" => format!("{:}", policy.yearly), "arg6" => (if policy.automatic { tr("shell-automatic-cleanup-on") } else { tr("shell-automatic-cleanup-off") }).to_owned());
            let mut row = crate::settings_app::settings_row(tr("shell-keep-backups"))
                .subtitle(summary)
                .icon("archive");
            let form = self
                .system
                .backups
                .retention
                .as_ref()
                .filter(|form| form.backup.is_some());
            if safety.offers("backup-retention-set") {
                row = row.control(
                    enz_button(
                        tr("shell-change-2"),
                        send(BackupsMessage::EditRetention(Some(false))),
                    )
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id("backup-keep-change".into())
                    .enabled(self.system_writes() && form.is_none())
                    .into_element(),
                );
            }
            backups = backups.push(match form {
                Some(form) => self.retention_form(row.into_element(), form),
                None => row.into_element(),
            });
        } else if let Some(keep) = safety.keep_last {
            backups = backups.push(crate::settings_app::settings_row(tr("shell-backups-kept")).subtitle(tr!("shell-the-last-this-backend-does-not-report-the-current-cleanup-policy", "arg0" => format!("{:}", keep))).into_element());
        }
        if let Some(cleanup) = &safety.local_cleanup {
            backups = backups.push(self.cleanup_row(tr("shell-last-local-cleanup"), cleanup, now));
        }
        if safety.remote_configured
            && let Some(cleanup) = &safety.remote_cleanup
        {
            backups =
                backups.push(self.cleanup_row(tr("shell-last-network-cleanup"), cleanup, now));
        }
        if let Some(banner) = self.outcome_banner("backups/schedule") {
            backups = backups.push(iced::widget::container(banner).padding([6, 4]));
        }
        self.section_card_for("backups/schedule", backups)
            .title(tr("shell-encrypted-backups"))
            .description(tr("shell-encrypted-copies-of-the-whole-system-and-your-files-on-another-drive-or-a-ne"))
            .into_element()
    }

    pub(in crate::settings_app) fn backups_unread_row<'a>(
        &self,
        icon: &'a str,
        title: &'static str,
        error: String,
    ) -> Element<'a, Parent> {
        crate::settings_app::settings_row(title)
            .subtitle(error)
            .subtitle_wrap(true)
            .icon(icon)
            .control(
                enz_button(tr("shell-try-again"), send(BackupsMessage::ReadAgain))
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id("backups-read-again".into())
                    .into_element(),
            )
            .into_element()
    }

    fn restore_card<'a>(&'a self, safety: &Safety) -> Element<'a, Parent> {
        let now = chrono::Local::now();
        let state = &self.system.backups;
        let list_title = if safety.points_busy {
            tr("shell-backups-busy")
        } else {
            tr("shell-backups-could-not-be-read")
        };
        let empty = Vec::new();
        let Some(points) = state
            .opened
            .as_ref()
            .map(|(_, _, points)| points)
            .or(safety.points.as_ref())
            .or_else(|| (!state.earlier.is_empty()).then_some(&empty))
        else {
            let row = if let Some(error) = &safety.points_error {
                self.backups_unread_row(
                    "archive",
                    list_title,
                    error.clone(),
                )
            } else if safety.lists_points {
                self.loading_row()
            } else {
                self.info_row(
                    "archive",
                    tr("shell-backup-browsing-is-not-available"),
                    tr("shell-this-system-service-does-not-offer-a-backup-list-for-settings-this-does-not"),
                )
            };
            return self
                .section_card_for("backups/points", self.mark_setting("backups/points", row))
                .title(tr("shell-files-and-folders"))
                .description(tr("shell-choose-a-day-then-the-file"))
                .into_element();
        };
        let mut rows = column![].spacing(2);
        let available = state.working.is_none() && state.restore.is_none() && !state.opening;
        let title = |source: &Earlier| tr!("shell-backups-earlier", "computer" => source.repository.device_name.as_str());
        if let Some((source, _, _)) = &state.opened {
            rows = rows.push(
                crate::settings_app::settings_row(title(source))
                    .icon("history")
                    .control(
                        enz_button(tr("shell-back"), send(BackupsMessage::LeaveEarlier))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .enabled(available)
                            .into_element(),
                    )
                    .into_element(),
            );
        }
        if let Some(banner) = self.outcome_banner("backups/points") {
            rows = rows.push(iced::widget::container(banner).padding([6, 4]));
        }
        if let Some(form) = &state.restore
            && !points.iter().any(|point| point.id == form.point)
        {
            let row = self.info_row("archive", tr("shell-the-chosen-backup"), "");
            rows = rows.push(self.restore_form(row, form));
        }
        if points.is_empty() && (state.earlier.is_empty() || state.opened.is_some()) {
            rows = rows.push(self.mark_setting(
                "backups/points",
                self.info_row(
                    "archive",
                    tr("shell-no-backups-yet"),
                    tr("shell-each-backup-you-make-appears-here-ready-to-restore-from"),
                ),
            ));
        }
        let shown = if state.all_points {
            points.len()
        } else {
            points.len().min(SHORT_LIST)
        };
        for (index, point) in points.iter().enumerate() {
            let form = state.restore.as_ref().filter(|form| form.point == point.id);
            // The backup being restored from stays, however short the list is.
            if index >= shown && form.is_none() {
                continue;
            }
            let row = self.point_row(point, safety, now);
            let row = match form {
                Some(form) => self.restore_form(row, form),
                None => row,
            };
            rows = rows.push(if index == 0 {
                self.mark_setting("backups/points", row)
            } else {
                row
            });
        }
        if points.len() > SHORT_LIST {
            rows = rows.push(self.show_all(
                state.all_points,
                points.len(),
                "backups-all-points",
                BackupsMessage::AllPoints(!state.all_points),
            ));
        }
        if state.opened.is_none() {
            if safety.points.is_none()
                && let Some(error) = &safety.points_error
            {
                rows = rows.push(self.backups_unread_row(
                    "archive",
                    list_title,
                    error.clone(),
                ));
            }
            for source in &state.earlier {
                rows = rows.push(
                    crate::settings_app::settings_row(title(source))
                        .subtitle(super::developer::size_text(source.repository.used_bytes))
                        .icon("history")
                        .control(
                            enz_button(
                                tr("shell-open"),
                                send(BackupsMessage::OpenEarlier(source.clone())),
                            )
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .enabled(
                                available
                                    && self.system_writes()
                                    && safety.offers("own-file-restore"),
                            )
                            .into_element(),
                        )
                        .into_element(),
                );
            }
            if state.opening {
                rows = rows.push(self.caption_row(tr("shell-working").to_owned()));
            }
            if let Some(error) = &state.earlier_error {
                rows = rows.push(self.caption_row(error.clone()));
            }
        }
        self.section_card_for("backups/points", rows)
            .title(tr("shell-files-and-folders"))
            .description(tr("shell-choose-a-day-then-the-file"))
            .into_element()
    }
}
