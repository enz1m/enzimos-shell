use super::automatic_login;
use super::{ImagePurpose, Message as Parent, SettingsApp};
use enzimos_shell::i18n::tr;
use enzimos_shell::{
    settings_catalog::Category,
    user_accounts::{self, Account, Accounts, Action, SecretText},
};
use enzui_widgets::{
    banner::{BannerTone, enz_banner},
    button::{ButtonKind, enz_button},
    secure_field::enz_secure_field,
    text::enz_text,
    text_field::enz_text_field,
};
use iced::{
    Alignment, Element, Length, Task,
    widget::{column, container, row},
};

/// How long a success notice stays before it goes away by itself.
const NOTICE_TIME: std::time::Duration = std::time::Duration::from_secs(6);

#[derive(Default)]
pub(super) struct Users {
    pub unlocked: bool,
    automatic_login: automatic_login::State,
    automatic_login_busy: bool,
    data: Option<Accounts>,
    busy: bool,
    last_read: Option<std::time::Instant>,
    error: Option<String>,
    notice: Option<String>,
    /// A muted second line under the notice.
    notice_detail: Option<String>,
    /// The notice reports a partial success.
    notice_warning: bool,
    /// Counts notices, so an earlier one's timer leaves a later one alone.
    notice_epoch: u64,
    pending: Option<Pending>,
    selected: Option<u32>,
    name: Option<String>,
    new: Option<NewUser>,
    password: Option<(u32, PasswordFields)>,
    confirm: Option<u32>,
}
#[derive(Clone)]
enum Pending {
    Create(String),
    Remove,
    Rename,
    Profile,
}
struct PasswordFields {
    value: SecretText,
    confirmation: SecretText,
    current: SecretText,
    current_revealed: bool,
    revealed: [bool; 2],
}
impl Default for PasswordFields {
    fn default() -> Self {
        Self {
            value: SecretText::new(String::new()),
            confirmation: SecretText::new(String::new()),
            current: SecretText::new(String::new()),
            current_revealed: false,
            revealed: [false; 2],
        }
    }
}
impl PasswordFields {
    fn valid(&self) -> bool {
        user_accounts::valid_password(self.value.expose_secret()) && self.value == self.confirmation
    }
    fn edit(&mut self, confirmation: bool, value: SecretText) {
        if value.expose_secret().len() <= user_accounts::MAX_PASSWORD_BYTES {
            if confirmation {
                self.confirmation = value;
            } else {
                self.value = value;
            }
        }
    }
}
#[derive(Default)]
struct NewUser {
    name: String,
    display: String,
    admin: bool,
    passwords: PasswordFields,
}
#[derive(Clone, Debug)]
pub(super) enum Message {
    Refresh,
    Loaded(Result<Accounts, String>),
    AutomaticLoginRead(automatic_login::State),
    AutomaticLoginSwitch(bool),
    AutomaticLoginChanged(Result<automatic_login::State, String>),
    Unlock,
    Unlocked(Result<(), String>),
    Select(u32),
    Name(String),
    /// Typing in your own profile's name field, whichever account is being managed.
    OwnName(u32, String),
    SaveName,
    Picture(u32),
    Apply(Action),
    New(bool),
    NewName(String),
    NewDisplay(String),
    NewAdmin(bool),
    NewSecret(bool, SecretText),
    NewReveal(bool),
    PasswordDialog(Option<u32>),
    PasswordSecret(bool, SecretText),
    PasswordReveal(bool),
    SavePassword,
    CurrentSecret(SecretText),
    CurrentReveal,
    OwnPasswordChanged(Result<user_accounts::PasswordChange, String>),
    DismissNotice,
    NoticeExpired(u64),
    Create,
    Remove(Option<u32>),
    ConfirmRemove,
}
fn msg(value: Message) -> Parent {
    Parent::Users(value)
}
impl SettingsApp {
    pub(super) fn users_leave(&mut self) {
        self.users.unlocked = false;
        self.users.new = None;
        self.users.password = None;
        self.users.last_read = None;
        self.users.error = None;
        self.clear_users_notice();
    }
    fn clear_users_notice(&mut self) {
        self.users.notice = None;
        self.users.notice_detail = None;
        self.users.notice_warning = false;
    }
    /// Reports a success for long enough to read it.
    fn show_users_success(&mut self, text: &str) -> Task<Parent> {
        self.clear_users_notice();
        self.users.notice = Some(text.into());
        self.users.notice_epoch = self.users.notice_epoch.wrapping_add(1);
        let epoch = self.users.notice_epoch;
        Task::perform(async { tokio::time::sleep(NOTICE_TIME).await }, move |()| {
            msg(Message::NoticeExpired(epoch))
        })
    }
    fn password_fields<'a>(
        &'a self,
        fields: &'a PasswordFields,
        creating: bool,
    ) -> Element<'a, Parent> {
        let changed = move |confirmation: bool, value: String| {
            let secret = SecretText::new(value);
            msg(if creating {
                Message::NewSecret(confirmation, secret)
            } else {
                Message::PasswordSecret(confirmation, secret)
            })
        };
        let reveal = move |confirmation| {
            msg(if creating {
                Message::NewReveal(confirmation)
            } else {
                Message::PasswordReveal(confirmation)
            })
        };
        let prefix = if creating {
            "user-new"
        } else {
            "user-password"
        };
        let fields_value = fields.value.expose_secret();
        let fields_row = row![
            container(
                enz_secure_field(
                    fields.value.expose_secret(),
                    move |v| changed(false, v),
                    fields.revealed[0],
                    reveal(false)
                )
                .label(enzimos_shell::i18n::current().text("shell-password"))
                .placeholder(enzimos_shell::i18n::current().text("shell-at-least-8-characters"))
                .id(format!("{prefix}-secret").into())
                .enabled(!self.users.busy && self.system_writes_allowed() && !self.closing)
                .into_element()
            )
            .width(Length::Fill),
            container(
                enz_secure_field(
                    fields.confirmation.expose_secret(),
                    move |v| changed(true, v),
                    fields.revealed[1],
                    reveal(true)
                )
                .label(enzimos_shell::i18n::current().text("shell-confirm-password"))
                .placeholder(enzimos_shell::i18n::current().text("shell-enter-the-same-password"))
                .id(format!("{prefix}-confirmation").into())
                .enabled(!self.users.busy && self.system_writes_allowed() && !self.closing)
                .into_element()
            )
            .width(Length::Fill),
        ]
        .spacing(12);
        // The fields keep their place in the tree when the hint appears, so typing keeps
        // its cursor.
        let mut fields = column![fields_row].spacing(6);
        if let Some((text, tone)) = strength_hint(fields_value) {
            fields = fields.push(
                if tone == enzui_widgets::text::TextTone::Muted {
                    enz_text(text).tone(tone)
                } else {
                    enz_text(text).tone_on(tone, self.tokens().palette.background)
                }
                .into_element(),
            );
        }
        fields.into()
    }
    pub(super) fn users_pending(&self) -> bool {
        self.users.pending.is_some()
    }
    fn user_section<'a>(
        &self,
        route: &str,
        content: impl Into<Element<'a, Parent>>,
    ) -> super::sections::SectionCard<'a, Parent> {
        self.section_card_for(route, self.anchor_setting(route, content))
    }
    pub(super) fn users_ready(&self) -> bool {
        self.users.data.is_some() || self.users.error.is_some()
    }
    pub(super) fn read_users(&mut self) -> Task<Parent> {
        if self.page != Category::Users
            || self.users.busy
            || self
                .users
                .last_read
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(30))
        {
            return Task::none();
        }
        self.users.busy = true;
        let demo = self.system_backend().demo;
        let demo_data = demo.then(|| self.users.data.clone().unwrap_or_else(sample));
        let accounts = Task::perform(
            async move {
                if let Some(data) = demo_data {
                    Ok(data)
                } else {
                    user_accounts::load().await
                }
            },
            |r| msg(Message::Loaded(r)),
        );
        if demo || self.users.automatic_login_busy {
            return accounts;
        }
        Task::batch([
            accounts,
            Task::perform(automatic_login::state(), |state| {
                msg(Message::AutomaticLoginRead(state))
            }),
        ])
    }
    pub(super) fn users_message(&mut self, event: Message) -> Task<Parent> {
        if matches!(
            &event,
            Message::Name(_)
                | Message::OwnName(..)
                | Message::NewName(_)
                | Message::NewDisplay(_)
                | Message::NewSecret(..)
                | Message::PasswordSecret(..)
                | Message::CurrentSecret(..)
        ) {
            self.highlighted = None;
            self.reveal_pending = false;
        }
        let mut expiry = Task::none();
        match event {
            Message::DismissNotice => {
                self.users.error = None;
                self.clear_users_notice();
            }
            Message::NoticeExpired(epoch) => {
                if epoch == self.users.notice_epoch && !self.users.notice_warning {
                    self.clear_users_notice();
                }
            }
            Message::AutomaticLoginRead(state) => {
                if !self.users.automatic_login_busy {
                    self.users.automatic_login = state;
                }
            }
            Message::AutomaticLoginSwitch(enabled) => {
                if !self.users.automatic_login_busy
                    && self.system_writes_allowed()
                    && self.users.data.as_ref().is_some_and(|a| a.administrator)
                    && self.users.automatic_login.can_switch(enabled)
                {
                    self.users.automatic_login_busy = true;
                    return Task::perform(automatic_login::set(enabled), |result| {
                        msg(Message::AutomaticLoginChanged(result))
                    });
                }
            }
            Message::AutomaticLoginChanged(result) => {
                self.users.automatic_login_busy = false;
                match result {
                    Ok(state) => self.users.automatic_login = state,
                    Err(error) => self.users.error = Some(error),
                }
            }
            Message::Loaded(result) => {
                let mutation = self.users.pending.is_some();
                if mutation && let Err(error) = &result {
                    self.error = Some(error.clone());
                    self.closing = false;
                }
                self.users.busy = false;
                self.users.last_read = Some(std::time::Instant::now());
                match result {
                    Ok(data) => {
                        if self
                            .users
                            .selected
                            .is_none_or(|uid| !data.users.iter().any(|u| u.uid == uid))
                        {
                            self.users.selected = initial_selection(&data);
                            self.users.name = None;
                            self.users.password = None;
                        }
                        if !data.administrator {
                            self.users.unlocked = false;
                            self.users.new = None;
                            if self
                                .users
                                .password
                                .as_ref()
                                .is_some_and(|(uid, _)| *uid != data.current)
                            {
                                self.users.password = None;
                            }
                        }
                        if let Some(action) = self.users.pending.take() {
                            let notice = match action {
                                Pending::Create(name) => {
                                    self.users.selected = data
                                        .users
                                        .iter()
                                        .find(|u| u.name == name)
                                        .map(|u| u.uid)
                                        .or(self.users.selected);
                                    self.users.new = None;
                                    self.users.name = None;
                                    self.users.password = None;
                                    self.highlighted = Some("users/profile");
                                    self.reveal_pending = true;
                                    tr("shell-account-created-the-user-can-sign-in-with-the-chosen-password")
                                }
                                Pending::Remove => tr("shell-account-removed-home-files-were-kept"),
                                Pending::Rename => {
                                    self.users.name = None;
                                    tr("shell-profile-updated")
                                }
                                Pending::Profile => tr("shell-profile-updated"),
                            };
                            expiry = self.show_users_success(notice);
                        }
                        self.users.data = Some(data);
                        self.users.error = None;
                    }
                    Err(e) => {
                        self.users.error = Some(e);
                        self.users.notice = None;
                        self.users.notice_detail = None;
                        self.users.pending = None;
                    }
                }
            }
            Message::Refresh => {
                self.users.last_read = None;
                return self.read_users();
            }
            Message::Unlock if !self.users.busy && self.system_writes_allowed() => {
                self.users.busy = true;
                let demo = self.system_backend().demo;
                return Task::perform(
                    async move {
                        if demo {
                            Ok(())
                        } else {
                            user_accounts::unlock().await
                        }
                    },
                    |r| msg(Message::Unlocked(r)),
                );
            }
            Message::Unlocked(result) => {
                self.users.busy = false;
                match result {
                    Ok(()) => {
                        self.users.unlocked = true;
                        self.users.error = None;
                        if self.highlighted == Some("users/new") {
                            self.reveal_pending = true;
                        }
                    }
                    Err(e) => {
                        self.users.error = Some(e);
                        self.users.notice = None;
                        self.users.notice_detail = None;
                        self.users.pending = None;
                    }
                }
            }
            Message::Select(uid) => {
                self.users.selected = Some(uid);
                self.users.new = None;
                self.users.password = None;
                self.users.name = None;
                self.users.confirm = None;
                self.users.notice = None;
                self.users.notice_detail = None;
            }
            Message::Name(name) => self.users.name = Some(name.chars().take(160).collect()),
            Message::OwnName(uid, name) => {
                if self.users.selected != Some(uid) {
                    self.users.selected = Some(uid);
                    self.users.password = None;
                    self.users.confirm = None;
                }
                self.users.name = Some(name.chars().take(160).collect());
            }
            Message::SaveName => {
                if let (Some(uid), Some(name)) = (self.users.selected, self.users.name.clone()) {
                    return self.users_message(Message::Apply(Action::Rename(uid, name)));
                }
            }
            Message::Picture(uid) => return self.start_image_picker(ImagePurpose::Avatar(uid)),
            Message::Apply(action)
                if !self.users.busy
                    && !self.wallpaper.busy
                    && !self.closing
                    && self.system_writes_allowed() =>
            {
                let Some(data) = &self.users.data else {
                    return Task::none();
                };
                let own = matches!(&action,Action::Rename(uid,_)|Action::Avatar(uid,_) if *uid==data.current);
                if !own && !(data.administrator && self.users.unlocked) {
                    self.users.error = Some(tr("shell-unlock-administrator-settings-first").into());
                    return Task::none();
                }
                self.users.pending = Some(match &action {
                    Action::Create { name, .. } => Pending::Create(name.clone()),
                    Action::Remove(_) => Pending::Remove,
                    Action::Rename(..) => Pending::Rename,
                    _ => Pending::Profile,
                });
                if matches!(&action, Action::Create { .. })
                    && let Some(new) = &mut self.users.new
                {
                    new.passwords = Default::default();
                }
                if matches!(&action, Action::Password(..)) {
                    self.users.password = None;
                }
                self.users.busy = true;
                self.users.error = None;
                self.users.notice = None;
                self.users.notice_detail = None;
                self.users.notice_warning = false;
                let demo = self.system_backend().demo;
                let sample = self.users.data.clone();
                // Locking an account turns off its automatic login.
                let reread = matches!(&action, Action::Locked(..)) && !demo;
                let change = Task::perform(
                    async move {
                        if demo {
                            simulate(sample.unwrap_or_default(), action)
                        } else {
                            user_accounts::change(action).await
                        }
                    },
                    |r| msg(Message::Loaded(r)),
                );
                if reread {
                    return change.chain(Task::perform(automatic_login::state(), |state| {
                        msg(Message::AutomaticLoginRead(state))
                    }));
                }
                return change;
            }
            Message::New(open) => {
                self.users.new = open.then(NewUser::default);
                self.users.password = None;
                self.users.confirm = None;
                if open {
                    self.highlighted = Some("users/new");
                    self.reveal_pending = true;
                }
            }
            Message::NewSecret(confirm, value) => {
                if let Some(new) = &mut self.users.new {
                    new.passwords.edit(confirm, value);
                }
            }
            Message::NewReveal(confirm) => {
                if let Some(new) = &mut self.users.new {
                    new.passwords.revealed[usize::from(confirm)] ^= true;
                }
            }
            Message::PasswordDialog(uid) => {
                self.users.password = uid.map(|id| (id, PasswordFields::default()));
                self.users.new = None;
                if uid.is_some() {
                    self.highlighted = Some(
                        if self
                            .users
                            .data
                            .as_ref()
                            .is_some_and(|data| uid == Some(data.current))
                        {
                            "users/password"
                        } else {
                            "users/profile"
                        },
                    );
                    self.reveal_pending = true;
                }
            }
            Message::PasswordSecret(confirm, value) => {
                if let Some((_, fields)) = &mut self.users.password {
                    fields.edit(confirm, value);
                }
            }
            Message::PasswordReveal(confirm) => {
                if let Some((_, fields)) = &mut self.users.password {
                    fields.revealed[usize::from(confirm)] ^= true;
                }
            }
            Message::CurrentSecret(value) => {
                if let Some((_, fields)) = &mut self.users.password
                    && value.expose_secret().len() <= user_accounts::MAX_PASSWORD_BYTES
                {
                    fields.current = value;
                }
            }
            Message::CurrentReveal => {
                if let Some((_, fields)) = &mut self.users.password {
                    fields.current_revealed = !fields.current_revealed;
                }
            }
            Message::SavePassword
                if !self.users.busy && !self.closing && self.system_writes_allowed() =>
            {
                if let Some((uid, fields)) = &self.users.password
                    && fields.valid()
                    && let Some(data) = &self.users.data
                {
                    if *uid != data.current {
                        return self.users_message(Message::Apply(Action::Password(
                            *uid,
                            fields.value.clone(),
                        )));
                    }
                    if !user_accounts::valid_current_password(fields.current.expose_secret())
                        || !data
                            .users
                            .iter()
                            .any(|account| account.uid == *uid && account.local)
                    {
                        return Task::none();
                    }
                    let current = fields.current.clone();
                    let new = fields.value.clone();
                    let demo = self.system_backend().demo;
                    self.users.password = None;
                    self.users.pending = Some(Pending::Profile);
                    self.users.busy = true;
                    self.users.error = None;
                    self.users.notice = None;
                    self.users.notice_detail = None;
                    return Task::perform(
                        async move {
                            if demo {
                                Ok(user_accounts::PasswordChange::Complete)
                            } else {
                                user_accounts::change_own_password(current, new).await
                            }
                        },
                        |result| msg(Message::OwnPasswordChanged(result)),
                    );
                }
            }
            Message::OwnPasswordChanged(result) => {
                self.users.pending = None;
                self.users.busy = false;
                match result {
                    Ok(change) => {
                        self.fingerprint_password_changed();
                        if change == user_accounts::PasswordChange::KeyringNotUpdated {
                            self.users.notice =
                                Some(tr("shell-own-password-changed-keyring-title").into());
                            self.users.notice_detail =
                                Some(tr("shell-own-password-changed-keyring-detail").into());
                            self.users.notice_warning = true;
                        } else {
                            expiry = self.show_users_success(tr("shell-own-password-changed"));
                        }
                    }
                    Err(error) => {
                        self.users.error = Some(error.clone());
                        if self.closing {
                            self.error = Some(error);
                            self.closing = false;
                        }
                    }
                }
            }
            Message::NewName(name) => {
                if let Some(n) = &mut self.users.new {
                    n.name = name.chars().take(32).collect();
                }
            }
            Message::NewDisplay(name) => {
                if let Some(n) = &mut self.users.new {
                    let derived = n.name == user_accounts::suggested_name(&n.display);
                    n.display = name.chars().take(160).collect();
                    if derived {
                        n.name = user_accounts::suggested_name(&n.display);
                    }
                }
            }
            Message::NewAdmin(on) => {
                if let Some(n) = &mut self.users.new {
                    n.admin = on;
                }
            }
            Message::Create if !self.users.busy => {
                if let Some(n) = &self.users.new
                    && n.passwords.valid()
                {
                    return self.users_message(Message::Apply(Action::Create {
                        name: n.name.clone(),
                        display: n.display.clone(),
                        admin: n.admin,
                        password: n.passwords.value.clone(),
                    }));
                }
            }
            Message::Remove(uid) => self.users.confirm = uid,
            Message::ConfirmRemove => {
                if let Some(uid) = self.users.confirm.take() {
                    return self.users_message(Message::Apply(Action::Remove(uid)));
                }
            }
            _ => {}
        }
        if self.closing
            && !self.users_pending()
            && !self.busy
            && !self.wallpaper.pending()
            && !self.plugins.busy()
        {
            return iced::exit();
        }
        expiry
    }
    fn avatar<'a>(&self, account: &Account) -> Element<'a, Parent> {
        let picture = account
            .icon
            .as_deref()
            .and_then(|path| enzimos_shell::profile_image::avatar(std::path::Path::new(path)));
        enzimos_shell::default_avatar::element(
            &account.name,
            &account.display,
            picture,
            self.tokens().palette.is_dark(),
            64.0,
            1.0,
        )
    }
    /// Picture, name and the actions that change them, side by side.
    fn identity_editor<'a>(
        &'a self,
        account: &'a Account,
        edit: bool,
        own: bool,
    ) -> Element<'a, Parent> {
        let u = &self.users;
        let drafting = u.selected == Some(account.uid);
        let name = u
            .name
            .as_deref()
            .filter(|_| drafting)
            .unwrap_or(&account.display);
        let uid = account.uid;
        let field = enz_text_field(
            enzimos_shell::i18n::current().text("shell-full-name"),
            enzimos_shell::i18n::current().text("shell-name"),
            name,
            move |s| {
                msg(if own {
                    Message::OwnName(uid, s)
                } else {
                    Message::Name(s)
                })
            },
        )
        .id(if own {
            "user-full-name"
        } else {
            "user-managed-name"
        }
        .into())
        .enabled(edit)
        .into_element();
        let mut actions = row![
            enz_button(
                tr("shell-change-picture"),
                msg(Message::Picture(account.uid))
            )
            .icon("image")
            .id(format!("user-picture-{}", account.uid).into())
            .kind(ButtonKind::Secondary)
            .size(enzui_widgets::button::ButtonSize::Sm)
            .enabled(edit && !self.wallpaper.pending())
            .into_element(),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if account.icon.is_some() {
            actions = actions.push(
                enz_button(
                    tr("shell-use-initials"),
                    msg(Message::Apply(Action::Avatar(account.uid, String::new()))),
                )
                .id(format!("user-initials-{}", account.uid).into())
                .kind(ButtonKind::Plain)
                .size(enzui_widgets::button::ButtonSize::Sm)
                .enabled(edit)
                .into_element(),
            );
        }
        actions = actions.push(iced::widget::Space::new().width(Length::Fill));
        let changed = drafting
            && u.name
                .as_deref()
                .is_some_and(|draft| draft.trim() != account.display && !draft.trim().is_empty());
        if changed {
            actions = actions.push(
                enz_button(tr("shell-save-name"), msg(Message::SaveName))
                    .size(enzui_widgets::button::ButtonSize::Sm)
                    .id("user-save-name".into())
                    .enabled(edit)
                    .into_element(),
            );
        }
        row![
            container(self.avatar(account)).padding(iced::Padding {
                top: 4.0,
                right: 4.0,
                bottom: 0.0,
                left: 4.0,
            }),
            column![field, actions]
                .spacing(10)
                .width(Length::Fill.max(520.0)),
        ]
        .spacing(16)
        .align_y(Alignment::Start)
        .into()
    }
    fn profile_editor<'a>(
        &'a self,
        data: &'a Accounts,
        account: &'a Account,
        writable: bool,
    ) -> Element<'a, Parent> {
        let mut controls =
            column![self.identity_editor(account, writable && account.local, true)].spacing(12);
        if !account.local {
            controls = controls.push(
                enz_text(tr("shell-this-account-is-managed-by-your-organization")).into_element(),
            );
        }
        if account.local {
            let fields = self
                .users
                .password
                .as_ref()
                .filter(|(uid, _)| *uid == account.uid)
                .map(|(_, fields)| fields);
            let mut password = column![
                super::settings_row(tr("shell-password"))
                    .icon("key-round")
                    .action(
                        tr("shell-change-own-password"),
                        msg(Message::PasswordDialog(Some(account.uid)))
                    )
                    .enabled(writable && fields.is_none())
                    .into_element()
            ]
            .spacing(8);
            if let Some(fields) = fields {
                password = password
                    .push(
                        enz_secure_field(
                            fields.current.expose_secret(),
                            |value| msg(Message::CurrentSecret(SecretText::new(value))),
                            fields.current_revealed,
                            msg(Message::CurrentReveal),
                        )
                        .label(tr("shell-current-password"))
                        .id("user-current-password".into())
                        .enabled(writable)
                        .into_element(),
                    )
                    .push(self.password_fields(fields, false))
                    .push(
                        row![
                            iced::widget::Space::new().width(Length::Fill),
                            enz_button(tr("shell-cancel"), msg(Message::PasswordDialog(None)))
                                .kind(ButtonKind::Secondary)
                                .into_element(),
                            enz_button(tr("shell-save-password"), msg(Message::SavePassword))
                                .enabled(
                                    writable
                                        && fields.valid()
                                        && user_accounts::valid_current_password(
                                            fields.current.expose_secret()
                                        )
                                )
                                .into_element(),
                        ]
                        .spacing(8),
                    );
            }
            controls = controls.push(self.mark_setting("users/password", password));
        }
        // An unlocked administrator may still hand the role on.
        if data.administrator && self.users.unlocked && account.local {
            controls = controls.push(
                super::settings_row(tr("shell-administrator"))
                    .subtitle(tr("shell-can-install-software-and-manage-other-accounts"))
                    .icon("shield-check")
                    .switch(account.admin, move |v| {
                        msg(Message::Apply(Action::Administrator(account.uid, v)))
                    })
                    .enabled(writable && (data.may_disable(account.uid) || !account.admin))
                    .into_element(),
            );
        }
        controls.into()
    }
    fn manage_editor<'a>(
        &'a self,
        data: &'a Accounts,
        account: &'a Account,
        writable: bool,
    ) -> Element<'a, Parent> {
        let u = &self.users;
        let admin = data.administrator && u.unlocked;
        let edit = writable && admin && account.local;
        let mut controls = column![self.identity_editor(account, edit, false)].spacing(12);
        if data.administrator && !u.unlocked && account.local {
            controls = controls.push(
                super::settings_row(tr("shell-unlock-to-manage-account"))
                    .subtitle(tr("shell-unlock-to-manage-account-detail"))
                    .icon("lock-keyhole")
                    .control(
                        enz_button(tr("shell-unlock"), msg(Message::Unlock))
                            .id("users-unlock".into())
                            .kind(ButtonKind::Secondary)
                            .size(enzui_widgets::button::ButtonSize::Sm)
                            .enabled(writable)
                            .into_element(),
                    )
                    .into_element(),
            );
        }
        if !account.local {
            controls = controls.push(
                enz_text(tr("shell-this-account-is-managed-by-your-organization")).into_element(),
            );
        }
        if admin && account.local {
            let mut rows = column![
                super::settings_row(tr("shell-administrator"))
                    .subtitle(tr("shell-can-install-software-and-manage-other-accounts"))
                    .icon("shield-check")
                    .switch(account.admin, move |v| {
                        msg(Message::Apply(Action::Administrator(account.uid, v)))
                    })
                    .enabled(writable && (data.may_disable(account.uid) || !account.admin))
                    .into_element(),
                super::settings_row(tr("shell-allow-sign-in"))
                    .subtitle(if account.password_mode == 0 {
                        tr("shell-disabling-this-account-keeps-its-files")
                    } else {
                        tr("shell-set-a-regular-password-before-changing-sign-in-availability")
                    })
                    .icon("log-in")
                    .switch(!account.locked, move |v| {
                        msg(Message::Apply(Action::Locked(account.uid, !v)))
                    })
                    .enabled(
                        writable
                            && account.password_mode == 0
                            && (data.may_disable(account.uid) || account.locked),
                    )
                    .into_element(),
            ]
            .spacing(2);
            let editing_password = u
                .password
                .as_ref()
                .is_some_and(|(uid, _)| *uid == account.uid);
            let mut password = super::settings_row(tr("shell-password")).icon("key-round");
            if account.locked || account.password_mode != 0 {
                password = password.subtitle(tr(
                    "shell-setting-a-password-enables-sign-in-for-this-account",
                ));
            }
            rows = rows.push(
                password
                    .control(
                        enz_button(
                            tr("shell-set-password"),
                            msg(Message::PasswordDialog(Some(account.uid))),
                        )
                        .id(format!("user-set-password-{}", account.uid).into())
                        .kind(ButtonKind::Secondary)
                        .size(enzui_widgets::button::ButtonSize::Sm)
                        .enabled(writable && !editing_password)
                        .into_element(),
                    )
                    .into_element(),
            );
            controls = controls.push(rows);
            if let Some((_, fields)) = u.password.as_ref().filter(|(uid, _)| *uid == account.uid) {
                // A reset without the previous password cannot re-encrypt the saved passwords.
                if account.uid != data.current && account.password_mode == 0 {
                    controls = controls.push(
                        enz_banner(tr("shell-password-reset-keyring-warning"))
                            .tone(BannerTone::Warning)
                            .into_element(),
                    );
                }
                controls = controls.push(self.password_fields(fields, false)).push(
                    row![
                        iced::widget::Space::new().width(Length::Fill),
                        enz_button(tr("shell-cancel"), msg(Message::PasswordDialog(None)))
                            .id("user-password-cancel".into())
                            .kind(ButtonKind::Secondary)
                            .into_element(),
                        enz_button(tr("shell-save-password"), msg(Message::SavePassword))
                            .id("user-password-save".into())
                            .enabled(writable && fields.valid())
                            .into_element()
                    ]
                    .spacing(8),
                );
            }
            controls = controls.push(
                super::settings_row(tr("shell-remove-account-2"))
                    .subtitle(tr("shell-remove-account-detail"))
                    .icon("user-x")
                    .control(
                        enz_button(
                            tr("shell-remove-2"),
                            msg(Message::Remove(Some(account.uid))),
                        )
                        .id(format!("user-remove-{}", account.uid).into())
                        .kind(ButtonKind::DestructiveOutlined)
                        .size(enzui_widgets::button::ButtonSize::Sm)
                        .enabled(writable && data.removable(account.uid) && u.confirm.is_none())
                        .into_element(),
                    )
                    .into_element(),
            );
        }
        if u.confirm == Some(account.uid) {
            controls = controls.push(enz_banner(tr("shell-remove-this-account-its-home-files-will-remain-on-disk-this-cannot-be-undone")).tone(BannerTone::Warning).into_element());
            controls = controls.push(
                row![
                    iced::widget::Space::new().width(Length::Fill),
                    enz_button(tr("shell-cancel"), msg(Message::Remove(None)))
                        .id("user-remove-cancel".into())
                        .kind(ButtonKind::Secondary)
                        .into_element(),
                    enz_button(tr("shell-remove-account-2"), msg(Message::ConfirmRemove))
                        .id("user-remove-confirm".into())
                        .kind(ButtonKind::Destructive)
                        .enabled(writable && admin && data.removable(account.uid))
                        .into_element()
                ]
                .spacing(8),
            );
        }
        controls = controls.push(row![
            iced::widget::Space::new().width(Length::Fill),
            enz_button(tr("shell-done"), msg(Message::Select(data.current)))
                .kind(ButtonKind::Secondary)
                .size(enzui_widgets::button::ButtonSize::Sm)
                .id("user-manage-done".into())
                .into_element(),
        ]);
        controls.into()
    }
    /// The outcome of the last change on the Users page.
    pub(super) fn users_notice(&self) -> Option<enzui_widgets::notice_stack::EnzNotice<Parent>> {
        use enzui_widgets::{notice_stack::EnzNotice, toast::ToastTone};
        let u = &self.users;
        if self.page != Category::Users || u.data.is_none() {
            return None;
        }
        if let Some(error) = &u.error {
            return Some(
                EnzNotice::new("users-error", error.clone(), ToastTone::Error)
                    .on_dismiss(msg(Message::DismissNotice)),
            );
        }
        let notice = u.notice.as_ref()?;
        let tone = if u.notice_warning {
            ToastTone::Warning
        } else {
            ToastTone::Success
        };
        let mut notice = EnzNotice::new("users-notice", notice.clone(), tone)
            .on_dismiss(msg(Message::DismissNotice));
        if let Some(detail) = &u.notice_detail {
            notice = notice.description(detail.clone());
        }
        Some(notice)
    }
    pub(super) fn users_page(&self) -> Element<'_, Parent> {
        let u = &self.users;
        let mut body = column![].spacing(32);
        // Once the accounts are shown, a save's outcome appears in the notice overlay instead,
        // where it stays visible when the save was made further down the page.
        if u.data.is_none()
            && let Some(error) = &u.error
        {
            body = body.push(enz_banner(error).tone(BannerTone::Danger).into_element());
        }
        let Some(data) = &u.data else {
            let notice = if u.busy {
                tr("shell-reading-local-accounts")
            } else {
                tr("shell-your-os-needs-accountsservice-to-manage-local-users")
            };
            return body
                .push(self.user_section("users/profile",enz_text(tr("shell-select-an-available-account-to-edit-its-profile")).into_element()).title(tr("shell-profile")).into_element())
                .push(self.user_section("users/accounts",column![enz_text(notice).into_element(),enz_button(enzimos_shell::i18n::tr("shell-retry"),msg(Message::Refresh)).id("users-retry".into()).enabled(!u.busy).into_element()].spacing(10)).title(tr("shell-accounts")).into_element())
                .push(self.user_section("users/new",enz_text(tr("shell-account-creation-needs-the-system-account-service-and-administrator-authoriz")).into_element()).title(tr("shell-add-user")).into_element()).into();
        };
        let writable =
            self.system_writes_allowed() && !u.busy && !self.wallpaper.busy && !self.closing;
        let admin = data.administrator && u.unlocked;
        let own_account = data.users.iter().find(|a| a.uid == data.current);
        if let Some(account) = own_account {
            body = body.push(
                self.user_section(
                    "users/profile",
                    self.profile_editor(data, account, writable),
                )
                .title(tr("shell-your-profile"))
                .description(tr("shell-your-profile-description"))
                .into_element(),
            );
        }
        use automatic_login::State;
        let state = u.automatic_login;
        if state != State::Unsupported {
            let mut row = super::settings_row(tr("shell-automatic-login"))
                .id_prefix("control-users/automatic_login")
                .icon("log-in")
                .subtitle_wrap(true)
                .subtitle(match state {
                    State::Encrypted => tr("shell-automatic-login-encryption"),
                    State::AnotherAccount => tr("shell-automatic-login-another-account"),
                    State::TpmOn | State::TpmOff => tr("shell-automatic-login-tpm-explanation"),
                    _ => tr("shell-automatic-login-explanation"),
                });
            if state != State::Encrypted {
                row = row
                    .switch(state.enabled(), |on| {
                        msg(Message::AutomaticLoginSwitch(on))
                    })
                    .enabled(writable && data.administrator && !u.automatic_login_busy);
            }
            body = body.push(
                self.user_section(
                    "users/automatic_login",
                    self.mark_setting("users/automatic_login", row.into_element()),
                )
                .title(tr("shell-automatic-login"))
                .into_element(),
            );
        }
        let mut people = column![].spacing(2);
        for account in &data.users {
            let own = account.uid == data.current;
            let subtitle = enzimos_shell::tr!(
                "account-summary",
                "name" => account.name.as_str(),
                "role" => if account.admin { tr("shell-administrator") } else { tr("shell-standard") },
                "own" => if own { "yes" } else { "no" },
                "disabled" => if account.locked { "yes" } else { "no" },
            );
            let row = super::settings_row(account.display.clone())
                .subtitle(subtitle)
                .icon(if account.admin {
                    "shield-check"
                } else {
                    "user-round"
                })
                .id_prefix(format!("user-account-{}", account.uid));
            let row = if own {
                row
            } else {
                row.action(tr("shell-manage"), msg(Message::Select(account.uid)))
                    .enabled(!u.busy)
            };
            people = people.push(row.into_element());
        }
        if !(admin && u.new.is_some()) {
            let locked = data.administrator && !u.unlocked;
            let mut add = super::settings_row(tr("shell-add-a-person"))
                .subtitle(if admin {
                    tr("shell-each-person-gets-their-own-files-apps-and-desktop")
                } else if data.administrator {
                    tr("shell-unlock-administrator-settings-to-add-another-person")
                } else {
                    tr("shell-only-an-administrator-can-add-accounts")
                })
                .icon("user-plus");
            if data.administrator {
                add = add.control(
                    enz_button(
                        if locked {
                            tr("shell-unlock")
                        } else {
                            tr("shell-add-user-2")
                        },
                        msg(if locked {
                            Message::Unlock
                        } else {
                            Message::New(true)
                        }),
                    )
                    .icon(if locked { "lock-keyhole" } else { "" })
                    .kind(ButtonKind::Secondary)
                    .size(enzui_widgets::button::ButtonSize::Sm)
                    .id("user-add".into())
                    .enabled(writable)
                    .into_element(),
                );
            }
            people = people.push(self.anchor_setting("users/new", add.into_element()));
        }
        body = body.push(
            self.user_section("users/accounts", people)
                .title(tr("shell-accounts"))
                .description(tr("shell-accounts-description"))
                .into_element(),
        );
        if admin && let Some(n) = &u.new {
            body = body.push(
                self.user_section(
                    "users/new",
                    column![
                        enz_text_field(
                            enzimos_shell::i18n::current().text("shell-full-name"),
                            enzimos_shell::i18n::current().text("shell-alex-morgan"),
                            &n.display,
                            |v| msg(Message::NewDisplay(v))
                        )
                        .id("user-new-display".into())
                        .enabled(writable)
                        .into_element(),
                        enz_text_field(
                            enzimos_shell::i18n::current().text("shell-username"),
                            "alex",
                            &n.name,
                            |v| msg(Message::NewName(v))
                        )
                        .description(
                            enzimos_shell::i18n::current()
                                .text("shell-lowercase-letters-numbers-hyphens-or-underscores")
                        )
                        .id("user-new-name".into())
                        .enabled(writable)
                        .into_element(),
                        self.password_fields(&n.passwords, true),
                        super::settings_row(enzimos_shell::i18n::tr("shell-administrator"))
                            .subtitle(tr("shell-can-install-software-and-manage-other-accounts"))
                            .switch(n.admin, |v| msg(Message::NewAdmin(v)))
                            .enabled(writable)
                            .into_element(),
                        row![
                            iced::widget::Space::new().width(Length::Fill),
                            enz_button(tr("shell-cancel"), msg(Message::New(false)))
                                .id("user-new-cancel".into())
                                .kind(ButtonKind::Secondary)
                                .into_element(),
                            enz_button(tr("shell-add-user"), msg(Message::Create))
                                .id("user-new-create".into())
                                .enabled(
                                    writable
                                        && user_accounts::valid_name(&n.name)
                                        && !n.display.trim().is_empty()
                                        && n.passwords.valid()
                                )
                                .into_element()
                        ]
                        .spacing(8),
                    ]
                    .spacing(12),
                )
                .title(tr("shell-add-a-person"))
                .into_element(),
            );
        }
        if let Some(account) = data
            .users
            .iter()
            .find(|a| Some(a.uid) == u.selected && a.uid != data.current)
        {
            body = body.push(
                self.user_section("users/manage", self.manage_editor(data, account, writable))
                    .title(&enzimos_shell::tr!("shell-manage-account-named", "arg0" => account.display.clone()))
                    .into_element(),
            );
        }
        container(body).width(Length::Fill).into()
    }
}
/// The account a fresh Users page shows: your own, else the first.
fn initial_selection(data: &Accounts) -> Option<u32> {
    data.users
        .iter()
        .find(|account| account.uid == data.current)
        .or_else(|| data.users.first())
        .map(|account| account.uid)
}
fn sample() -> Accounts {
    let user = |uid, name: &str, display: &str, admin| Account {
        uid,
        name: name.into(),
        display: display.into(),
        admin,
        locked: false,
        password_mode: 0,
        icon: None,
        local: true,
    };
    Accounts {
        users: vec![
            user(1000, "alex", tr("shell-alex-morgan"), true),
            user(1001, "sam", tr("shell-sam-rivera"), false),
        ],
        current: 1000,
        sessions: vec![1000],
        administrator: true,
    }
}
fn simulate(mut data: Accounts, action: Action) -> Result<Accounts, String> {
    data.validate_action(&action)?;
    match action {
        Action::Create {
            name,
            display,
            admin,
            ..
        } => {
            let uid = data.users.iter().map(|u| u.uid).max().unwrap_or(1000) + 1;
            data.users.push(Account {
                uid,
                name,
                display,
                admin,
                locked: false,
                password_mode: 0,
                icon: None,
                local: true,
            });
        }
        Action::Remove(uid) => data.users.retain(|a| a.uid != uid),
        action => {
            for a in &mut data.users {
                match &action {
                    Action::Rename(uid, name) if a.uid == *uid => a.display.clone_from(name),
                    Action::Avatar(uid, path) if a.uid == *uid => {
                        a.icon = (!path.is_empty()).then(|| path.clone());
                    }
                    Action::Administrator(uid, v) if a.uid == *uid => a.admin = *v,
                    Action::Locked(uid, v) if a.uid == *uid => a.locked = *v,
                    Action::Password(uid, _) if a.uid == *uid => {
                        a.password_mode = 0;
                        a.locked = false;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(data)
}

/// The line under a new password: how easy it is to guess, once it is long enough to judge.
fn strength_hint(value: &str) -> Option<(&'static str, enzui_widgets::text::TextTone)> {
    use enzui_widgets::text::TextTone;
    use user_accounts::Strength;
    if value.chars().count() < 8 {
        return None;
    }
    Some(match user_accounts::password_strength(value) {
        Strength::TooEasy => (tr("shell-password-too-easy"), TextTone::Danger),
        Strength::Fair => (tr("shell-password-strength-fair"), TextTone::Warning),
        Strength::Good => (tr("shell-password-strength-good"), TextTone::Muted),
        Strength::Strong => (tr("shell-password-strength-strong"), TextTone::Success),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn exits(task: Task<Parent>) -> bool {
        use iced::futures::StreamExt;
        iced::futures::executor::block_on(async {
            let Some(mut stream) = iced_runtime::task::into_stream(task) else {
                return false;
            };
            while let Some(action) = stream.next().await {
                if matches!(action, iced_runtime::Action::Exit) {
                    return true;
                }
            }
            false
        })
    }
    #[test]
    fn a_keyring_left_on_the_old_password_is_a_warning() {
        let temp = tempfile::tempdir().unwrap();
        let (mut app, _) = SettingsApp::new(
            enzimos_shell::settings::Store::at(temp.path().join("settings.json")).unwrap(),
        );
        let _ = app.users_message(Message::OwnPasswordChanged(Ok(
            user_accounts::PasswordChange::KeyringNotUpdated,
        )));
        assert!(app.users.notice_warning);
        assert!(app.users.notice.as_deref() == Some("Saved passwords weren’t updated"));
        assert!(app.users.notice_detail.is_some());
        let _ = app.users_message(Message::OwnPasswordChanged(Ok(
            user_accounts::PasswordChange::Complete,
        )));
        assert!(!app.users.notice_warning);
        assert_eq!(app.users.notice.as_deref(), Some("Password changed."));
        assert!(app.users.notice_detail.is_none());
    }

    #[test]
    fn settings_users_behaviour() {
        // The current account deliberately sorts after another user.
        {
            let mut data = sample();
            data.users.insert(
                0,
                Account {
                    uid: 999,
                    name: "sam".into(),
                    display: "Sam".into(),
                    admin: false,
                    locked: false,
                    password_mode: 0,
                    icon: None,
                    local: true,
                },
            );
            assert_eq!(initial_selection(&data), Some(data.current));
            data.current = 4242;
            assert_eq!(initial_selection(&data), Some(999));
        }
        {
            let temp = tempfile::tempdir().unwrap();
            let (mut app, _) = SettingsApp::new(
                enzimos_shell::settings::Store::at(temp.path().join("settings.json")).unwrap(),
            );
            app.users.new = Some(NewUser::default());
            let _ = app.users_message(Message::NewSecret(
                false,
                SecretText::new("test-only-private-draft".into()),
            ));
            assert!(
                app.users
                    .new
                    .as_ref()
                    .unwrap()
                    .passwords
                    .value
                    .expose_secret()
                    .contains("private")
            );
            assert!(
                !format!(
                    "{:?}",
                    Message::NewSecret(false, SecretText::new("test-only-private-draft".into()))
                )
                .contains("private")
            );
            app.users_leave();
            assert!(app.users.new.is_none());
            assert!(app.users.password.is_none());
        }
        {
            let temp = tempfile::tempdir().unwrap();
            let (mut app, _) = SettingsApp::new(
                enzimos_shell::settings::Store::at(temp.path().join("settings.json")).unwrap(),
            );
            app.users.pending = Some(Pending::Create("sam".into()));
            app.users.busy = true;
            let close = app.update(Parent::Close);
            assert!(app.closing);
            assert!(!exits(close));
            let complete = app.users_message(Message::Loaded(Ok(sample())));
            assert!(!app.users_pending());
            assert!(exits(complete));
            app.closing = false;
            app.users.pending = Some(Pending::Rename);
            app.users.name = Some("Edited".into());
            app.users.busy = true;
            let _ = app.update(Parent::Close);
            assert!(app.closing);
            let failed = app.users_message(Message::Loaded(Err("Authorization cancelled".into())));
            assert!(!exits(failed));
            assert!(!app.closing);
            assert_eq!(app.users.name.as_deref(), Some("Edited"));
            assert!(app.error.as_deref().unwrap().contains("cancelled"));
        }
    }

    #[test]
    fn account_action_notice_waits_for_completion() {
        let temp = tempfile::tempdir().unwrap();
        let (mut app, _) = SettingsApp::new(
            enzimos_shell::settings::Store::at(temp.path().join("settings.json")).unwrap(),
        );
        app.users.data = Some(sample());
        app.users.unlocked = true;

        let _ = app.users_message(Message::Apply(Action::Create {
            name: "alice".into(),
            display: "Alice".into(),
            admin: false,
            password: SecretText::new("correct-horse-99".into()),
        }));
        assert!(app.users.busy);
        assert!(app.users.notice.is_none());

        let _ = app.users_message(Message::Loaded(Err("Authorization timed out".into())));
        assert!(!app.users.busy);
        assert!(app.users.notice.is_none());
        assert!(app.users.error.as_deref().unwrap().contains("timed out"));

        let _ = app.users_message(Message::Apply(Action::Create {
            name: "alice".into(),
            display: "Alice".into(),
            admin: false,
            password: SecretText::new("correct-horse-99".into()),
        }));
        assert!(app.users.notice.is_none());
        let _ = app.users_message(Message::Loaded(Ok(sample())));
        assert_eq!(
            app.users.notice.as_deref(),
            Some(tr(
                "shell-account-created-the-user-can-sign-in-with-the-chosen-password"
            ))
        );

        let _ = app.users_message(Message::Apply(Action::Remove(1001)));
        assert!(app.users.notice.is_none());
        let _ = app.users_message(Message::Loaded(Ok(sample())));
        assert_eq!(
            app.users.notice.as_deref(),
            Some(tr("shell-account-removed-home-files-were-kept"))
        );
        let shown = app.users.notice_epoch;
        let _ = app.users_message(Message::NoticeExpired(shown - 1));
        assert!(app.users.notice.is_some());
        let _ = app.users_message(Message::NoticeExpired(shown));
        assert!(app.users.notice.is_none());
    }
}
