use super::*;
use enzimos_shell::fingerprint::{
    self as reader, FINGERS, Overview, Progress, Retry, finger_label,
};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_core::form::SecretText;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use enzui_widgets::text_field::enz_text_field;
use iced::Length;
use iced::widget::{column, row};

/// An enrollment in progress.
pub(super) struct Enrolling {
    finger: String,
    stages: Option<i32>,
    passed: i32,
    hint: Option<Retry>,
    retries: u32,
    /// Finished: the drawing plays its success animation before the card returns.
    done: bool,
}

#[derive(Default)]
pub(super) struct Fingerprint {
    overview: Option<Result<Overview, String>>,
    loading: bool,
    epoch: u64,
    checked_at: Option<std::time::Instant>,
    /// The finger chosen for the next enrollment.
    finger: Option<String>,
    enrolling: Option<Enrolling>,
    enrollment_work: Option<iced::task::Handle>,
    deleting: bool,
    signing_in: bool,
    unlock: bool,
    sign_in: bool,
    approval: reader::Approval,
    password: Option<SecretText>,
    saving_approval: bool,
    keyring: reader::KeyringStatus,
    saving_keyring: bool,
    error: Option<String>,
    added: Option<String>,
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
    ApprovalSaved(bool, reader::Approval),
    Choose(String),
    Enroll,
    CancelEnrollment,
    Progress(u64, Progress),
    Delete(Option<String>),
    Deleted(Result<(), String>),
    Unlock(bool),
    SignIn(bool),
    SignInSaved(Result<(), String>, bool),
    Finished(u64),
    Keyring(bool),
    KeyringSaved(Result<(), String>, reader::KeyringStatus),
}

fn wrap(message: FingerprintMessage) -> Parent {
    Parent::System(Message::Fingerprint(message))
}

impl SettingsApp {
    pub(in crate::settings_app) fn forget_approval_password(&mut self) {
        let state = &mut self.system.fingerprint;
        state.password = None;
        state.added = None;
        if state.approval == reader::Approval::Ask {
            state.approval = reader::Approval::Disabled;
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
            || state.enrolling.is_some()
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
        let added = state.added.is_some() && self.system.backend.writes_allowed;
        let asking = state.approval == reader::Approval::Ask;
        Task::perform(
            async move {
                let (result, sign_in, keyring, mut approval) = tokio::join!(
                    reader::read(),
                    reader::startup_enabled(),
                    reader::keyring_status(),
                    reader::approval()
                );
                let enrolled = matches!(&result, Ok(info) if !info.enrolled.is_empty());
                if approval == reader::Approval::Ask {
                    if !added || !enrolled || !reader::claim_offer().await {
                        approval = reader::Approval::Disabled;
                    }
                } else if asking && enrolled && approval == reader::Approval::Disabled {
                    approval = reader::Approval::Ask;
                }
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
                FingerprintMessage::Enroll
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
            FingerprintMessage::Choose(finger) => {
                self.menu = None;
                if FINGERS.contains(&finger.as_str()) {
                    self.system.fingerprint.finger = Some(finger);
                }
                Task::none()
            }
            FingerprintMessage::Enroll => {
                if state.loading
                    || state.enrolling.is_some()
                    || state.deleting
                    || state.signing_in
                    || self.closing
                {
                    return Task::none();
                }
                let enrolled = state
                    .overview
                    .as_ref()
                    .and_then(|o| o.as_ref().ok())
                    .map(|o| o.enrolled.clone())
                    .unwrap_or_default();
                let Some(finger) = state
                    .finger
                    .clone()
                    .filter(|f| !enrolled.contains(f))
                    .or_else(|| {
                        FINGERS
                            .iter()
                            .find(|f| !enrolled.iter().any(|e| e == **f))
                            .map(|f| (*f).to_owned())
                    })
                else {
                    return Task::none();
                };
                state.error = None;
                state.added = None;
                state.enrolling = Some(Enrolling {
                    finger: finger.clone(),
                    stages: None,
                    passed: 0,
                    hint: None,
                    retries: 0,
                    done: false,
                });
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
                state.enrollment_work = Some(handle);
                task
            }
            FingerprintMessage::CancelEnrollment => {
                if let Some(work) = state.enrollment_work.take() {
                    work.abort();
                }
                state.enrolling = None;
                self.fingerprint_read(true)
            }
            FingerprintMessage::Progress(epoch, progress) => {
                let Some(enrolling) = state.enrolling.as_mut().filter(|_| epoch == state.epoch)
                else {
                    return Task::none();
                };
                match progress {
                    Progress::Started(stages) => enrolling.stages = Some(stages),
                    Progress::Stage => {
                        enrolling.passed += 1;
                        enrolling.hint = None;
                    }
                    Progress::Retry(hint) => {
                        enrolling.hint = Some(hint);
                        enrolling.retries += 1;
                    }
                    Progress::Done => {
                        state.added = Some(finger_label(&enrolling.finger).to_owned());
                        enrolling.done = true;
                        enrolling.hint = None;
                        enrolling.passed = enrolling.stages.unwrap_or(enrolling.passed);
                        state.enrollment_work = None;
                        state.finger = None;
                        let epoch = state.epoch;
                        let hold = if self.tokens().motion.reduced_motion {
                            std::time::Duration::from_millis(1200)
                        } else {
                            std::time::Duration::from_millis(1700)
                        };
                        return Task::perform(tokio::time::sleep(hold), move |()| {
                            wrap(FingerprintMessage::Finished(epoch))
                        });
                    }
                    Progress::Failed(error) => {
                        state.error = Some(error);
                        state.enrolling = None;
                        state.enrollment_work = None;
                        return self.fingerprint_read(true);
                    }
                }
                Task::none()
            }
            FingerprintMessage::Delete(finger) => {
                if state.loading || state.enrolling.is_some() || state.deleting || state.signing_in
                {
                    return Task::none();
                }
                state.deleting = true;
                state.error = None;
                state.added = None;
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
                state.approval = reader::Approval::Disabled;
                state.password = Some(SecretText::new(String::new()));
                iced::widget::operation::focus("fingerprint-approval-password")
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
                if !saved {
                    state.error = Some(tr("shell-fingerprint-preference-failed").into());
                }
                Task::none()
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
            FingerprintMessage::Finished(epoch) => {
                if epoch != state.epoch || !state.enrolling.as_ref().is_some_and(|e| e.done) {
                    return Task::none();
                }
                state.enrolling = None;
                self.fingerprint_read(true)
            }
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
            || state.enrolling.is_some()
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
        if let Some(enrolling) = &state.enrolling {
            rows = rows.push(self.enrollment_block(enrolling, overview.swipe));
        } else {
            let available: Vec<&str> = FINGERS
                .iter()
                .copied()
                .filter(|f| !overview.enrolled.iter().any(|e| e == f))
                .collect();
            if let Some(first) = available.first() {
                let chosen = state
                    .finger
                    .clone()
                    .filter(|f| available.contains(&f.as_str()))
                    .unwrap_or_else(|| (*first).to_owned());
                let choices: Vec<(String, Parent)> = available
                    .iter()
                    .map(|f| {
                        (
                            finger_label(f).to_owned(),
                            wrap(FingerprintMessage::Choose((*f).to_owned())),
                        )
                    })
                    .collect();
                let menu = "users/fingerprint-finger";
                let add = crate::settings_app::settings_row(tr("shell-fingerprint-add"))
                    .subtitle(tr("shell-fingerprint-add-detail"))
                    .icon("plus")
                    .value_menu(
                        finger_label(&chosen).to_owned(),
                        self.menu.as_deref() == Some(menu),
                        Parent::Menu(menu.into(), true),
                        Parent::Menu(menu.into(), false),
                        choices,
                    )
                    .into_element();
                rows = rows.push(
                    row![
                        iced::widget::container(add).width(Length::Fill),
                        enz_button(
                            tr("shell-fingerprint-start"),
                            wrap(FingerprintMessage::Enroll)
                        )
                        .kind(if overview.enrolled.is_empty() {
                            ButtonKind::Accent
                        } else {
                            ButtonKind::Secondary
                        })
                        .size(ButtonSize::Sm)
                        .id("fingerprint-enroll".into())
                        .enabled(writable)
                        .into_element(),
                    ]
                    .spacing(4)
                    .padding(iced::Padding {
                        right: 10.0,
                        ..iced::Padding::ZERO
                    })
                    .align_y(iced::Alignment::Center),
                );
            }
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
            if let Some(password) = &state.password {
                rows = rows
                    .push(
                        enz_text_field(
                            tr("shell-fingerprint-confirm-password"),
                            tr("shell-password"),
                            password.expose_secret(),
                            |text| wrap(FingerprintMessage::Password(SecretText::new(text))),
                        )
                        .id("fingerprint-approval-password".into())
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
            } else if state.approval == reader::Approval::Ask {
                rows = rows.push(
                    crate::settings_app::settings_row(tr("shell-fingerprint-ask-approval"))
                        .subtitle(tr("shell-fingerprint-approval-detail"))
                        .icon("shield-check")
                        .control(
                            row![
                                enz_button(
                                    tr("shell-not-now"),
                                    wrap(FingerprintMessage::Approval(false))
                                )
                                .kind(ButtonKind::Secondary)
                                .size(ButtonSize::Sm)
                                .enabled(writable)
                                .into_element(),
                                enz_button(
                                    tr("shell-fingerprint-use-sign-in-action"),
                                    wrap(FingerprintMessage::Approval(true))
                                )
                                .kind(ButtonKind::Accent)
                                .size(ButtonSize::Sm)
                                .enabled(writable)
                                .into_element(),
                            ]
                            .spacing(8),
                        )
                        .into_element(),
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
        } else if let Some(added) = state.added.as_ref().filter(|_| state.enrolling.is_none()) {
            card = card.push(
                enz_banner(tr!("shell-fingerprint-added", "arg0" => added.clone()))
                    .tone(BannerTone::Success)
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

const CANCEL_HEIGHT: f32 = 24.0;

impl SettingsApp {
    fn enrollment_block<'a>(&self, enrolling: &Enrolling, swipe: bool) -> Element<'a, Parent> {
        let tokens = self.tokens();
        let finger = finger_label(&enrolling.finger).to_owned();
        let total = enrolling.stages.filter(|total| *total > 0);
        let instruction: String = match (enrolling.done, enrolling.hint, enrolling.stages) {
            (true, _, _) => tr!("shell-fingerprint-added", "arg0" => finger.clone()),
            (false, Some(hint), _) => hint.hint(swipe).to_owned(),
            (false, None, None) => tr("shell-fingerprint-confirm-password").to_owned(),
            (false, None, Some(_)) if enrolling.passed == 0 && swipe => {
                tr("shell-fingerprint-swipe").to_owned()
            }
            (false, None, Some(_)) if enrolling.passed == 0 => {
                tr("shell-fingerprint-touch").to_owned()
            }
            (false, None, Some(_)) if swipe => tr("shell-fingerprint-swipe-again").to_owned(),
            (false, None, Some(stages))
                if stages > 0 && enrolling.passed >= stages - stages / 2 =>
            {
                tr("shell-fingerprint-touch-edges").to_owned()
            }
            (false, None, Some(_)) => tr("shell-fingerprint-touch-again").to_owned(),
        };
        let detail = match total {
            Some(total) => tr!(
                "shell-fingerprint-enroll-step",
                "arg0" => finger,
                "arg1" => enrolling.passed.min(total).to_string(),
                "arg2" => total.to_string()
            ),
            None => finger,
        };
        let progress = total.map_or(0.0, |total| {
            enrolling.passed.min(total) as f32 / total as f32
        });
        let art = enzimos_shell::fingerprint_art::fingerprint_art(
            enzimos_shell::fingerprint_art::FingerprintArt {
                progress,
                retries: enrolling.retries,
                done: enrolling.done,
                waiting: total.is_some() && enrolling.passed == 0,
                reduced_motion: tokens.motion.reduced_motion,
            },
            self.text_px(104.0),
            detail.clone(),
        );
        let mut block = column![
            art,
            enz_text(instruction)
                .size(TextSize::Headline)
                .align(enzui_widgets::text::TextAlign::Center)
                .into_element(),
        ]
        .spacing(10)
        .align_x(iced::Alignment::Center)
        .width(Length::Fill);
        block = block.push(
            enz_text(detail)
                .size(TextSize::Footnote)
                .muted_on(tokens.palette.surface)
                .align(enzui_widgets::text::TextAlign::Center)
                .into_element(),
        );
        // Keeps Cancel's height so the drawing holds still during the success animation.
        block = block.push(if enrolling.done {
            Element::from(iced::widget::Space::new().height(CANCEL_HEIGHT))
        } else {
            enz_button(
                tr("shell-cancel"),
                wrap(FingerprintMessage::CancelEnrollment),
            )
            .kind(ButtonKind::Secondary)
            .size(ButtonSize::Sm)
            .into_element()
        });
        iced::widget::container(block)
            .padding([18, 12])
            .width(Length::Fill)
            .into()
    }
}
