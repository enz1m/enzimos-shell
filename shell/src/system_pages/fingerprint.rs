use super::fingerprint_dialog::{Adding, PASSWORD, Step};
use super::*;
use enzimos_shell::fingerprint::{self as reader, FINGERS, Overview, Progress, finger_label};
use enzimos_shell::i18n::tr;
use enzui_core::form::SecretText;
use enzui_core::modal::DismissCause;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use enzui_widgets::modal_host::{ModalHostEvent, focus_wrap_operation};
use enzui_widgets::text_field::enz_text_field;
use iced::widget::{column, row};

#[derive(Default)]
pub(super) struct Fingerprint {
    overview: Option<Result<Overview, String>>,
    loading: bool,
    epoch: u64,
    checked_at: Option<std::time::Instant>,
    /// The open dialog that adds a finger.
    pub(super) adding: Option<Adding>,
    /// Kept after a finger is added until the reader is released.
    enrollment_work: Option<(u64, iced::task::Handle)>,
    deleting: bool,
    signing_in: bool,
    unlock: bool,
    sign_in: bool,
    approval: reader::Approval,
    pub(super) password: Option<SecretText>,
    pub(super) saving_approval: bool,
    keyring: reader::KeyringStatus,
    saving_keyring: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum FingerprintMessage {
    Read(
        u64,
        Result<Overview, String>,
        bool,
        reader::KeyringStatus,
        reader::Approval,
    ),
    Approval(bool),
    Password(SecretText),
    SaveApproval,
    CancelApproval,
    ApprovalSaved(Result<(), String>, reader::Approval),
    Add,
    Choose(&'static str),
    /// Show the left hand, or the right one.
    Hand(bool),
    ChooseAgain,
    Enroll,
    Close,
    Host(ModalHostEvent),
    Progress(u64, Progress),
    Delete(Option<String>),
    Deleted(Result<(), String>),
    Unlock(bool),
    SignIn(bool),
    SignInSaved(Result<(), String>, bool),
    Added(u64, reader::Approval),
    Keyring(bool),
    KeyringSaved(Result<(), String>, reader::KeyringStatus),
}

pub(super) fn wrap(message: FingerprintMessage) -> Parent {
    Parent::System(Message::Fingerprint(message))
}

impl SettingsApp {
    /// Forgets a typed password and cancels an enrollment: fprintd keeps a finger only
    /// after its last touch and drops the rest when its client disconnects.
    pub(in crate::settings_app) fn fingerprint_leave(&mut self) {
        let state = &mut self.system.fingerprint;
        state.password = None;
        if state.adding.as_ref().is_some_and(|a| a.step == Step::Touch)
            && let Some((_, work)) = state.enrollment_work.take()
        {
            work.abort();
        }
        if state.adding.take().is_some() {
            state.checked_at = None;
        }
    }

    pub(in crate::settings_app) fn fingerprint_password_changed(&mut self) {
        let state = &mut self.system.fingerprint;
        state.sign_in = false;
        state.approval = reader::Approval::Disabled;
        state.password = None;
        state.keyring = reader::KeyringStatus::default();
        state.checked_at = None;
        state.epoch = state.epoch.wrapping_add(1);
        state.loading = false;
    }

    pub(super) fn fingerprint_read(&mut self, force: bool) -> Task<Parent> {
        let state = &mut self.system.fingerprint;
        if self.system.backend.demo {
            if state.overview.is_none() {
                state.overview = Some(Ok(enzimos_shell::fingerprint::demo()));
                state.unlock = true;
                state.approval = reader::Approval::Disabled;
                state.keyring.supported = true;
            }
            return Task::none();
        }
        if state.loading
            || state.adding.is_some()
            || state.deleting
            || state.saving_approval
            || state.signing_in
            || (!force
                && state
                    .checked_at
                    .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(10)))
        {
            return Task::none();
        }
        let Some(epoch) = state.epoch.checked_add(1) else {
            return Task::none();
        };
        state.epoch = epoch;
        state.loading = true;
        state.checked_at = Some(std::time::Instant::now());
        state.unlock = reader::unlock_enabled();
        Task::perform(
            async move {
                let (result, sign_in, keyring, approval) = tokio::join!(
                    reader::read(),
                    reader::startup_enabled(),
                    reader::keyring_status(),
                    reader::approval()
                );
                (result, sign_in, keyring, approval)
            },
            move |(result, sign_in, keyring, approval)| {
                wrap(FingerprintMessage::Read(
                    epoch, result, sign_in, keyring, approval,
                ))
            },
        )
    }

    pub(super) fn fingerprint_message(&mut self, message: FingerprintMessage) -> Task<Parent> {
        let demo = self.system.backend.demo;
        // A read-only preview shows this computer's hardware without changing it.
        if !self.system.backend.writes_allowed
            && matches!(
                message,
                FingerprintMessage::Add
                    | FingerprintMessage::Enroll
                    | FingerprintMessage::Delete(_)
                    | FingerprintMessage::Approval(_)
                    | FingerprintMessage::Password(_)
                    | FingerprintMessage::SaveApproval
                    | FingerprintMessage::Unlock(_)
                    | FingerprintMessage::SignIn(_)
                    | FingerprintMessage::Keyring(_)
            )
        {
            self.error = Some(tr("shell-system-changes-are-off-in-this-preview").into());
            return Task::none();
        }
        let state = &mut self.system.fingerprint;
        match message {
            FingerprintMessage::Read(epoch, result, sign_in, keyring, approval) => {
                if epoch == state.epoch {
                    state.loading = false;
                    state.sign_in = sign_in;
                    state.keyring = keyring;
                    state.approval = approval;
                    if !matches!(&result, Ok(overview) if overview.reader.is_some())
                        && let Some(error) = state.error.take()
                    {
                        self.error = Some(error);
                    }
                    state.overview = Some(result);
                }
                Task::none()
            }
            FingerprintMessage::Add => {
                if state.loading
                    || state.adding.is_some()
                    || state.enrollment_work.is_some()
                    || state.deleting
                    || state.signing_in
                {
                    return Task::none();
                }
                let Some(Ok(overview)) = &state.overview else {
                    return Task::none();
                };
                state.error = None;
                state.password = None;
                state.adding = Adding::new(&overview.enrolled);
                Task::none()
            }
            FingerprintMessage::Choose(finger) => {
                if let Some(adding) = state.adding.as_mut()
                    && adding.step == Step::Choose
                    && adding.is_free(finger)
                {
                    adding.finger = finger;
                }
                Task::none()
            }
            FingerprintMessage::Hand(left) => {
                if let Some(adding) = state.adding.as_mut().filter(|a| a.step == Step::Choose) {
                    adding.show_hand(left);
                }
                Task::none()
            }
            FingerprintMessage::ChooseAgain => {
                if let Some(adding) = &mut state.adding
                    && matches!(adding.step, Step::Failed(_))
                {
                    adding.step = Step::Choose;
                }
                Task::none()
            }
            FingerprintMessage::Enroll => {
                let Some(adding) = state
                    .adding
                    .as_mut()
                    .filter(|a| matches!(a.step, Step::Choose | Step::Failed(_)))
                else {
                    return Task::none();
                };
                if self.closing {
                    return Task::none();
                }
                adding.restart();
                let finger = adding.finger.to_owned();
                state.epoch = state.epoch.wrapping_add(1);
                let epoch = state.epoch;
                if demo {
                    return Task::batch([
                        Task::done(wrap(FingerprintMessage::Progress(
                            epoch,
                            Progress::Started(5),
                        ))),
                        Task::done(wrap(FingerprintMessage::Progress(epoch, Progress::Stage))),
                        Task::done(wrap(FingerprintMessage::Progress(epoch, Progress::Stage))),
                    ]);
                }
                let (task, handle) = Task::run(reader::enroll(finger), move |progress| {
                    wrap(FingerprintMessage::Progress(epoch, progress))
                })
                .abortable();
                state.enrollment_work = Some((epoch, handle));
                task
            }
            // A stray press beside the dialog must not throw away the touches so far.
            FingerprintMessage::Host(ModalHostEvent::Dismissed(DismissCause::Scrim))
                if state
                    .adding
                    .as_ref()
                    .is_some_and(|a| matches!(a.step, Step::Touch | Step::Password)) =>
            {
                Task::none()
            }
            FingerprintMessage::Close | FingerprintMessage::Host(ModalHostEvent::Dismissed(_)) => {
                if state.adding.is_none() || state.saving_approval {
                    return Task::none();
                }
                self.fingerprint_leave();
                self.fingerprint_read(true)
            }
            FingerprintMessage::Host(event) => {
                focus_wrap_operation(event).map_or_else(Task::none, iced::advanced::widget::operate)
            }
            FingerprintMessage::Progress(epoch, Progress::Released) => {
                state.enrollment_work.take_if(|(work, _)| *work == epoch);
                Task::none()
            }
            FingerprintMessage::Progress(epoch, progress) => {
                let Some(adding) = state
                    .adding
                    .as_mut()
                    .filter(|a| epoch == state.epoch && a.step == Step::Touch)
                else {
                    return Task::none();
                };
                match progress {
                    Progress::Started(stages) => adding.stages = Some(stages),
                    Progress::Stage => {
                        adding.passed += 1;
                        adding.hint = None;
                    }
                    Progress::Retry(hint) => {
                        adding.hint = Some(hint);
                        adding.retries += 1;
                    }
                    Progress::Done => {
                        adding.step = Step::Added;
                        if let Some(Ok(overview)) = &mut state.overview {
                            overview.enrolled.push(adding.finger.to_owned());
                        }
                        return Task::perform(
                            async move {
                                let approval = reader::approval().await;
                                // This dialog asks, so the notification must not ask again.
                                if approval == reader::Approval::Ask {
                                    reader::claim_offer().await;
                                }
                                approval
                            },
                            move |approval| wrap(FingerprintMessage::Added(epoch, approval)),
                        );
                    }
                    Progress::Failed(error) => {
                        adding.fail(error);
                        state.enrollment_work = None;
                    }
                    Progress::Released => {}
                }
                Task::none()
            }
            FingerprintMessage::Added(epoch, approval) => {
                if let Some(adding) = state.adding.as_mut().filter(|_| epoch == state.epoch) {
                    adding.approval = Some(approval);
                }
                Task::none()
            }
            FingerprintMessage::Delete(finger) => {
                if state.loading
                    || state.adding.is_some()
                    || state.enrollment_work.is_some()
                    || state.deleting
                    || state.signing_in
                {
                    return Task::none();
                }
                state.deleting = true;
                state.error = None;
                if demo {
                    if let Some(Ok(overview)) = state.overview.as_mut() {
                        overview
                            .enrolled
                            .retain(|f| finger.as_ref().is_some_and(|d| d != f));
                    }
                    return Task::done(wrap(FingerprintMessage::Deleted(Ok(()))));
                }
                Task::perform(
                    async move { reader::delete(finger.as_deref()).await },
                    |r| wrap(FingerprintMessage::Deleted(r)),
                )
            }
            FingerprintMessage::Deleted(result) => {
                state.deleting = false;
                state.error = result.err();
                if demo {
                    Task::none()
                } else {
                    self.fingerprint_read(true)
                }
            }
            FingerprintMessage::Unlock(enabled) => {
                state.error = if demo {
                    state.unlock = enabled;
                    None
                } else {
                    match reader::set_unlock_enabled(enabled) {
                        Ok(()) => {
                            state.unlock = enabled;
                            None
                        }
                        Err(_) => Some(tr("shell-fingerprint-preference-failed").into()),
                    }
                };
                Task::none()
            }
            FingerprintMessage::Password(password) => {
                if state.password.is_some() {
                    state.password = Some(password);
                }
                Task::none()
            }
            FingerprintMessage::CancelApproval => {
                state.password = None;
                Task::none()
            }
            FingerprintMessage::Approval(true) if !demo => {
                state.error = None;
                state.password = Some(SecretText::new(String::new()));
                if let Some(adding) = &mut state.adding {
                    adding.step = Step::Password;
                }
                iced::widget::operation::focus(PASSWORD)
            }
            FingerprintMessage::Approval(_) | FingerprintMessage::SaveApproval => {
                let enable = !matches!(message, FingerprintMessage::Approval(false));
                if demo {
                    state.approval = if enable {
                        reader::Approval::Enabled
                    } else {
                        reader::Approval::Disabled
                    };
                    return Task::none();
                }
                if state.saving_approval
                    || (enable && state.password.as_ref().is_none_or(SecretText::is_empty))
                {
                    return Task::none();
                }
                let password = state.password.take().filter(|_| enable);
                state.saving_approval = true;
                state.error = None;
                if let Some(adding) = &mut state.adding {
                    adding.error = None;
                }
                Task::perform(
                    async move {
                        let saved = reader::set_approval(password).await;
                        (saved, reader::approval().await)
                    },
                    |(saved, value)| wrap(FingerprintMessage::ApprovalSaved(saved, value)),
                )
            }
            FingerprintMessage::ApprovalSaved(saved, value) => {
                state.saving_approval = false;
                state.approval = value;
                let Some(adding) = state.adding.as_mut().filter(|a| a.step == Step::Password)
                else {
                    state.error = saved.err();
                    return Task::none();
                };
                adding.error = saved.err();
                if adding.error.is_none() {
                    adding.step = Step::Approved;
                    return Task::none();
                }
                state.password = Some(SecretText::new(String::new()));
                iced::widget::operation::focus(PASSWORD)
            }
            FingerprintMessage::SignIn(enabled) if !state.signing_in => {
                state.error = None;
                if demo {
                    state.sign_in = enabled;
                    return Task::none();
                }
                state.signing_in = true;
                Task::perform(
                    async move {
                        let result = reader::set_startup_enabled(enabled).await;
                        (result, reader::startup_enabled().await)
                    },
                    |(result, sign_in)| wrap(FingerprintMessage::SignInSaved(result, sign_in)),
                )
            }
            FingerprintMessage::SignIn(_) => Task::none(),
            FingerprintMessage::SignInSaved(result, sign_in) => {
                state.signing_in = false;
                state.sign_in = sign_in;
                if !sign_in && result.is_ok() {
                    state.keyring.enabled = false;
                    state.keyring.sealed = false;
                }
                state.error = result.err();
                Task::none()
            }
            FingerprintMessage::Keyring(enabled) if !state.saving_keyring => {
                state.error = None;
                if demo {
                    state.keyring.enabled = enabled;
                    return Task::none();
                }
                state.saving_keyring = true;
                Task::perform(
                    async move {
                        let result = reader::set_keyring_unlock_enabled(enabled).await;
                        (result, reader::keyring_status().await)
                    },
                    |(result, enabled)| wrap(FingerprintMessage::KeyringSaved(result, enabled)),
                )
            }
            FingerprintMessage::Keyring(_) => Task::none(),
            FingerprintMessage::KeyringSaved(result, enabled) => {
                state.saving_keyring = false;
                state.keyring = enabled;
                state.error = result.err();
                Task::none()
            }
        }
    }

    fn approval_switch(&self, writable: bool) -> Element<'_, Parent> {
        crate::settings_app::settings_row(tr("shell-fingerprint-use-approval"))
            .subtitle(tr("shell-fingerprint-approval-detail"))
            .icon("shield-check")
            .id("fingerprint-use-approval".into())
            .switch(
                self.system.fingerprint.approval == reader::Approval::Enabled,
                |on| wrap(FingerprintMessage::Approval(on)),
            )
            .enabled(writable)
            .into_element()
    }

    fn keyring_preference(&self, writable: bool) -> Element<'_, Parent> {
        let keyring = &self.system.fingerprint.keyring;
        let detail = if keyring.backend == "tpm2-nv" {
            "shell-fingerprint-keyring-nv-detail"
        } else if keyring.enabled && !keyring.supported {
            "shell-fingerprint-keyring-unavailable"
        } else if keyring.enabled && !keyring.sealed {
            "shell-fingerprint-keyring-waiting"
        } else {
            "shell-fingerprint-keyring-unlock-detail"
        };
        crate::settings_app::settings_row(tr("shell-fingerprint-keyring-unlock"))
            .subtitle(format!(
                "{} {}",
                tr(detail),
                tr("shell-fingerprint-keyring-shared-account")
            ))
            .icon("key-round")
            .switch(keyring.enabled, |on| wrap(FingerprintMessage::Keyring(on)))
            .enabled(writable)
            .into_element()
    }

    fn fingerprint_reader(&self) -> Option<(&Overview, &str)> {
        let overview = self.system.fingerprint.overview.as_ref()?.as_ref().ok()?;
        Some((overview, overview.reader.as_deref()?))
    }

    pub(super) fn fingerprint_swipes(&self) -> bool {
        self.fingerprint_reader()
            .is_some_and(|(overview, _)| overview.swipe)
    }

    pub(in crate::settings_app) fn fingerprint_available(&self) -> bool {
        self.system.fingerprint.overview.is_none() || self.fingerprint_reader().is_some()
    }

    pub(super) fn fingerprint_loading(&self) -> bool {
        self.system.fingerprint.loading
    }

    /// The Users page's fingerprint card.
    pub(in crate::settings_app) fn fingerprint_card<'a>(&'a self) -> Option<Element<'a, Parent>> {
        let route = "users/fingerprint";
        let state = &self.system.fingerprint;
        let Some((overview, name)) = self.fingerprint_reader() else {
            let writable = self.system.backend.writes_allowed
                && !state.saving_approval
                && !state.saving_keyring;
            let mut rows = column![];
            if state.approval == reader::Approval::Enabled {
                rows = rows.push(self.approval_switch(writable));
            }
            if state.keyring.enabled {
                rows = rows.push(self.keyring_preference(writable));
            }
            return (state.approval == reader::Approval::Enabled || state.keyring.enabled)
                .then(|| rows.into());
        };
        let busy = state.loading
            || state.adding.is_some()
            || state.enrollment_work.is_some()
            || state.deleting
            || state.saving_approval
            || state.signing_in
            || state.saving_keyring;
        let writable = self.system.backend.writes_allowed && !busy;
        let mut rows = column![].spacing(2);
        let summary = if overview.enrolled.is_empty() {
            tr("shell-fingerprint-none").to_owned()
        } else {
            tr("shell-fingerprint-enrolled").to_owned()
        };
        let name = match name {
            "Google FPMCU" => tr("shell-fingerprint-reader"),
            other => other,
        };
        rows = rows
            .push(self.mark_setting(route, self.info_row("fingerprint-pattern", name, summary)));
        for (index, finger) in overview.enrolled.iter().enumerate() {
            rows = rows.push(
                crate::settings_app::settings_row(finger_label(finger))
                    .icon("fingerprint-pattern")
                    .control(
                        enz_button(
                            tr("shell-fingerprint-remove"),
                            crate::settings_app::removal::remove(
                                finger_label(finger),
                                tr("shell-remove-fingerprint-loss"),
                                format!("fingerprint-remove-{index}"),
                                wrap(FingerprintMessage::Delete(Some(finger.clone()))),
                            ),
                        )
                        .kind(ButtonKind::DestructiveOutlined)
                        .size(ButtonSize::Sm)
                        .id(format!("fingerprint-remove-{index}").into())
                        .enabled(writable)
                        .into_element(),
                    )
                    .into_element(),
            );
        }
        if FINGERS
            .iter()
            .any(|f| !overview.enrolled.iter().any(|e| e == f))
        {
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-fingerprint-add"))
                    .subtitle(tr("shell-fingerprint-add-detail"))
                    .icon("plus")
                    .control(
                        enz_button(tr("shell-add"), wrap(FingerprintMessage::Add))
                            .kind(if overview.enrolled.is_empty() {
                                ButtonKind::Accent
                            } else {
                                ButtonKind::Secondary
                            })
                            .size(ButtonSize::Sm)
                            .id("fingerprint-enroll".into())
                            .enabled(writable)
                            .into_element(),
                    )
                    .into_element(),
            );
        }
        if !overview.enrolled.is_empty() {
            rows = rows
                .push(
                    crate::settings_app::settings_row(tr("shell-fingerprint-use-lock"))
                        .subtitle(tr("shell-fingerprint-use-lock-detail"))
                        .icon("lock")
                        .id("fingerprint-use-lock".into())
                        .switch(state.unlock, |on| wrap(FingerprintMessage::Unlock(on)))
                        .enabled(writable)
                        .into_element(),
                )
                .push(
                    crate::settings_app::settings_row(tr("shell-fingerprint-use-sign-in"))
                        .subtitle(
                            if state.keyring.supported
                                && state.keyring.enabled
                                && state.keyring.sealed
                            {
                                tr("shell-fingerprint-use-sign-in-restart")
                            } else {
                                tr("shell-fingerprint-use-sign-in-detail")
                            },
                        )
                        .icon("log-in")
                        .id("fingerprint-use-sign-in".into())
                        .switch(state.sign_in, |on| wrap(FingerprintMessage::SignIn(on)))
                        .enabled(
                            writable && (self.system.backend.demo || reader::startup_supported()),
                        )
                        .into_element(),
                );
        }
        if state.approval != reader::Approval::Unavailable
            && (!overview.enrolled.is_empty() || state.approval == reader::Approval::Enabled)
        {
            if let Some(password) = state.password.as_ref().filter(|_| state.adding.is_none()) {
                rows = rows
                    .push(
                        enz_text_field(
                            tr("shell-fingerprint-confirm-password"),
                            tr("shell-password"),
                            password.expose_secret(),
                            |text| wrap(FingerprintMessage::Password(SecretText::new(text))),
                        )
                        .id(PASSWORD.into())
                        .secure(true)
                        .on_submit(wrap(FingerprintMessage::SaveApproval))
                        .into_element(),
                    )
                    .push(
                        row![
                            enz_button(
                                tr("shell-cancel"),
                                wrap(FingerprintMessage::CancelApproval)
                            )
                            .kind(ButtonKind::Secondary)
                            .into_element(),
                            enz_button(tr("shell-turn-on"), wrap(FingerprintMessage::SaveApproval))
                                .kind(ButtonKind::Accent)
                                .enabled(writable && !password.is_empty())
                                .into_element(),
                        ]
                        .spacing(8),
                    );
            } else {
                rows = rows.push(self.approval_switch(writable));
            }
        }
        if state.keyring.enabled
            || (state.sign_in && state.keyring.supported && !overview.enrolled.is_empty())
        {
            rows = rows.push(self.keyring_preference(writable));
        }
        if overview.enrolled.len() > 1 {
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-fingerprint-remove-all-label"))
                    .icon("trash-2")
                    .control(
                        enz_button(
                            tr("shell-fingerprint-remove-all"),
                            crate::settings_app::removal::ask(
                                tr("shell-remove-all-fingerprints-question").to_owned(),
                                tr("shell-remove-all-sign-in-loss"),
                                tr("shell-fingerprint-remove-all"),
                                "fingerprint-remove-all",
                                wrap(FingerprintMessage::Delete(None)),
                            ),
                        )
                        .kind(ButtonKind::DestructiveOutlined)
                        .size(ButtonSize::Sm)
                        .id("fingerprint-remove-all".into())
                        .enabled(writable)
                        .into_element(),
                    )
                    .into_element(),
            );
        }
        let mut card = column![].spacing(8);
        if let Some(error) = &state.error {
            card = card.push(
                enz_banner(error.clone())
                    .tone(BannerTone::Danger)
                    .into_element(),
            );
        }
        card = card.push(rows);
        Some(
            self.section_card_for(route, card)
                .title(tr("shell-fingerprint"))
                .description(tr("shell-fingerprint-description"))
                .into_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_enrollment_ignores_late_touches_and_the_reader_is_released_before_the_next() {
        let directory = tempfile::tempdir().unwrap();
        let store =
            enzimos_shell::settings::Store::at(directory.path().join("settings.json")).unwrap();
        let mut app = SettingsApp::model(store);
        app.system.backend.demo = true;
        app.system.backend.writes_allowed = true;
        let _ = app.fingerprint_read(true);
        let send = |app: &mut SettingsApp, message| {
            let _ = app.fingerprint_message(message);
        };
        let enrolled = |app: &SettingsApp| app.fingerprint_reader().unwrap().0.enrolled.len();

        send(&mut app, FingerprintMessage::Add);
        send(&mut app, FingerprintMessage::Enroll);
        let cancelled = app.system.fingerprint.epoch;
        send(&mut app, FingerprintMessage::Close);
        send(&mut app, FingerprintMessage::Add);
        send(&mut app, FingerprintMessage::Enroll);
        send(
            &mut app,
            FingerprintMessage::Progress(cancelled, Progress::Done),
        );
        assert_eq!(enrolled(&app), 1);

        let current = app.system.fingerprint.epoch;
        send(
            &mut app,
            FingerprintMessage::Progress(current, Progress::Done),
        );
        send(
            &mut app,
            FingerprintMessage::Added(current, reader::Approval::Ask),
        );
        assert_eq!(enrolled(&app), 2);
        let (_, release) = Task::<()>::none().abortable();
        app.system.fingerprint.enrollment_work = Some((current, release));
        send(&mut app, FingerprintMessage::Close);
        send(&mut app, FingerprintMessage::Add);
        assert!(app.system.fingerprint.adding.is_none());
        send(
            &mut app,
            FingerprintMessage::Progress(current, Progress::Released),
        );
        send(&mut app, FingerprintMessage::Add);
        assert!(app.system.fingerprint.adding.is_some());
        assert_eq!(app.system.fingerprint.approval, reader::Approval::Disabled);
    }
}
