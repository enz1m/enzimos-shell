//! The switch for showing this account's wallpaper on the login screen. The system service owns
//! the choice, so the switch only ever shows what the service last confirmed.
use super::{Message as Parent, SettingsApp};
use enzimos_shell::i18n::tr;
use iced::{Element, Task};
use std::time::Duration;

const CLOSE_WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct LoginSharing {
    shared: Option<bool>,
    unavailable: bool,
    requested: Option<bool>,
    close: Close,
}

// Closing Settings while an opt-out is on its way.
#[derive(Default, PartialEq, Eq)]
enum Close {
    #[default]
    Idle,
    Waiting,
    Waited,
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Read(Result<bool, String>),
    Set(bool),
    Applied(Result<bool, String>),
    CloseWaited,
}

fn tell_shell(shared: bool) -> Task<Parent> {
    let Ok(compositor) = enzimos_shell::compositor::Compositor::from_environment() else {
        return Task::none();
    };
    Task::future(async move { compositor.login_sharing_changed(shared).await }).discard()
}

impl SettingsApp {
    pub(super) fn read_login_sharing(&self) -> Task<Parent> {
        if enzimos_shell::desktop_session::mode() != enzimos_shell::desktop_session::Mode::Installed
        {
            return Task::none();
        }
        Task::perform(enzimos_shell::settings::login_sharing(), |result| {
            Parent::LoginSharing(Message::Read(result))
        })
    }

    pub(super) fn login_sharing_message(&mut self, message: Message) -> Task<Parent> {
        match message {
            // A pending change answers with a newer choice.
            Message::Read(_) if self.login_sharing.requested.is_some() => Task::none(),
            Message::Read(result) => {
                if let Err(error) = &result {
                    eprintln!("Unable to read the login screen sharing choice: {error}");
                }
                self.login_sharing.unavailable = result.is_err();
                self.login_sharing.shared = result.ok();
                Task::none()
            }
            Message::Set(shared) => {
                if self.closing || self.login_sharing.requested.is_some() {
                    return Task::none();
                }
                self.login_sharing.requested = Some(shared);
                self.error = None;
                Task::perform(
                    enzimos_shell::settings::set_login_sharing(shared),
                    |result| Parent::LoginSharing(Message::Applied(result)),
                )
            }
            Message::Applied(result) => {
                let requested = self.login_sharing.requested.take();
                let close = std::mem::take(&mut self.login_sharing.close) == Close::Waiting;
                match result {
                    Ok(shared) => {
                        self.login_sharing.shared = Some(shared);
                        let publish = if shared {
                            tell_shell(true)
                        } else {
                            Task::none()
                        };
                        if close {
                            publish.chain(self.update(Parent::Close))
                        } else {
                            publish
                        }
                    }
                    Err(error) => {
                        eprintln!("Unable to change login screen sharing: {error}");
                        self.error = Some(
                            tr(if requested == Some(true) {
                                "shell-public-appearance-on-failed"
                            } else {
                                "shell-public-appearance-off-failed"
                            })
                            .into(),
                        );
                        self.read_login_sharing()
                    }
                }
            }
            Message::CloseWaited if self.login_sharing.close == Close::Waiting => {
                self.login_sharing.close = Close::Waited;
                tell_shell(false).chain(self.update(Parent::Close))
            }
            Message::CloseWaited => Task::none(),
        }
    }

    // Give an opt-out a moment to be confirmed before Settings closes.
    pub(super) fn finish_opt_out(&mut self) -> Option<Task<Parent>> {
        if self.login_sharing.requested != Some(false) || self.login_sharing.close == Close::Waited
        {
            return None;
        }
        if self.login_sharing.close == Close::Waiting {
            return Some(Task::none());
        }
        self.login_sharing.close = Close::Waiting;
        Some(Task::perform(
            async { tokio::time::sleep(CLOSE_WAIT).await },
            |()| Parent::LoginSharing(Message::CloseWaited),
        ))
    }

    pub(super) fn login_sharing_row<'a>(&self) -> Element<'a, Parent> {
        let key = "datetime/public_appearance";
        let entry = enzimos_shell::settings_catalog::find(key).expect("Registered switch setting");
        let state = &self.login_sharing;
        self.mark_setting(
            key,
            super::settings_row(entry.title())
                .icon(enzimos_shell::settings_catalog::icon(key).unwrap_or(""))
                .subtitle(tr(if state.unavailable {
                    "shell-public-appearance-unavailable"
                } else {
                    "shell-public-appearance-note"
                }))
                .id_prefix(format!("control-{key}"))
                .switch(state.shared == Some(true), |shared| {
                    Parent::LoginSharing(Message::Set(shared))
                })
                .enabled(
                    self.controls_live() && state.shared.is_some() && state.requested.is_none(),
                )
                .into_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_follows_the_service_and_closing_waits_only_for_an_opt_out() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store =
            enzimos_shell::settings::Store::at(dir.path().join("settings.json")).expect("store");
        let (mut app, _) = SettingsApp::new(store);
        let _ = app.login_sharing_message(Message::Read(Ok(true)));

        let _ = app.login_sharing_message(Message::Set(false));
        assert_eq!(app.login_sharing.shared, Some(true));
        assert!(app.finish_opt_out().is_some());
        let _ = app.login_sharing_message(Message::Applied(Err("busy".into())));
        assert_eq!(app.login_sharing.shared, Some(true));
        assert!(app.error.is_some() && app.finish_opt_out().is_none());

        let _ = app.login_sharing_message(Message::Set(false));
        let _ = app.finish_opt_out();
        app.login_sharing.close = Close::Waited;
        assert!(app.finish_opt_out().is_none(), "the wait is bounded");
        let _ = app.login_sharing_message(Message::Applied(Ok(false)));
        assert_eq!(app.login_sharing.shared, Some(false));

        let _ = app.login_sharing_message(Message::Set(true));
        assert!(app.finish_opt_out().is_none());
    }
}
