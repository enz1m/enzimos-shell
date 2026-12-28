use super::*;
use crate::settings_app::row_form::{OpenForm, RowForm, form_row};
use iced::widget::column;

/// Why the last try failed. It stays until the next one.
fn remote_error<'a>(error: &str) -> Element<'a, Parent> {
    enz_banner(error.to_owned())
        .tone(BannerTone::Danger)
        .into_element()
}

impl SettingsApp {
    fn remote_inset<'a>(&self, content: impl Into<Element<'a, Parent>>) -> Element<'a, Parent> {
        container(content)
            .padding(iced::Padding {
                top: 0.0,
                right: 12.0,
                bottom: 8.0,
                left: crate::settings_app::row_form::text_inset(),
            })
            .into()
    }

    fn remote_spinner<'a>(&self, label: &'a str) -> Element<'a, Parent> {
        row![
            enzui_widgets::spinner::enz_spinner()
                .size(14.0)
                .into_element(),
            self.caption(label)
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .into()
    }

    fn remote_consequences<'a>(&self, lines: &[String]) -> iced::widget::Column<'a, Parent> {
        lines.iter().fold(column![].spacing(4), |list, line| {
            list.push(self.caption(format!("• {line}")))
        })
    }

    /// What follows from the unattended access switch, right below it.
    fn unattended_progress(&self) -> Option<Element<'_, Parent>> {
        let state = &self.system.remote;
        if let Some(error) = &state.unattended_error {
            return Some(self.remote_inset(remote_error(error)));
        }
        let change = state.unattended.as_ref().filter(|_| state.busy())?;
        let waiting = if state.applying.is_some() {
            tr("shell-waiting-for-an-administrator")
        } else {
            tr("shell-preparing-the-review")
        };
        Some(
            self.remote_inset(
                self.remote_consequences(&change.consequences)
                    .push(self.remote_spinner(waiting)),
            ),
        )
    }

    /// Where a change stands. It shows in the open form, else below the rows.
    fn remote_progress<'a>(&'a self, kind: Kind) -> Option<Element<'a, Parent>> {
        let state = &self.system.remote;
        if kind == Kind::Sharing && state.unattended.is_some() {
            return None;
        }
        if state.reviewing.is_some_and(|(_, k)| k == kind) {
            return Some(self.remote_spinner(tr("shell-preparing-the-review")));
        }
        if state.applying.is_some_and(|(_, k)| k == kind) {
            return Some(self.remote_spinner(tr("shell-waiting-for-an-administrator")));
        }
        match &state.review {
            Some((epoch, k, Ok(review))) if *k == kind => {
                let mut lines = self.remote_consequences(&review.consequences);
                let verb = match &review.change {
                    Change::Ssh(request) if request.enabled => tr("shell-turn-on-ssh"),
                    Change::Ssh(_) => tr("shell-turn-off-ssh"),
                    Change::ClearBlocks => tr("shell-ssh-clear"),
                    Change::DisconnectSsh => tr("shell-disconnect"),
                    Change::Share(_) => tr("shell-start-sharing"),
                    Change::StopSharing => tr("shell-stop-sharing"),
                    Change::Unattended(true) => tr("shell-allow-unattended-access"),
                    Change::Unattended(false) => tr("shell-turn-off-unattended-access"),
                };
                let id = match kind {
                    Kind::Ssh => "remote-ssh",
                    Kind::Sharing => "remote-sharing",
                };
                lines = lines.push(self.caption(tr(
                    "shell-an-administrator-approves-this-change-nothing-changes-until-then",
                )));
                lines = lines.push(
                    row![
                        iced::widget::Space::new().width(iced::Length::Fill),
                        enz_button(tr("shell-cancel"), message(RemoteMessage::Discard(*epoch)))
                            .kind(ButtonKind::Secondary)
                            .id(format!("{id}-review-cancel").into())
                            .into_element(),
                        enz_button(verb, message(RemoteMessage::Apply(*epoch)))
                            .kind(ButtonKind::Accent)
                            .id(format!("{id}-apply").into())
                            .enabled(self.controls_live())
                            .into_element(),
                    ]
                    .spacing(8),
                );
                Some(lines.into())
            }
            Some((_, k, Err(error))) if *k == kind => Some(remote_error(error)),
            _ => match &state.outcome {
                Some((k, Err(error))) if *k == kind => Some(remote_error(error)),
                _ => None,
            },
        }
    }

    pub(in crate::settings_app) fn remote_open_form(&self) -> Option<OpenForm> {
        let state = &self.system.remote;
        let (name, opener) = match state.draft.as_ref()?.kind {
            Kind::Ssh => ("ssh", "remote-ssh-edit"),
            Kind::Sharing => ("sharing", "remote-sharing-edit"),
        };
        Some(OpenForm {
            name: name.into(),
            opener: opener.into(),
            busy: state.busy(),
            close: message(RemoteMessage::CancelEdit),
        })
    }

    fn remote_form<'a>(
        &'a self,
        opener: Element<'a, Parent>,
        draft: &'a Draft,
    ) -> Element<'a, Parent> {
        let state = &self.system.remote;
        let editable = !state.busy() && self.controls_live();
        let addresses = state
            .overview
            .as_ref()
            .and_then(Option::as_ref)
            .map(|o| o.addresses.clone())
            .unwrap_or_default();
        let id = match draft.kind {
            Kind::Ssh => "remote-ssh",
            Kind::Sharing => "remote-sharing",
        };
        let mut fields = column![];
        if addresses.is_empty() {
            fields = fields.push(self.caption(tr("shell-this-computer-has-no-network-address-to-listen-on-connect-to-a-network-first")));
        } else {
            let mut choices = column![].spacing(8);
            for (index, entry) in addresses.iter().enumerate() {
                let address = entry.address.clone();
                let label = format!(
                    "{} ({}) — {}",
                    entry.address, entry.interface, entry.network
                );
                if draft.kind == Kind::Ssh {
                    choices = choices.push(
                        enzui_widgets::checkbox::enz_checkbox(
                            draft.addresses.contains(&address),
                            label,
                            move |enabled| {
                                message(RemoteMessage::ListenAddress(address.clone(), enabled))
                            },
                        )
                        .id(format!("{id}-address-{index}").into())
                        .enabled(editable)
                        .into_element(),
                    );
                } else {
                    choices = choices.push(
                        enzui_widgets::radio_button::enz_radio_button(
                            label,
                            true,
                            Some(draft.address.as_ref() == Some(&address)),
                            move |_| message(RemoteMessage::Address(address.clone())),
                        )
                        .id(format!("{id}-address-{index}").into())
                        .enabled(editable)
                        .into_element(),
                    );
                }
            }
            fields = fields
                .push(enz_text(tr("shell-listen-on")).into_element())
                .push(choices)
                .push(self.caption(if draft.kind == Kind::Ssh {
                    tr("shell-ssh-select-addresses")
                } else {
                    tr("shell-only-this-address-of-the-computer-accepts-connections")
                }));
        }
        if draft.kind == Kind::Ssh {
            for address in draft
                .addresses
                .iter()
                .filter(|address| !addresses.iter().any(|entry| &entry.address == *address))
            {
                let label = tr!("shell-ssh-address-disconnected", "address" => address.clone());
                let id = format!("remote-ssh-disconnected-{address}");
                let address = address.clone();
                fields = fields.push(
                    enzui_widgets::checkbox::enz_checkbox(true, label, move |enabled| {
                        message(RemoteMessage::ListenAddress(address.clone(), enabled))
                    })
                    .id(id.into())
                    .enabled(editable)
                    .into_element(),
                );
            }
        }
        fields = fields.push(
            enz_text_field(
                enzimos_shell::i18n::current().text("shell-allowed-networks"),
                "192.168.1.0/24",
                &draft.networks,
                |t| message(RemoteMessage::Networks(t)),
            )
            .description(enzimos_shell::i18n::current().text(
                "shell-only-computers-on-these-networks-can-connect-separate-several-with-commas",
            ))
            .id(format!("{id}-networks").into())
            .enabled(editable)
            .into_element(),
        );
        fields = fields.push(
            enz_text_field(
                enzimos_shell::i18n::current().text("shell-port"),
                if draft.kind == Kind::Ssh {
                    "22"
                } else {
                    "5900"
                },
                &draft.port,
                |t| message(RemoteMessage::Port(t)),
            )
            .id(format!("{id}-port").into())
            .enabled(editable)
            .into_element(),
        );
        match draft.kind {
            Kind::Ssh => {
                let mut keys = column![
                    enz_text(tr("shell-keys-that-may-sign-in"))
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .into_element()
                ]
                .spacing(6);
                if draft.keys.is_empty() {
                    keys = keys.push(self.caption(tr("shell-no-keys-yet-paste-the-public-key-of-each-computer-you-will-connect-from-its")));
                }
                for (index, key) in draft.keys.iter().enumerate() {
                    let comment = key.split_whitespace().nth(2).unwrap_or("");
                    let label = format!(
                        "{} {comment}",
                        remote::key_fingerprint(key).unwrap_or_default()
                    );
                    keys = keys.push(
                        row![
                            enz_text(label)
                                .size(TextSize::Footnote)
                                .single_line_elided()
                                .width(iced::Length::Fill)
                                .into_element(),
                            enz_button(
                                enzimos_shell::i18n::tr("shell-remove"),
                                message(RemoteMessage::RemoveKey(index))
                            )
                            .kind(ButtonKind::Plain)
                            .size(ButtonSize::Sm)
                            .id(format!("remote-ssh-key-remove-{index}").into())
                            .enabled(editable)
                            .into_element(),
                        ]
                        .spacing(8)
                        .align_y(iced::Alignment::Center),
                    );
                }
                keys = keys.push(
                    row![
                        enz_button(
                            tr("shell-ssh-select-key-file"),
                            Parent::FileChooser(
                                crate::settings_app::settings_file_chooser::Message::OpenSshKey
                            )
                        )
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id("remote-ssh-key-file".into())
                        .enabled(editable && draft.keys.len() < 32)
                        .into_element(),
                        enz_button(
                            tr("shell-ssh-generate-key"),
                            message(RemoteMessage::GenerateKey)
                        )
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id("remote-ssh-key-generate".into())
                        .enabled(editable && draft.keys.len() < 32)
                        .into_element(),
                    ]
                    .spacing(8),
                );
                if state.key_work.is_some() {
                    keys = keys.push(self.caption(tr("shell-ssh-preparing-key")));
                }
                if let Some(folder) = state.generated_folder.as_ref() {
                    keys = keys
                        .push(self.caption(tr("shell-ssh-generated-key-detail")))
                        .push(
                            row![
                                enz_text(folder.display().to_string())
                                    .size(TextSize::Footnote)
                                    .width(iced::Length::Fill)
                                    .into_element(),
                                enz_button(
                                    tr("shell-copy-folder-path"),
                                    message(RemoteMessage::Copy(folder.display().to_string()))
                                )
                                .kind(ButtonKind::Plain)
                                .size(ButtonSize::Sm)
                                .id("remote-ssh-key-folder-copy".into())
                                .enabled(editable)
                                .into_element(),
                            ]
                            .spacing(8)
                            .align_y(iced::Alignment::Center),
                        );
                }
                let addable = remote::key_fingerprint(draft.key_draft.trim()).is_some();
                let mut field = enz_text_field(
                    enzimos_shell::i18n::current().text("shell-add-a-public-key"),
                    "ssh-ed25519 AAAA… you@laptop",
                    &draft.key_draft,
                    |t| message(RemoteMessage::KeyDraft(t)),
                )
                .submit_action(tr("shell-add-key"), message(RemoteMessage::AddKey))
                .submit_action_id("remote-ssh-key-add".into())
                .submit_action_enabled(addable)
                .id("remote-ssh-key".into())
                .enabled(editable);
                if !draft.key_draft.trim().is_empty() && !addable {
                    field = field.error(tr("shell-this-is-not-an-openssh-public-key-line"));
                }
                keys = keys.push(field.into_element());
                fields = fields
                    .push(keys)
                    .push(
                        form_row(tr("shell-ssh-allow-password"))
                            .subtitle(tr("shell-ssh-password-detail"))
                            .id_prefix("remote-ssh-password-auth")
                            .switch(draft.allow_password, |on| {
                                message(RemoteMessage::PasswordAuth(on))
                            })
                            .enabled(editable)
                            .into_element(),
                    )
                    .push(
                        form_row(tr("shell-ssh-tunnel"))
                            .subtitle(tr("shell-ssh-tunnel-detail"))
                            .id_prefix("remote-ssh-forwarding")
                            .switch(draft.forwarding, |on| {
                                message(RemoteMessage::Forwarding(on))
                            })
                            .enabled(editable)
                            .into_element(),
                    )
                    .push(
                        form_row(tr("shell-start-with-the-computer"))
                            .subtitle(tr("shell-listen-from-startup-before-anyone-signs-in-here"))
                            .id_prefix("control-remote-ssh-autostart")
                            .switch(draft.autostart, |on| message(RemoteMessage::Autostart(on)))
                            .enabled(editable)
                            .into_element(),
                    );
                let policy = draft.blocking.unwrap_or(remote::Blocking::NEW);
                let menu = "remote-ssh-limit";
                fields = fields.push(
                    form_row(tr("shell-ssh-block"))
                        .subtitle(tr("shell-ssh-block-detail"))
                        .subtitle_wrap(true)
                        .id_prefix(menu)
                        .value_menu(
                            draft.blocking.map_or_else(
                                || tr("shell-default-short").into(),
                                remote::Blocking::limit,
                            ),
                            self.menu.as_deref() == Some(menu),
                            Parent::Menu(menu.into(), true),
                            Parent::Menu(menu.into(), false),
                            [0, 3, 5, 10]
                                .into_iter()
                                .map(|failures| {
                                    let next = remote::Blocking { failures, ..policy };
                                    (next.limit(), message(RemoteMessage::Blocking(next)))
                                })
                                .collect(),
                        )
                        .enabled(editable)
                        .into_element(),
                );
                if draft.blocking.is_some() && policy.failures != 0 {
                    let menu = "remote-ssh-duration";
                    fields = fields.push(
                        form_row(tr("shell-ssh-block-time"))
                            .id_prefix(menu)
                            .value_menu(
                                policy.duration().to_owned(),
                                self.menu.as_deref() == Some(menu),
                                Parent::Menu(menu.into(), true),
                                Parent::Menu(menu.into(), false),
                                [600, 3600, 86400]
                                    .into_iter()
                                    .map(|seconds| {
                                        let next = remote::Blocking { seconds, ..policy };
                                        (
                                            next.duration().to_owned(),
                                            message(RemoteMessage::Blocking(next)),
                                        )
                                    })
                                    .collect(),
                            )
                            .enabled(editable)
                            .into_element(),
                    );
                }
            }
            Kind::Sharing => {
                fields = fields.push(
                    form_row(tr("shell-allow-control"))
                        .subtitle(if draft.control {
                            tr("shell-viewers-can-use-the-mouse-and-keyboard")
                        } else {
                            tr("shell-viewers-can-only-watch")
                        })
                        .id_prefix("control-remote-sharing-control")
                        .switch(draft.control, |on| message(RemoteMessage::Control(on)))
                        .enabled(editable)
                        .into_element(),
                );
                fields = fields.push(self.sharing_password_choice(draft, editable));
            }
        }
        // The review takes the place of the form's own buttons.
        let asked = state.reviewing.is_some()
            || state.applying.is_some()
            || state
                .review
                .as_ref()
                .is_some_and(|(_, kind, result)| *kind == draft.kind && result.is_ok());
        if let Some(progress) = self.remote_progress(draft.kind) {
            fields = fields.push(progress);
        }
        let form = RowForm::new(opener, fields);
        if asked {
            return form.view(self);
        }
        form.buttons(
            enz_button(tr("shell-cancel"), message(RemoteMessage::CancelEdit))
                .id(format!("{id}-cancel").into()),
            enz_button(
                enzimos_shell::i18n::tr("shell-review-2"),
                message(RemoteMessage::ReviewDraft),
            )
            .id(format!("{id}-review").into())
            .enabled(
                editable
                    && self.system.backend.writes_allowed
                    && draft.address.is_some()
                    && !matches!(&draft.password, SharingPassword::Own(password)
                        if !remote::sharing_password_allowed(password.expose_secret())),
            ),
        )
        .view(self)
    }

    fn sharing_password_choice<'a>(&self, draft: &'a Draft, editable: bool) -> Element<'a, Parent> {
        let choice = |id: &'static str, label: &'static str, password: SharingPassword| {
            let chosen =
                std::mem::discriminant(&draft.password) == std::mem::discriminant(&password);
            let password = if chosen {
                draft.password.clone()
            } else {
                password
            };
            enzui_widgets::radio_button::enz_radio_button(
                tr(label),
                true,
                Some(chosen),
                move |_| message(RemoteMessage::Password(password.clone())),
            )
            .id(id.into())
            .enabled(editable)
            .into_element()
        };
        let mut choices = column![enz_text(tr("shell-sharing-password")).into_element()].spacing(8);
        if self.system.remote.credentials.is_some() {
            choices = choices.push(choice(
                "remote-sharing-password-keep",
                "shell-sharing-password-keep",
                SharingPassword::Keep,
            ));
        }
        choices = choices
            .push(choice(
                "remote-sharing-password-generate",
                "shell-sharing-password-generate",
                SharingPassword::Generate,
            ))
            .push(choice(
                "remote-sharing-password-own",
                "shell-sharing-password-own",
                SharingPassword::Own(SecretText::new(String::new())),
            ));
        if let SharingPassword::Own(password) = &draft.password {
            let typed = password.expose_secret();
            let current = enzimos_shell::i18n::current();
            let mut field = enzui_widgets::secure_field::enz_secure_field(
                typed,
                |text| {
                    message(RemoteMessage::Password(SharingPassword::Own(
                        SecretText::new(text),
                    )))
                },
                draft.reveal_password,
                message(RemoteMessage::RevealPassword),
            )
            .label(current.text("shell-sharing-password"))
            .description(current.text("shell-sharing-password-rule"))
            .id("remote-sharing-password-field".into())
            .enabled(editable);
            if !typed.is_empty() && !remote::sharing_password_allowed(typed) {
                field = field.error(current.text("shell-sharing-password-invalid"));
            }
            choices = choices.push(field.into_element());
        }
        choices.into()
    }

    pub(in crate::settings_app) fn remote_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let state = &self.system.remote;
        let (ssh_route, sharing_route) = ("remote/ssh", "remote/sharing");
        let overview = match &state.overview {
            Some(Some(overview)) => overview,
            missing => {
                let row = |route: &'static str| {
                    match missing {
                    None => self.mark_setting(route, self.loading_row()),
                    Some(_) => self.mark_setting(route, self.info_row("screen-share", tr("shell-remote-access-is-not-available"), tr("shell-this-system-does-not-include-the-enzimos-remote-access-service"))),
                }
                };
                return body
                    .push(
                        self.section_card_for(ssh_route, column![row(ssh_route)])
                            .title(tr("shell-remote-sign-in-ssh"))
                            .into_element(),
                    )
                    .push(
                        self.section_card_for(sharing_route, column![row(sharing_route)])
                            .title(tr("shell-desktop-sharing"))
                            .into_element(),
                    )
                    .push(self.mesh_card());
            }
        };
        let idle = !state.busy() && self.controls_live() && self.system.backend.writes_allowed;
        let draft_open = |kind: Kind| state.draft.as_ref().filter(|d| d.kind == kind);
        let small = |label: &'a str,
                     msg: RemoteMessage,
                     id: &'static str,
                     enabled: bool|
         -> Element<'a, Parent> {
            enz_button(label, message(msg))
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(id.into())
                .enabled(enabled)
                .into_element()
        };

        let mut ssh_rows = column![].spacing(2);
        match &overview.ssh {
            Err(error) => {
                ssh_rows = ssh_rows.push(self.mark_setting(
                    ssh_route,
                    self.info_row(
                        "triangle-alert",
                        tr("shell-remote-sign-in-could-not-be-read"),
                        error.clone(),
                    ),
                ));
            }
            Ok(ssh) if ssh.other_account => {
                ssh_rows = ssh_rows.push(self.mark_setting(
                    ssh_route,
                    self.info_row(
                        "user",
                        tr("shell-another-account-set-up-remote-sign-in"),
                        tr("shell-only-that-account-can-change-it-while-it-is-set-up"),
                    ),
                ));
            }
            Ok(ssh) => {
                let on = ssh.setup.as_ref().is_some_and(|s| s.enabled);
                let subtitle = match (&ssh.setup, ssh.listening) {
                    (Some(setup), true) => {
                        tr!("shell-on-port-from", "arg0" => setup.addresses.join(", "), "arg1" => format!("{:}", setup.endpoint.port), "arg2" => setup.endpoint.networks.join(", "))
                    }
                    (Some(setup), false) if setup.enabled => match &ssh.failure {
                        Some(detail) => {
                            tr!("shell-turned-on-but-it-did-not-start-change-reviews-it-again", "arg0" => detail.clone())
                        }
                        None => tr("shell-turned-on-but-not-listening-now-change-reviews-it-again")
                            .into(),
                    },
                    _ if ssh.system_server => {
                        tr("shell-ssh-system-server-runs-outside-settings").into()
                    }
                    _ => tr("shell-off-nothing-on-this-computer-accepts-ssh-connections").into(),
                };
                let mut controls = row![].spacing(8);
                if on {
                    controls = controls.push(small(
                        tr("shell-turn-off-2"),
                        RemoteMessage::ReviewOff(Kind::Ssh),
                        "remote-ssh-off",
                        idle,
                    ));
                }
                controls = controls.push(small(
                    if on {
                        tr("shell-change")
                    } else {
                        tr("shell-set-up-2")
                    },
                    RemoteMessage::Edit(Kind::Ssh),
                    "remote-ssh-edit",
                    idle && overview.capabilities.ssh && draft_open(Kind::Ssh).is_none(),
                ));
                let mut tokens = crate::settings_app::settings_row_tokens();
                tokens.inline_field_width = 240.0;
                let row = crate::settings_app::settings_row(tr("shell-ssh-and-sftp"))
                    .tokens(tokens)
                    .subtitle(subtitle)
                    .subtitle_wrap(true)
                    .icon("terminal")
                    .control(Element::from(controls))
                    .into_element();
                let row = match draft_open(Kind::Ssh) {
                    Some(draft) => self.remote_form(row, draft),
                    None => row,
                };
                ssh_rows = ssh_rows.push(self.mark_setting(ssh_route, row));
                if let Some(setup) = ssh.setup.as_ref().filter(|s| s.enabled) {
                    if let Some(host) = &ssh.host_key {
                        ssh_rows = ssh_rows
                            .push(self.detail_row(tr("shell-this-computer-s-key"), host.clone()));
                    }
                    ssh_rows = ssh_rows.push(self.detail_row(
                        tr("shell-ssh-authentication"),
                        if setup.allow_password {
                            tr("shell-ssh-key-or-password")
                        } else {
                            tr("shell-ssh-key-only")
                        },
                    ));
                    for key in &setup.keys {
                        ssh_rows = ssh_rows.push(self.detail_row(
                            tr("shell-allowed-key"),
                            format!("{} ({})", key.fingerprint, key.kind),
                        ));
                    }
                    ssh_rows = ssh_rows.push(self.detail_row(
                        tr("shell-starts"),
                        if setup.autostart {
                            tr("shell-with-the-computer")
                        } else {
                            tr("shell-only-until-the-computer-restarts")
                        },
                    ));
                }
                if ssh.listening {
                    ssh_rows = ssh_rows.push(
                        crate::settings_app::settings_row(tr("shell-ssh-blocks"))
                            .subtitle(tr("shell-ssh-blocks-detail"))
                            .subtitle_wrap(true)
                            .icon("shield")
                            .control(small(
                                tr("shell-ssh-clear"),
                                RemoteMessage::ClearBlocks,
                                "remote-ssh-clear",
                                idle && draft_open(Kind::Ssh).is_none(),
                            ))
                            .into_element(),
                    );
                }
                if !ssh.sessions.is_empty() {
                    let sessions = ssh.sessions.join(", ");
                    let row = crate::settings_app::settings_row(if ssh.sessions.len() == 1 { tr("shell-1-session-connected").to_owned() } else { tr!("shell-sessions-connected", "arg0" => format!("{:}", ssh.sessions.len())) })
                        .subtitle(tr!("shell-from", "arg0" => sessions))
                        .subtitle_wrap(true)
                        .icon("users")
                        .control(small(tr("shell-disconnect-2"), RemoteMessage::ReviewDisconnect, "remote-ssh-disconnect", idle))
                        .into_element();
                    ssh_rows = ssh_rows.push(row);
                }
            }
        }
        if draft_open(Kind::Ssh).is_none()
            && let Some(progress) = self.remote_progress(Kind::Ssh)
        {
            ssh_rows = ssh_rows.push(self.remote_inset(progress));
        }

        let mut sharing_rows = column![].spacing(2);
        match &overview.sharing {
            Err(error) => {
                sharing_rows = sharing_rows.push(self.mark_setting(
                    sharing_route,
                    self.info_row(
                        "screen-share",
                        tr("shell-desktop-sharing-is-not-available"),
                        error.clone(),
                    ),
                ));
            }
            Ok(sharing) => {
                let active = sharing.active();
                let subtitle = match (&sharing.setup, sharing.listening) {
                    (Some(setup), true) => {
                        tr!("shell-sharing-port", "arg0" => setup.endpoint.address.clone(), "arg1" => format!("{:}", setup.endpoint.port), "arg2" => (if setup.view_only { tr("shell-view-only") } else { tr("shell-viewers-can-control") }).to_owned())
                    }
                    _ if active => tr("shell-starting").into(),
                    _ => match &sharing.unattended {
                        Some(unattended) => {
                            tr!("shell-unattended-access-waiting", "arg0" => unattended.endpoint.address.clone(), "arg1" => unattended.interface.clone())
                        }
                        None => tr(
                            "shell-off-sharing-lasts-until-you-stop-it-lock-the-screen-or-sign-out",
                        )
                        .into(),
                    },
                };
                let mut controls = row![].spacing(8);
                if active || sharing.cleanup_pending {
                    controls = controls.push(small(
                        tr("shell-stop-sharing-2"),
                        RemoteMessage::ReviewOff(Kind::Sharing),
                        "remote-sharing-stop",
                        idle,
                    ));
                } else {
                    controls = controls.push(small(
                        tr("shell-share"),
                        RemoteMessage::Edit(Kind::Sharing),
                        "remote-sharing-edit",
                        idle && draft_open(Kind::Sharing).is_none(),
                    ));
                }
                let row = crate::settings_app::settings_row(tr("shell-share-this-desktop"))
                    .subtitle(subtitle)
                    .subtitle_wrap(true)
                    .icon("screen-share")
                    .control(Element::from(controls))
                    .into_element();
                let row = match draft_open(Kind::Sharing) {
                    Some(draft) => self.remote_form(row, draft),
                    None => row,
                };
                sharing_rows = sharing_rows.push(self.mark_setting(sharing_route, row));
                let unattended = sharing.unattended.is_some();
                if overview.capabilities.desktop_unattended && (sharing.listening || unattended) {
                    sharing_rows = sharing_rows.push(
                        crate::settings_app::settings_row(tr("shell-allow-unattended-access"))
                            .icon("monitor-check")
                            .subtitle(if unattended {
                                tr("shell-unattended-access-on-detail")
                            } else {
                                tr("shell-unattended-access-off-detail")
                            })
                            .subtitle_wrap(true)
                            .id_prefix("control-remote-sharing-unattended")
                            .switch(
                                state
                                    .unattended
                                    .as_ref()
                                    .map_or(unattended, |change| change.on),
                                |on| message(RemoteMessage::ReviewUnattended(on)),
                            )
                            .enabled(idle && draft_open(Kind::Sharing).is_none())
                            .into_element(),
                    );
                    if let Some(progress) = self.unattended_progress() {
                        sharing_rows = sharing_rows.push(progress);
                    }
                }
                if overview.capabilities.desktop_sharing {
                    sharing_rows = sharing_rows.push(
                        crate::settings_app::settings_row(tr("shell-show-sharing-in-the-bar"))
                            .icon("panel-top")
                            .subtitle(tr("shell-show-sharing-in-the-bar-detail"))
                            .subtitle_wrap(true)
                            .id_prefix("control-remote-sharing-indicator")
                            .switch(self.settings.sharing_indicator, |on| {
                                Parent::Change(enzimos_shell::settings::Change::SharingIndicator(
                                    on,
                                ))
                            })
                            .into_element(),
                    );
                }
                if sharing.listening {
                    let viewers = sharing.viewers.map_or_else(
                        || tr("shell-viewer-count-unavailable").to_owned(),
                        |count| tr!("shell-authenticated-viewers", "arg0" => count.to_string()),
                    );
                    sharing_rows = sharing_rows.push(self.caption_row(viewers));
                }
                if sharing.cleanup_pending {
                    sharing_rows = sharing_rows.push(self.caption_row(tr("shell-sharing-ended-but-its-network-opening-is-still-being-closed-stop-sharing-to")));
                }
                if sharing.listening
                    && let Some(credentials) = &state.credentials
                {
                    let password = if state.show_password {
                        credentials.password.clone()
                    } else {
                        "•".repeat(12)
                    };
                    sharing_rows = sharing_rows.push(
                        crate::settings_app::settings_row(tr("shell-sharing-password"))
                            .subtitle(password)
                            .icon("key-round")
                            .control(Element::from(
                                row![
                                    small(
                                        if state.show_password {
                                            enzimos_shell::i18n::tr("shell-hide")
                                        } else {
                                            enzimos_shell::i18n::tr("shell-show")
                                        },
                                        RemoteMessage::ShowPassword(!state.show_password),
                                        "remote-sharing-password-show",
                                        true
                                    ),
                                    small(
                                        enzimos_shell::i18n::tr("shell-copy"),
                                        RemoteMessage::Copy(credentials.password.clone()),
                                        "remote-sharing-password-copy",
                                        true
                                    ),
                                ]
                                .spacing(8),
                            ))
                            .into_element(),
                    );
                    sharing_rows = sharing_rows.push(
                        self.detail_row(tr("shell-certificate"), credentials.fingerprint.clone()),
                    );
                    sharing_rows = sharing_rows.push(self.caption_row(tr("shell-give-the-viewer-this-password-separately-from-your-account-password-their-vn")));
                }
            }
        }
        if draft_open(Kind::Sharing).is_none()
            && let Some(progress) = self.remote_progress(Kind::Sharing)
        {
            sharing_rows = sharing_rows.push(self.remote_inset(progress));
        }

        body.push(
            self.section_card_for(ssh_route, ssh_rows)
                .title(tr("shell-remote-sign-in-ssh"))
                .description(tr("shell-open-a-terminal-and-copy-files-sftp-from-another-computer-on-your-network-si"))
                .into_element(),
        )
        .push(
            self.section_card_for(sharing_route, sharing_rows)
                .title(tr("shell-desktop-sharing"))
                .description(tr("shell-let-someone-on-your-network-see-this-screen-and-use-it-if-you-allow-over-an"))
                .into_element(),
        )
        .push(self.mesh_card())
    }
}
