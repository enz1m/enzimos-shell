use super::forms::{CertificateFor, Form, Security};
use super::*;
use crate::settings_app::row_form::{RowForm, form_row};
use enzimos_shell::i18n::tr;
use enzimos_shell::system_settings::{
    AccessPoint, Details, Eap, InnerAuth, Interface, InterfaceKind, Ipv6Field, Ipv6Method,
    LinkState, Network, WiredField,
};
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, EnzButton, enz_button};
use enzui_widgets::icon::enz_icon;
use enzui_widgets::text::enz_text;
use enzui_widgets::text_field::enz_text_field;
use enzui_widgets::toolbar_icon::enz_toolbar_icon;
use iced::{
    Alignment, Length,
    widget::{column, container, row},
};

fn signal_icon(signal: u8) -> &'static str {
    match signal {
        67.. => "wifi",
        34..=66 => "wifi-high",
        1..=33 => "wifi-low",
        0 => "wifi-zero",
    }
}

fn security_label(security: Security) -> &'static str {
    tr(match security {
        Security::Open => "shell-wi-fi-security-none",
        Security::Personal => "shell-wi-fi-security-wpa2-personal",
        Security::Wpa3Personal => "shell-wi-fi-security-wpa3-personal",
        Security::Enterprise => "shell-wi-fi-security-enterprise",
    })
}

fn form(message: Form) -> Parent {
    Parent::System(Message::Form(message))
}

fn tunnel_coverage(covers: [bool; 2]) -> &'static str {
    match covers {
        [true, true] => "shell-everything-uses-the-tunnel",
        [true, false] => "shell-ipv4-uses-the-tunnel-ipv6-may-not",
        [false, true] => "shell-ipv6-uses-the-tunnel-ipv4-may-not",
        [false, false] => "shell-only-the-vpn-s-own-networks-use-the-tunnel",
    }
}

impl SettingsApp {
    fn details_rows<'a>(&self, details: &Details) -> Element<'a, Parent> {
        let mut rows = column![].spacing(0);
        let fields = [
            (tr("shell-ipv4-address"), details.ipv4.clone()),
            (tr("shell-ipv6-address"), details.ipv6.clone()),
            (tr("shell-gateway"), details.gateway.clone()),
            (
                (if details.dns.len() > 1 {
                    tr("shell-dns-servers")
                } else {
                    tr("shell-dns-server")
                }),
                (!details.dns.is_empty()).then(|| details.dns.join(", ")),
            ),
            (tr("shell-hardware-address"), details.hardware.clone()),
        ];
        for (title, value) in fields {
            if let Some(value) = value {
                rows = rows.push(self.detail_row(title, value));
            }
        }
        container(rows)
            .padding(iced::Padding::default().left(crate::settings_app::row_form::nested_inset()).bottom(6.0))
            .into()
    }
    fn connection_panel<'a>(
        &'a self,
        interface: &Interface,
        forgettable: Option<&AccessPoint>,
    ) -> Element<'a, Parent> {
        let connection = interface.connection.clone();
        let profile = interface.profile.clone().unwrap_or_default();
        let writes = self.system_writes();
        let trust = {
            let uuid = interface.connection_uuid.clone();
            let choice = |trusted: bool| {
                Self::request(Request::Trust {
                    connection: uuid.clone(),
                    trusted,
                })
            };
            crate::settings_app::settings_row(tr("shell-network-type"))
                .subtitle(if profile.trusted {
                    tr("shell-trusted-devices-here-can-find-and-share-with-this-computer")
                } else {
                    tr("shell-public-this-computer-stays-hidden-from-other-devices")
                })
                .id_prefix(format!("control-network-trust-{connection}"))
                .value_menu(
                    if profile.trusted {
                        tr("shell-trusted")
                    } else {
                        tr("shell-public")
                    },
                    self.menu.as_deref() == Some("network/trust"),
                    Parent::Menu("network/trust".into(), true),
                    Parent::Menu("network/trust".into(), false),
                    vec![
                        (tr("shell-trusted-home-or-work").into(), choice(true)),
                        (enzimos_shell::i18n::tr("shell-public").into(), choice(false)),
                    ],
                )
                .enabled(writes && !uuid.is_empty())
                .into_element()
        };
        let dns: Element<'a, Parent> = {
            let edit = self
                .system
                .forms
                .dns
                .as_ref()
                .filter(|(target, _)| *target == connection);
            let current = if profile.dns.is_empty() {
                tr("shell-automatic").to_owned()
            } else {
                profile.dns.join(", ")
            };
            let row = crate::settings_app::settings_row(tr("shell-dns-servers"))
                .subtitle(current)
                .control(
                    enz_button(
                        tr("shell-edit"),
                        form(Form::Dns(Some((
                            connection.clone(),
                            profile.dns.join(", "),
                        )))),
                    )
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id(format!("network-dns-edit-{connection}").into())
                    .enabled(writes && edit.is_none())
                    .into_element(),
                )
                .into_element();
            match edit {
                None => row,
                Some((_, text)) => {
                    let saving = self.busy_with(|r| matches!(r, Request::Dns { .. }));
                    let locale = enzimos_shell::i18n::current();
                    let fields = column![
                        enz_text_field(
                            locale.text("shell-dns-servers"),
                            "1.1.1.1, 9.9.9.9",
                            text,
                            |t| form(Form::DnsEdit(t))
                        )
                        .description(locale.text(
                            "shell-separate-addresses-with-commas-leave-empty-to-use-the-network-s-own-servers"
                        ))
                        .on_submit(form(Form::DnsSave))
                        .id("network-dns".into())
                        .enabled(!saving)
                        .into_element()
                    ];
                    let (cancel, save) = self.form_buttons(
                        form(Form::Dns(None)),
                        form(Form::DnsSave),
                        "network-dns",
                        saving,
                        writes,
                        false,
                    );
                    RowForm::new(row, fields)
                        .plain()
                        .buttons(cancel, save)
                        .view(self)
                }
            }
        };
        let ipv4 = self.ipv4_editor(&connection, &profile, writes);
        let metered = {
            let name = connection.clone();
            let choice = |metered: Option<bool>| {
                Self::request(Request::Metered {
                    connection: name.clone(),
                    metered,
                })
            };
            let guessed = interface.details.as_ref().and_then(|d| d.metered);
            let (current, subtitle) = metered_labels(&profile, guessed);
            let (current, subtitle) = (tr(current), tr(subtitle));
            let choices = vec![
                (tr("shell-automatic").to_owned(), choice(None)),
                (tr("shell-metered").to_owned(), choice(Some(true))),
                (tr("shell-not-metered").to_owned(), choice(Some(false))),
            ];
            let width = crate::settings_app::components::value_menu_width(
                choices.iter().map(|(label, _)| label.as_str()),
            );
            crate::settings_app::settings_row(tr("shell-metered-connection"))
                .subtitle(subtitle)
                .id_prefix(format!("control-network-metered-{connection}"))
                .accessory_width(width)
                .value_menu(
                    current,
                    self.menu.as_deref() == Some("network/metered"),
                    Parent::Menu("network/metered".into(), true),
                    Parent::Menu("network/metered".into(), false),
                    choices,
                )
                .enabled(writes)
                .into_element()
        };
        let mut actions = row![iced::widget::Space::new().width(Length::Fill)].spacing(8);
        if interface.kind == InterfaceKind::Wifi {
            actions = actions.push(
                enz_button(
                    tr("shell-disconnect"),
                    Self::request(Request::WifiDisconnect),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id("network-disconnect".into())
                .enabled(writes)
                .into_element(),
            );
        }
        if let Some(point) = forgettable {
            actions = actions.push(
                enz_button(
                    tr("shell-forget-network"),
                    crate::settings_app::removal::forget(
                        &point.ssid,
                        tr("shell-forget-network-loss"),
                        "network-forget",
                        Self::request(Request::Forget(point.ssid.clone(), point.security())),
                    ),
                )
                .kind(ButtonKind::Destructive)
                .size(ButtonSize::Sm)
                .id("network-forget".into())
                .enabled(writes)
                .into_element(),
            );
        }
        let mut panel = column![].spacing(2);
        // Trust is a firewalld zone; without firewalld it would change nothing.
        if self.offers(enzimos_shell::platform::Feature::NetworkTrust) {
            panel = panel.push(trust);
        }
        let ipv6 = self.ipv6_editor(&connection, &profile, writes);
        let mut panel = panel.push(metered).push(dns).push(ipv4).push(ipv6);
        if interface.kind == InterfaceKind::Ethernet {
            panel = panel.push(self.wired_security_editor(interface, writes));
        }
        if let Some(details) = interface.details.as_ref() {
            panel = panel.push(self.details_rows(details));
        }
        container(panel.push(container(actions).padding([4, 12])))
            .padding(iced::Padding::default().left(22.0).bottom(8.0))
            .into()
    }
    fn ipv4_editor<'a>(
        &'a self,
        connection: &str,
        profile: &enzimos_shell::system_settings::Profile,
        writes: bool,
    ) -> Element<'a, Parent> {
        let edit = self
            .system
            .forms
            .ipv4
            .as_ref()
            .filter(|e| e.connection == connection);
        let current = match &profile.ipv4 {
            None => enzimos_shell::i18n::tr("shell-automatic-dhcp").to_owned(),
            Some(m) if m.gateway.is_empty() => {
                tr!("shell-manual", "arg0" => m.address.clone())
            }
            Some(m) => {
                tr!("shell-manual-via", "arg0" => m.address.clone(), "arg1" => m.gateway.clone())
            }
        };
        let row = crate::settings_app::settings_row(tr("shell-ip-address"))
            .subtitle(current)
            .control(
                enz_button(
                    tr("shell-edit"),
                    form(Form::Ipv4(Some(connection.to_owned()))),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("network-ipv4-edit-{connection}").into())
                .enabled(writes && edit.is_none())
                .into_element(),
            )
            .into_element();
        let Some(edit) = edit else {
            return row;
        };
        let saving = self.busy_with(|r| matches!(r, Request::Ipv4 { .. }));
        let mut fields = column![
            form_row(tr("shell-set-the-address-manually"))
                .subtitle(if edit.manual {
                    tr("shell-enter-the-address-this-network-assigned-to-you")
                } else {
                    tr("shell-the-network-assigns-an-address-dhcp")
                })
                .id_prefix("control-network-ipv4-manual")
                .switch(edit.manual, |on| form(Form::Ipv4Manual(on)))
                .enabled(!saving)
                .into_element(),
        ]
        .spacing(8);
        if edit.manual {
            let gateway_error = edit.error.as_ref().filter(|e| {
                e.contains("gateway")
                    || e.contains(&format!("“{}”", edit.gateway.trim()))
                        && !edit.gateway.trim().is_empty()
            });
            let mut address = enz_text_field(
                enzimos_shell::i18n::current().text("shell-address"),
                "192.168.1.20/24",
                &edit.address,
                |t| form(Form::Ipv4Address(t)),
            )
            .description(
                enzimos_shell::i18n::current()
                    .text("shell-the-address-and-its-prefix-length-after-the-slash"),
            )
            .on_submit(form(Form::Ipv4Save))
            .id("network-ipv4-address".into())
            .enabled(!saving);
            let mut gateway = enz_text_field(
                enzimos_shell::i18n::current().text("shell-gateway"),
                "192.168.1.1",
                &edit.gateway,
                |t| form(Form::Ipv4Gateway(t)),
            )
            .description(
                enzimos_shell::i18n::current()
                    .text("shell-the-router-s-address-leave-empty-on-a-network-without-one"),
            )
            .on_submit(form(Form::Ipv4Save))
            .id("network-ipv4-gateway".into())
            .enabled(!saving);
            match (&edit.error, gateway_error) {
                (_, Some(error)) => gateway = gateway.error(error.clone()),
                (Some(error), None) => address = address.error(error.clone()),
                (None, None) => {}
            }
            fields = fields
                .push(address.into_element())
                .push(gateway.into_element());
        } else if let Some(error) = &edit.error {
            fields = fields.push(self.caption(error.clone()));
        }
        let (cancel, save) = self.form_buttons(
            form(Form::Ipv4(None)),
            form(Form::Ipv4Save),
            "network-ipv4",
            saving,
            writes,
            false,
        );
        RowForm::new(row, fields)
            .plain()
            .buttons(cancel, save)
            .view(self)
    }
    fn ipv6_editor<'a>(
        &'a self,
        connection: &str,
        profile: &enzimos_shell::system_settings::Profile,
        writes: bool,
    ) -> Element<'a, Parent> {
        let edit = self
            .system
            .forms
            .ipv6
            .as_ref()
            .filter(|e| e.connection == connection);
        let row = crate::settings_app::settings_row(tr("shell-ipv6"))
            .subtitle(profile.ipv6.summary())
            .control(
                enz_button(
                    tr("shell-edit"),
                    form(Form::Ipv6(Some(connection.to_owned()))),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("network-ipv6-edit-{connection}").into())
                .enabled(writes && edit.is_none())
                .into_element(),
            )
            .into_element();
        let Some(edit) = edit else {
            return row;
        };
        let saving = self.busy_with(|r| matches!(r, Request::Ipv6 { .. }));
        let menu = "network/ipv6-method";
        let mut fields = column![
            form_row(tr("shell-ipv6-method"))
                .subtitle(tr(match edit.method {
                    Ipv6Method::Automatic => "shell-ipv6-automatic-detail",
                    Ipv6Method::Manual => "shell-ipv6-manual-detail",
                    Ipv6Method::LinkLocal => "shell-ipv6-link-local-detail",
                    Ipv6Method::Disabled => "shell-ipv6-disabled-detail",
                }))
                .id_prefix("network-ipv6-method")
                .accessory_width(crate::settings_app::components::value_menu_width(
                    Ipv6Method::ALL.map(Ipv6Method::label),
                ))
                .value_menu(
                    edit.method.label(),
                    self.menu.as_deref() == Some(menu),
                    Parent::Menu(menu.into(), true),
                    Parent::Menu(menu.into(), false),
                    Ipv6Method::ALL
                        .map(|method| (method.label().into(), form(Form::Ipv6Method(method))))
                        .into(),
                )
                .enabled(!saving)
                .into_element(),
        ]
        .spacing(8);
        let error_for = |field: Ipv6Field| {
            edit.error
                .as_ref()
                .filter(|(f, _)| *f == field)
                .map(|(_, e)| e.clone())
        };
        if edit.method == Ipv6Method::Manual {
            let field = |label: &'static str,
                         placeholder: &'static str,
                         description: &'static str,
                         value: &'a str,
                         message: fn(String) -> Form,
                         id: &'static str,
                         error: Option<String>| {
                let mut field = enz_text_field(tr(label), placeholder, value, move |t| form(message(t)))
                    .description(tr(description))
                    .on_submit(form(Form::Ipv6Save))
                    .id(id.into())
                    .enabled(!saving);
                if let Some(error) = error {
                    field = field.error(error);
                }
                field.into_element()
            };
            fields = fields
                .push(field(
                    "shell-ipv6-addresses",
                    "2001:db8::20/64",
                    "shell-ipv6-addresses-detail",
                    &edit.addresses,
                    Form::Ipv6Addresses,
                    "network-ipv6-addresses",
                    error_for(Ipv6Field::Addresses),
                ))
                .push(field(
                    "shell-gateway",
                    "fe80::1",
                    "shell-the-router-s-address-leave-empty-on-a-network-without-one",
                    &edit.gateway,
                    Form::Ipv6Gateway,
                    "network-ipv6-gateway",
                    error_for(Ipv6Field::Gateway),
                ))
                .push(field(
                    "shell-dns-servers",
                    "2001:4860:4860::8888",
                    "shell-ipv6-dns-detail",
                    &edit.dns,
                    Form::Ipv6Dns,
                    "network-ipv6-dns",
                    error_for(Ipv6Field::Dns),
                ));
        } else if let Some((_, error)) = &edit.error {
            fields = fields.push(self.caption(error.clone()));
        }
        let (cancel, save) = self.form_buttons(
            form(Form::Ipv6(None)),
            form(Form::Ipv6Save),
            "network-ipv6",
            saving,
            writes,
            false,
        );
        RowForm::new(row, fields)
            .plain()
            .buttons(cancel, save)
            .view(self)
    }
    /// Cancel and Apply of a form; `connect` names the second
    /// button after the activation it starts.
    fn form_buttons<'a>(
        &self,
        cancel: Parent,
        save: Parent,
        id: &str,
        busy: bool,
        writes: bool,
        connect: bool,
    ) -> (EnzButton<'a, Parent>, EnzButton<'a, Parent>) {
        let label = match (busy, connect) {
            (true, true) => tr("shell-connecting"),
            (true, false) => tr("shell-applying"),
            (false, true) => tr("shell-connect"),
            (false, false) => tr("shell-apply"),
        };
        (
            enz_button(tr("shell-cancel"), cancel)
                .id(format!("{id}-cancel").into())
                .enabled(!busy),
            enz_button(label, save)
                .id(format!("{id}-save").into())
                .enabled(writes && !busy),
        )
    }
    fn eap_menus(
        &self,
        eap: Eap,
        inner_auth: InnerAuth,
        wired: bool,
        active: bool,
    ) -> Element<'static, Parent> {
        let mut fields = column![].spacing(12);
        let menu = if wired {
            "network/wired-eap"
        } else {
            "network/join-eap"
        };
        fields = fields.push(
            form_row(tr("shell-wired-authentication"))
                .id_prefix(if wired {
                    "network-wired-eap"
                } else {
                    "network-join-eap"
                })
                .accessory_width(crate::settings_app::components::value_menu_width(
                    Eap::ALL.map(Eap::label),
                ))
                .value_menu(
                    eap.label(),
                    self.menu.as_deref() == Some(menu),
                    Parent::Menu(menu.into(), true),
                    Parent::Menu(menu.into(), false),
                    Eap::ALL
                        .map(|eap| {
                            (
                                eap.label().into(),
                                form(if wired {
                                    Form::WiredEap(eap)
                                } else {
                                    Form::JoinEap(eap)
                                }),
                            )
                        })
                        .into(),
                )
                .enabled(active)
                .into_element(),
        );
        let inner = InnerAuth::offered(eap);
        if inner.len() > 1 {
            let menu = if wired {
                "network/wired-inner"
            } else {
                "network/join-inner"
            };
            fields = fields.push(
                form_row(tr("shell-wired-inner-authentication"))
                    .id_prefix(if wired {
                        "network-wired-inner"
                    } else {
                        "network-join-inner"
                    })
                    .accessory_width(crate::settings_app::components::value_menu_width(
                        inner.iter().map(|i| i.label()),
                    ))
                    .value_menu(
                        inner_auth.label(),
                        self.menu.as_deref() == Some(menu),
                        Parent::Menu(menu.into(), true),
                        Parent::Menu(menu.into(), false),
                        inner
                            .iter()
                            .map(|i| {
                                (
                                    i.label().into(),
                                    form(if wired {
                                        Form::WiredInner(*i)
                                    } else {
                                        Form::JoinInner(*i)
                                    }),
                                )
                            })
                            .collect(),
                    )
                    .enabled(active)
                    .into_element(),
            );
        }
        fields.into()
    }
    /// The wired link's 802.1X sign-in: a summary row, or its form.
    fn wired_security_editor<'a>(
        &'a self,
        interface: &Interface,
        writes: bool,
    ) -> Element<'a, Parent> {
        let device = interface.device.clone();
        let stored = interface
            .profile
            .as_ref()
            .and_then(|p| p.wired_security.as_ref());
        let edit = self
            .system
            .forms
            .wired
            .as_ref()
            .filter(|e| e.device == device);
        let target = Some((device.clone(), interface.connection_uuid.clone()));
        let row = crate::settings_app::settings_row(tr("shell-wired-8021x"))
            .subtitle(stored.map_or_else(
                || tr("shell-off").to_owned(),
                enzimos_shell::system_settings::Wired8021x::summary,
            ))
            .control(
                enz_button(
                    if stored.is_some() {
                        tr("shell-edit")
                    } else {
                        tr("shell-wired-set-up")
                    },
                    form(Form::Wired(target)),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("network-wired-edit-{device}").into())
                .enabled(writes && edit.is_none())
                .into_element(),
            )
            .into_element();
        let Some(edit) = edit else {
            return row;
        };
        let saving = self.busy_with(|r| matches!(r, Request::Wired8021x { .. }));
        let active = !saving;
        let mut fields = column![
            form_row(tr("shell-wired-sign-in-with-8021x"))
                .subtitle(tr("shell-wired-sign-in-with-8021x-detail"))
                .id_prefix("network-wired-enabled")
                .switch(edit.enabled, |on| form(Form::WiredEnabled(on)))
                .enabled(active)
                .into_element(),
        ]
        .spacing(8);
        if edit.enabled {
            fields = fields.push(self.eap_menus(edit.eap, edit.inner, true, active));
            let text = |field: WiredField,
                        label: &'static str,
                        placeholder: &'static str,
                        value: &'a str| {
                let mut input =
                    enz_text_field(tr(label), tr(placeholder), value, move |t| {
                        form(Form::WiredText(field, t))
                    })
                    .on_submit(form(Form::WiredSave))
                    .enabled(active);
                if let Some(error) = edit.error_for(field) {
                    input = input.error(error);
                }
                input
            };
            let file = |field: WiredField, label: &'static str, placeholder: &'static str, value: &'a str, id: &'static str| {
                text(field, label, placeholder, value)
                    .trailing(
                        enz_toolbar_icon("folder-open", form(Form::ChooseCertificate(CertificateFor::Wired(field))))
                            .id(format!("{id}-choose").into())
                            .aria_label(tr("shell-choose-file"))
                            .tooltip("")
                            .enabled(active)
                            .into_element(),
                    )
                    .id(id.into())
                    .into_element()
            };
            fields = fields.push(
                text(
                    WiredField::Identity,
                    if edit.eap == Eap::Tls { "shell-wired-identity" } else { "shell-username" },
                    "shell-your-account-at-this-organisation",
                    &edit.identity,
                )
                .id("network-wired-identity".into())
                .into_element(),
            );
            if edit.eap == Eap::Tls {
                fields = fields
                    .push(file(
                        WiredField::ClientCert,
                        "shell-wired-client-certificate",
                        "shell-wired-client-certificate-example",
                        &edit.client_cert,
                        "network-wired-client-cert",
                    ))
                    .push(file(
                        WiredField::PrivateKey,
                        "shell-wired-private-key",
                        "shell-wired-private-key-example",
                        &edit.private_key,
                        "network-wired-private-key",
                    ));
            }
            let (label, placeholder) = match (edit.eap, edit.keeps_secret()) {
                (Eap::Tls, _) => ("shell-wired-private-key-password", "shell-wired-private-key-password-placeholder"),
                (_, true) => ("shell-password", "shell-wired-password-keep"),
                (_, false) => ("shell-password", "shell-your-account-password"),
            };
            fields = fields.push(
                text(WiredField::Password, label, placeholder, &edit.password)
                    .secure(!edit.revealed)
                    .secret(true)
                    .trailing(
                        enz_toolbar_icon(if edit.revealed { "eye-off" } else { "eye" }, form(Form::WiredReveal))
                            .id("network-wired-reveal".into())
                            .aria_label(if edit.revealed {
                                tr("shell-hide-password")
                            } else {
                                tr("shell-show-password")
                            })
                            .tooltip("")
                            .into_element(),
                    )
                    .id("network-wired-password".into())
                    .into_element(),
            );
            if edit.eap != Eap::Tls {
                fields = fields.push(
                    text(
                        WiredField::AnonymousIdentity,
                        "shell-wired-anonymous-identity",
                        "shell-wired-anonymous-identity-placeholder",
                        &edit.anonymous,
                    )
                    .description(tr("shell-wired-anonymous-identity-detail"))
                    .id("network-wired-anonymous".into())
                    .into_element(),
                );
            }
            fields = fields.push(self.server_fields(
                CertificateFor::Wired(WiredField::Authority),
                &edit.domain,
                &edit.authority,
                edit.unchecked,
                active,
                (edit.error_for(WiredField::Domain), edit.error_for(WiredField::Authority)),
            ));
        }
        if let Some((None, error)) = &edit.error {
            fields = fields.push(
                enz_banner(error.clone())
                    .tone(BannerTone::Warning)
                    .icon("triangle-alert")
                    .id("network-wired-error")
                    .into_element(),
            );
        }
        let (cancel, save) = self.form_buttons(
            form(Form::Wired(None)),
            form(Form::WiredSave),
            "network-wired",
            saving,
            writes,
            true,
        );
        RowForm::new(row, fields)
            .plain()
            .buttons(cancel, save)
            .view(self)
    }
    fn trust_prompt<'a>(&self, ssid: &str) -> Element<'a, Parent> {
        let palette = self.tokens().palette;
        container(
            column![
                row![
                    enz_icon("shield-check").size(20.0).into_element(),
                    column![
                        enz_text(enzimos_shell::tr!("shell-is-a-trusted-network", "arg0" => enzimos_shell::i18n::argument(&(ssid)))).weight_rung(enzui_theme::WeightRung::Semibold).into_element(),
                        self.caption(tr("shell-choose-trusted-for-home-or-work-nearby-devices-can-find-this-computer-to-sha")),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ]
                .spacing(12),
                row![
                    iced::widget::Space::new().width(Length::Fill),
                    enz_button(tr("shell-public-network"), form(Form::Trust(false))).kind(ButtonKind::Secondary).id("network-trust-public".into()).into_element(),
                    enz_button(tr("shell-trusted-network"), form(Form::Trust(true))).id("network-trust-home".into()).into_element(),
                ]
                .spacing(8),
            ]
            .spacing(12),
        )
        .padding([14, 16])
        .style(move |_| container::Style {
            background: Some(palette.accent_soft.into()),
            border: iced::Border { radius: 12.0.into(), width: 1.0, color: palette.accent },
            ..Default::default()
        })
        .into()
    }
    fn join_form<'a>(&'a self, opener: Element<'a, Parent>) -> Element<'a, Parent> {
        let Some(join) = &self.system.forms.join else {
            return opener;
        };
        let joining = self.busy_with(|r| matches!(r, Request::WifiJoin { .. }));
        let mut fields = column![].spacing(8);
        if join.hidden {
            let mut name = enz_text_field(
                enzimos_shell::i18n::current().text("shell-network-name"),
                enzimos_shell::i18n::current().text("shell-exact-name-including-capitals"),
                &join.ssid,
                |t| form(Form::JoinSsid(t)),
            )
            .id("network-join-ssid".into())
            .enabled(!joining)
            .on_submit(form(Form::JoinSubmit));
            // An open network has no password field, so its name field shows
            // why joining failed.
            if join.security == Security::Open
                && let Some(error) = &join.error
            {
                name = name.error(error.clone());
            }
            fields = fields.push(name.into_element());
            let menu = "network/join-security";
            fields = fields.push(
                form_row(tr("shell-wi-fi-security"))
                    .id_prefix("network-join-security")
                    .accessory_width(crate::settings_app::components::value_menu_width(
                        Security::ALL.map(security_label),
                    ))
                    .value_menu(
                        security_label(join.security),
                        self.menu.as_deref() == Some(menu),
                        Parent::Menu(menu.into(), true),
                        Parent::Menu(menu.into(), false),
                        Security::ALL
                            .map(|security| {
                                (
                                    security_label(security).into(),
                                    form(Form::JoinSecurity(security)),
                                )
                            })
                            .into(),
                    )
                    .enabled(!joining)
                    .into_element(),
            );
        }
        if join.enterprise() {
            fields = fields.push(self.eap_menus(join.eap, join.inner, false, !joining));
            fields = fields.push(
                enz_text_field(
                    enzimos_shell::i18n::current().text("shell-username"),
                    enzimos_shell::i18n::current().text("shell-your-account-at-this-organisation"),
                    &join.identity,
                    |t| form(Form::JoinIdentity(t)),
                )
                .id("network-join-identity".into())
                .enabled(!joining)
                .into_element(),
            );
        }
        let tls = join.enterprise() && join.eap == Eap::Tls;
        if tls {
            for (field, label, placeholder, value, id) in [
                (
                    WiredField::ClientCert,
                    "shell-wired-client-certificate",
                    "shell-wired-client-certificate-example",
                    &join.client_cert,
                    "network-join-client-cert",
                ),
                (
                    WiredField::PrivateKey,
                    "shell-wired-private-key",
                    "shell-wired-private-key-example",
                    &join.private_key,
                    "network-join-private-key",
                ),
            ] {
                fields = fields.push(
                    enz_text_field(tr(label), tr(placeholder), value, move |path| {
                        form(Form::JoinFile(field, path))
                    })
                    .id(id.into())
                    .enabled(!joining)
                    .trailing(
                        enz_toolbar_icon(
                            "folder-open",
                            form(Form::ChooseCertificate(CertificateFor::JoinFile(field))),
                        )
                        .id(format!("{id}-choose").into())
                        .aria_label(tr("shell-choose-file"))
                        .tooltip("")
                        .enabled(!joining)
                        .into_element(),
                    )
                    .into_element(),
                );
            }
        }
        let placeholder = if tls {
            enzimos_shell::i18n::current().text("shell-wired-private-key-password-placeholder")
        } else if join.enterprise() {
            enzimos_shell::i18n::current().text("shell-your-account-password")
        } else {
            enzimos_shell::i18n::current().text("shell-network-password")
        };
        let mut password = enz_text_field(
            enzimos_shell::i18n::current().text(if tls {
                "shell-wired-private-key-password"
            } else {
                "shell-password"
            }),
            placeholder,
            &join.password,
            |t| form(Form::JoinPassword(t)),
        )
        .secure(!join.revealed)
        .secret(true)
        .trailing(
            enz_toolbar_icon(
                if join.revealed { "eye-off" } else { "eye" },
                form(Form::JoinReveal),
            )
            .id("network-join-reveal".into())
            .aria_label(if join.revealed {
                enzimos_shell::i18n::current().text("shell-hide-password")
            } else {
                enzimos_shell::i18n::current().text("shell-show-password")
            })
            .tooltip("")
            .into_element(),
        )
        .on_submit(form(Form::JoinSubmit))
        .id("network-join-password".into())
        .enabled(!joining);
        if let Some(error) = &join.error {
            password = password.error(error.clone());
        }
        let ready = join.ready() && !joining;
        if join.security != Security::Open {
            fields = fields.push(password.into_element());
        }
        if join.enterprise() {
            fields = fields.push(self.server_fields(
                CertificateFor::JoinFile(WiredField::Authority),
                &join.domain,
                &join.authority,
                join.unchecked,
                !joining,
                (None, None),
            ));
        }
        let cancel = enz_button(tr("shell-cancel"), form(Form::Join(None)))
            .id("network-join-cancel".into())
            .enabled(!joining);
        let connect = enz_button(
            if joining {
                tr("shell-connecting")
            } else {
                tr("shell-connect")
            },
            form(Form::JoinSubmit),
        )
        .id("network-join-submit".into())
        .enabled(ready && self.system_writes());
        RowForm::new(opener, fields)
            .buttons(cancel, connect)
            .view(self)
    }
    /// How an 802.1X sign-in recognises the server, shared by enterprise
    /// Wi-Fi and wired 802.1X: `target` picks the messages and ids, and
    /// `errors` are the domain's and the authority file's.
    fn server_fields<'a>(
        &self,
        target: CertificateFor,
        domain: &'a str,
        authority: &'a str,
        unchecked: bool,
        enabled: bool,
        errors: (Option<String>, Option<String>),
    ) -> Element<'a, Parent> {
        let wired = matches!(target, CertificateFor::Wired(_));
        let (prefix, submit) = if wired {
            ("network-wired", Form::WiredSave)
        } else {
            ("network-join", Form::JoinSubmit)
        };
        let checked = !unchecked && enabled;
        let mut domain = enz_text_field(
            tr("shell-sign-in-server-domain"),
            tr("shell-sign-in-server-domain-example"),
            domain,
            move |t| {
                form(if wired {
                    Form::WiredText(WiredField::Domain, t)
                } else {
                    Form::JoinDomain(t)
                })
            },
        )
        .description(tr("shell-sign-in-server-domain-detail"))
        .on_submit(form(submit.clone()))
        .id(format!("{prefix}-domain").into())
        .enabled(checked);
        let mut authority = enz_text_field(
            tr("shell-certificate-authority-file"),
            tr("shell-certificate-authority-file-example"),
            authority,
            move |t| {
                form(if wired {
                    Form::WiredText(WiredField::Authority, t)
                } else {
                    Form::JoinAuthority(t)
                })
            },
        )
        .description(tr("shell-certificate-authority-file-detail"))
        .trailing(
            enz_toolbar_icon("folder-open", form(Form::ChooseCertificate(target)))
                .id(format!("{prefix}-authority-choose").into())
                .aria_label(tr("shell-choose-certificate-authority"))
                .tooltip("")
                .enabled(checked)
                .into_element(),
        )
        .on_submit(form(submit))
        .id(format!("{prefix}-authority").into())
        .enabled(checked);
        if let Some(error) = errors.0 {
            domain = domain.error(error);
        }
        if let Some(error) = errors.1 {
            authority = authority.error(error);
        }
        let mut fields = column![
            domain.into_element(),
            authority.into_element(),
            enzui_widgets::checkbox::enz_checkbox(
                unchecked,
                tr("shell-do-not-check-the-sign-in-server"),
                move |on| {
                    form(if wired {
                        Form::WiredUnchecked(on)
                    } else {
                        Form::JoinUnchecked(on)
                    })
                },
            )
            .into_element(),
        ]
        .spacing(12);
        if unchecked {
            fields = fields.push(
                enz_banner(tr("shell-unchecked-sign-in-server-warning"))
                    .tone(BannerTone::Warning)
                    .icon("triangle-alert")
                    .id(format!("{prefix}-unchecked"))
                    .into_element(),
            );
        }
        fields.into()
    }
    /// The listed network whose form is open.
    fn joining_network(&self) -> Option<&AccessPoint> {
        self.system.forms.join.as_ref()?.point.as_ref()
    }
    fn network_row<'a>(&self, point: &AccessPoint) -> Element<'a, Parent> {
        let subtitle = match (point.active, point.saved, point.secure) {
            (_, false, true) | (true, _, true) if point.enterprise => {
                tr("shell-enterprise-sign-in-with-your-account")
            }
            (true, _, true) => tr("shell-secured"),
            (true, _, false) => tr("shell-open-network"),
            (false, true, _) => tr("shell-saved"),
            (false, false, true) => tr("shell-secured"),
            (false, false, false) => tr("shell-open-network"),
        };
        let joining =
            self.busy_with(|r| matches!(r, Request::WifiJoin { ssid, security: Some(security), .. } if point.is(ssid, *security)));
        let asking = self
            .joining_network()
            .is_some_and(|joining| joining.key() == point.key());
        let trailing: Element<'a, Parent> = if point.active {
            let open = self.system.forms.details.as_deref() == Some(point.ssid.as_str());
            row![
                self.status_badge(enzimos_shell::i18n::tr("shell-connected"), BadgeTone::Success),
                enz_toolbar_icon(
                    if open { "chevron-up" } else { "chevron-down" },
                    form(Form::Details(Some(point.ssid.clone())))
                )
                .aria_label(if open {
                    tr("shell-hide-network-details")
                } else {
                    tr("shell-show-network-details")
                })
                .tooltip("")
                .id(format!("wifi-details-{}", point.key()).into())
                .into_element(),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        } else {
            let mut trailing = row![].spacing(6).align_y(Alignment::Center);
            let message = if point.saved || !point.secure {
                Self::request(Request::WifiJoin {
                    ssid: point.ssid.clone(),
                    password: None,
                    hidden: false,
                    enterprise: None,
                    wpa3: false,
                    security: Some(point.security()),
                })
            } else {
                form(Form::JoinListed(point.clone()))
            };
            trailing = trailing.push(
                enz_button(
                    if joining {
                        tr("shell-connecting")
                    } else {
                        tr("shell-connect")
                    },
                    message,
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("wifi-connect-{}", point.key()).into())
                .enabled(self.system_writes() && !joining && !asking)
                .into_element(),
            );
            if point.saved {
                trailing = trailing.push(
                    enz_toolbar_icon(
                        "x",
                        crate::settings_app::removal::forget(
                            &point.ssid,
                            if point.secure {
                                tr("shell-forget-network-loss")
                            } else {
                                tr("shell-forget-open-network-loss")
                            },
                            format!("wifi-forget-{}", point.key()),
                            Self::request(Request::Forget(point.ssid.clone(), point.security())),
                        ),
                    )
                    .id(format!("wifi-forget-{}", point.key()).into())
                    .aria_label(tr!("shell-forget-2", "arg0" => point.ssid.clone()))
                    .tooltip("")
                    .enabled(self.system_writes())
                    .into_element(),
                );
            } else {
                trailing = trailing.push(iced::widget::Space::new().width(enzui_widgets::toolbar_icon::TitlebarAffordanceTokens::DEFAULT.effective_control_size()));
            }
            trailing.into()
        };
        crate::settings_app::settings_row(point.ssid.clone())
            .subtitle(subtitle)
            .icon(signal_icon(point.signal))
            .control(trailing)
            .into_element()
    }
    fn wifi_card<'a>(&'a self, network: Option<&Network>) -> Element<'a, Parent> {
        let route = "network/wifi";
        let mut rows = column![].spacing(2);
        match network {
            None => rows = rows.push(self.mark_setting(route, self.loading_row())),
            Some(network) if network.networking.is_none() => {
                rows = rows.push(self.mark_setting(
                    route,
                    self.info_row(
                        "wifi-off",
                        tr("shell-network-service-not-running"),
                        tr("shell-network-service-not-running-detail"),
                    ),
                ));
            }
            Some(network) if !network.has_wifi() => {
                rows = rows.push(self.mark_setting(
                    route,
                    self.info_row(
                        "wifi-off",
                        tr("shell-no-wi-fi-adapter"),
                        tr("shell-wireless-networks-appear-here-when-a-wi-fi-adapter-is-connected"),
                    ),
                ));
            }
            Some(network) => {
                let on = network.wifi_radio == Some(true);
                rows = rows.push(
                    self.mark_setting(
                        route,
                        crate::settings_app::settings_row(tr("shell-wi-fi"))
                            .icon(if on { "wifi" } else { "wifi-off" })
                            .id_prefix(format!("control-{route}"))
                            .switch(on, |on| Self::request(Request::WifiRadio(on)))
                            .enabled(self.system_writes() && network.wifi_radio.is_some())
                            .into_element(),
                    ),
                );
                if let Some(ssid) = self.system.forms.trust_prompt.as_ref().filter(|_| on) {
                    rows = rows.push(container(self.trust_prompt(ssid)).padding([6, 4]));
                }
                if on {
                    if network.access_points.is_empty() {
                        rows = rows.push(self.info_row(
                            "search",
                            tr("shell-no-networks-found"),
                            tr("shell-networks-in-range-will-be-listed-here"),
                        ));
                    }
                    const WIFI_INITIAL_OTHER: usize = 8;
                    let joining = self.joining_network();
                    let (compact, hidden) =
                        network.visible_access_points(WIFI_INITIAL_OTHER, joining);
                    let visible: Vec<&AccessPoint> = if self.system.all_wifi {
                        network.access_points.iter().collect()
                    } else {
                        compact
                    };
                    // A scan can drop the network while its password is typed.
                    let lost = self
                        .system
                        .forms
                        .join
                        .as_ref()
                        .and_then(|join| join.point.as_ref())
                        .filter(|point| {
                            !network.access_points.iter().any(|p| p.key() == point.key())
                        });
                    // Networks keep their row, and a form its cursor, as the list is reordered.
                    let mut list: Vec<(String, Element<'a, Parent>)> = Vec::new();
                    for point in visible.into_iter().chain(lost) {
                        let row = self.network_row(point);
                        list.push((
                            point.key(),
                            if joining.is_some_and(|joining| joining.key() == point.key()) {
                                self.join_form(row)
                            } else {
                                row
                            },
                        ));
                        if point.active
                            && self.system.forms.details.as_deref() == Some(point.ssid.as_str())
                        {
                            let wifi = network.interfaces.iter().find(|i| {
                                i.kind == InterfaceKind::Wifi && i.state == LinkState::Connected
                            });
                            if let Some(interface) = wifi {
                                list.push((
                                    format!("{}/details", point.key()),
                                    self.connection_panel(interface, Some(point)),
                                ));
                            }
                        }
                    }
                    rows = rows.push(
                        enzui_widgets::keyed_row::keyed_column(list)
                            .allow_duplicate_keys()
                            .width(Length::Fill)
                            .spacing(2.0),
                    );
                    if hidden > 0 {
                        let expand = !self.system.all_wifi;
                        rows = rows.push(
                            crate::settings_app::settings_row(if expand {
                                tr!("shell-show-more-2", "arg0" => format!("{hidden}"))
                            } else {
                                tr("shell-show-fewer").to_owned()
                            })
                            .disclosure(!expand, Parent::System(Message::ShowAllWifi(expand)))
                            .id(format!("wifi-show-all-{expand}").into())
                            .into_element(),
                        );
                    }
                    let row = crate::settings_app::settings_row(tr("shell-join-a-hidden-network"))
                        .icon("plus")
                        .id("network-join-hidden".into());
                    rows = rows.push(
                        if self.system.forms.join.as_ref().is_some_and(|j| j.hidden) {
                            self.join_form(
                                row.disclosure(true, form(Form::Join(None))).into_element(),
                            )
                        } else {
                            row.action("", form(Form::Join(Some((String::new(), true)))))
                                .enabled(self.system_writes())
                                .into_element()
                        },
                    );
                }
            }
        }
        self.section_card_for(route, rows)
            .title(tr("shell-wi-fi"))
            .description(tr(
                "shell-wireless-networks-in-range-saved-networks-reconnect-automatically",
            ))
            .into_element()
    }
    fn wired_card<'a>(&'a self, network: Option<&Network>) -> Element<'a, Parent> {
        let route = "network/wired";
        let wired: Vec<&Interface> = network.map_or_else(Vec::new, |n| {
            n.interfaces
                .iter()
                .filter(|i| i.kind == InterfaceKind::Ethernet)
                .collect()
        });
        let mut rows = column![].spacing(2);
        if network.is_none() {
            rows = rows.push(self.mark_setting(route, self.loading_row()));
        } else if network.is_some_and(|n| n.networking.is_none()) {
            rows = rows.push(self.mark_setting(
                route,
                self.info_row(
                    "wifi-off",
                    tr("shell-network-service-not-running"),
                    tr("shell-network-service-not-running-detail"),
                ),
            ));
        } else if wired.is_empty() {
            rows = rows.push(self.mark_setting(
                route,
                self.info_row(
                    "cable",
                    tr("shell-no-wired-adapter"),
                    tr("shell-ethernet-connections-appear-here-when-an-adapter-is-present"),
                ),
            ));
        }
        for (index, interface) in wired.iter().enumerate() {
            let title = if wired.len() > 1 {
                tr!("shell-ethernet", "arg0" => format!("{:}", index + 1))
            } else {
                tr("shell-ethernet-2").to_owned()
            };
            let connected = interface.state == LinkState::Connected;
            let tone = if connected {
                BadgeTone::Success
            } else {
                BadgeTone::Default
            };
            let open = connected
                && self.system.forms.details.as_deref() == Some(interface.connection.as_str());
            let mut trailing = row![self.status_badge(interface.state.label(), tone)]
                .spacing(6)
                .align_y(Alignment::Center);
            if connected && !interface.connection.is_empty() {
                trailing = trailing.push(
                    enz_toolbar_icon(
                        if open { "chevron-up" } else { "chevron-down" },
                        form(Form::Details(Some(interface.connection.clone()))),
                    )
                    .aria_label(if open {
                        tr("shell-hide-connection-details")
                    } else {
                        tr("shell-show-connection-details")
                    })
                    .tooltip("")
                    .id(format!("wired-details-{index}").into())
                    .into_element(),
                );
            }
            let row = crate::settings_app::settings_row(title)
                .subtitle(interface.device.clone())
                .icon("ethernet-port")
                .control(trailing)
                .into_element();
            rows = rows.push(if index == 0 {
                self.mark_setting(route, row)
            } else {
                row
            });
            if open {
                rows = rows.push(self.connection_panel(interface, None));
            }
            // A network that requires 802.1X never connects without it, so
            // the sign-in is offered on a plugged-in link as well.
            if matches!(interface.state, LinkState::Disconnected | LinkState::Connecting) {
                rows = rows.push(
                    container(self.wired_security_editor(interface, self.system_writes()))
                        .padding(iced::Padding::default().left(22.0).bottom(8.0)),
                );
            }
        }
        self.section_card_for(route, rows)
            .title(tr("shell-wired"))
            .description(tr("shell-cable-connections-are-configured-automatically"))
            .into_element()
    }
    fn vpn_card<'a>(&'a self, network: Option<&Network>) -> Element<'a, Parent> {
        let route = "network/vpn";
        let mut rows = column![].spacing(2);
        if let Some(on) = network.and_then(|n| n.vpn_lock) {
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-vpn-lock"))
                    .subtitle(tr("shell-vpn-lock-detail"))
                    .icon("shield")
                    .id_prefix("network-vpn-lock")
                    .switch(on, |enabled| Self::request(Request::VpnLock(enabled)))
                    .enabled(
                        self.system_writes()
                            && !self.busy_with(|r| matches!(r, Request::VpnLock(_))),
                    )
                    .into_element(),
            );
        }
        let tunnels: Vec<&Interface> = network.map_or_else(Vec::new, |n| {
            n.interfaces
                .iter()
                .filter(|i| {
                    i.kind == InterfaceKind::Vpn && !n.vpns.iter().any(|v| v.name == i.connection)
                })
                .collect()
        });
        let writes = self.system_writes();
        match network {
            None => rows = rows.push(self.mark_setting(route, self.loading_row())),
            Some(network) if network.networking.is_none() => {
                rows = rows.push(self.mark_setting(
                    route,
                    self.info_row(
                        "wifi-off",
                        tr("shell-network-service-not-running"),
                        tr("shell-network-service-not-running-detail"),
                    ),
                ));
            }
            Some(network) => {
                if network.vpns.is_empty() && tunnels.is_empty() {
                    rows = rows.push(self.mark_setting(
                        route,
                        self.info_row(
                            "shield",
                            tr("shell-no-vpn-connections"),
                            tr("shell-import-a-wireguard-or-openvpn-profile-from-your-provider"),
                        ),
                    ));
                }
                const SHOWN: usize = 4;
                let limit = if self.system.all_vpns {
                    usize::MAX
                } else {
                    SHOWN.max(network.vpns.iter().filter(|v| v.active).count())
                };
                for (index, vpn) in network.vpns.iter().take(limit).enumerate() {
                    let uuid = vpn.uuid.clone();
                    let open = self.system.forms.vpn_open.as_deref() == Some(vpn.uuid.as_str());
                    let connecting =
                        self.busy_with(|r| matches!(r, Request::Vpn(u, _) if *u == vpn.uuid));
                    let kind = vpn.vpn.as_ref().map_or("VPN", |v| v.service.label());
                    let state = if connecting {
                        tr("shell-connecting")
                    } else if vpn.active {
                        tr("shell-connected")
                    } else {
                        tr("shell-off")
                    };
                    let row = crate::settings_app::settings_row(vpn.name.clone())
                        .subtitle(format!("{kind} · {state}"))
                        .icon("shield")
                        .control(
                            row![
                                enz_toolbar_icon(
                                    if open { "chevron-up" } else { "settings-2" },
                                    form(Form::VpnOpen(if open {
                                        None
                                    } else {
                                        Some(vpn.uuid.clone())
                                    }))
                                )
                                .id(format!("vpn-settings-{}", vpn.uuid).into())
                                .aria_label(enzimos_shell::tr!("shell-a11y-options-for", "arg0" => enzimos_shell::i18n::argument(&(vpn.name))))
                                .tooltip("")
                                .into_element(),
                                {
                                    let toggle =
                                        enzui_widgets::switch::switch(vpn.active, move |on| {
                                            Self::request(Request::Vpn(uuid.clone(), on))
                                        })
                                        .label(vpn.name.clone());
                                    let toggle = if writes && !connecting {
                                        toggle
                                    } else {
                                        toggle.on_toggle_maybe(None::<fn(bool) -> Parent>)
                                    };
                                    Element::from(toggle)
                                },
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                        )
                        .into_element();
                    rows = rows.push(if index == 0 {
                        self.mark_setting(route, row)
                    } else {
                        row
                    });
                    if open {
                        let details =
                            vpn.vpn
                                .clone()
                                .unwrap_or(enzimos_shell::system_settings::Vpn {
                                    service: enzimos_shell::system_settings::VpnService::Other,
                                    route_all: true,
                                    covers: None,
                                    metered: false,
                                    split_by_peers: false,
                                    sign_in: None,
                                });
                        let (all, metered) = (vpn.uuid.clone(), vpn.uuid.clone());
                        // An OpenVPN password profile needs its sign-in name in
                        // the profile; the password prompt cannot supply it.
                        let sign_in = details.sign_in.as_ref().map(|current| {
                            let uuid = vpn.uuid.clone();
                            let editing: Option<&str> = self.system.forms.vpn_username.as_ref().filter(|(id, _)| *id == uuid).map(|(_, name)| name.as_str());
                            let changed = editing.is_some_and(|name| Some(name.trim()) != current.as_deref() && enzimos_shell::system_settings::valid_vpn_username(name));
                            let field_uuid = uuid.clone();
                            let placeholder = if current.is_some() { tr("shell-type-a-new-name-to-change-it") } else { tr("shell-the-name-your-vpn-provider-gave-you") };
                            let mut block = column![
                                enz_text_field(enzimos_shell::i18n::current().text("shell-sign-in-name"), placeholder, editing.unwrap_or(""), move |t| form(Form::VpnUsername(field_uuid.clone(), t)))
                                    .on_submit(form(Form::VpnUsernameSave))
                                    .id(format!("vpn-username-{uuid}").into())
                                    .enabled(writes)
                                    .into_element(),
                            ].spacing(6);
                            if let Some(name) = current {
                                block = block.push(self.caption(tr!("shell-signs-in-as", "arg0" => name.clone())));
                            } else if editing.is_none() {
                                block = block.push(self.caption(tr("shell-this-vpn-asks-for-a-name-and-a-password-add-the-name-before-you-connect")));
                            }
                            if changed {
                                block = block.push(row![
                                    iced::widget::Space::new().width(Length::Fill),
                                    enz_button(enzimos_shell::i18n::tr("shell-save"), form(Form::VpnUsernameSave)).kind(ButtonKind::Accent).size(ButtonSize::Sm).id(format!("vpn-username-save-{uuid}").into()).enabled(writes).into_element(),
                                ]);
                            }
                            Element::from(container(block).padding([4, 12]))
                        });
                        let mut routing = crate::settings_app::settings_row(tr("shell-send-all-traffic-through-the-vpn"));
                        if let Some(covers) = details.covers.filter(|_| vpn.active) {
                            routing = routing.subtitle(tr(tunnel_coverage(covers)));
                        }
                        let options = column![
                            routing
                                .switch(details.route_all, move |on| Self::request(Request::VpnRouteAll { uuid: all.clone(), all: on }))
                                .enabled(writes && !details.split_by_peers)
                                .into_element(),
                            crate::settings_app::settings_row(tr("shell-metered-connection"))
                                .subtitle(tr("shell-apps-avoid-large-downloads-while-it-is-connected"))
                                .switch(details.metered, move |on| Self::request(Request::VpnMetered { uuid: metered.clone(), metered: on }))
                                .enabled(writes)
                                .into_element(),
                            row![
                                if vpn.active { self.caption(tr("shell-turn-the-vpn-off-to-remove-it")) } else { iced::widget::Space::new().into() },
                                iced::widget::Space::new().width(Length::Fill),
                                enz_button(tr("shell-remove-vpn"), crate::settings_app::removal::remove(&vpn.name, tr("shell-remove-vpn-loss"), format!("vpn-remove-{}", vpn.uuid), Self::request(Request::VpnRemove(vpn.uuid.clone()))))
                                    .id(format!("vpn-remove-{}", vpn.uuid).into())
                                    .kind(ButtonKind::DestructiveOutlined)
                                    .size(ButtonSize::Sm)
                                    .enabled(writes && !vpn.active)
                                    .into_element(),
                            ]
                            .padding([4, 12]),
                        ]
                        .spacing(2);
                        let options = match sign_in {
                            Some(sign_in) => column![sign_in, options].spacing(2),
                            None => options,
                        };
                        rows = rows.push(container(options).padding(iced::Padding {
                            left: 28.0,
                            ..iced::Padding::ZERO
                        }));
                    }
                }
                if network.vpns.len() > SHOWN {
                    let hidden = network.vpns.len().saturating_sub(limit);
                    rows = rows.push(
                        crate::settings_app::settings_row(if hidden > 0 {
                            tr!("shell-show-more-2", "arg0" => format!("{:}", hidden))
                        } else {
                            tr("shell-show-fewer").to_owned()
                        })
                        .disclosure(hidden == 0, Parent::System(Message::ShowAllVpns(hidden > 0)))
                        .id(format!("vpn-show-all-{}", hidden > 0).into())
                        .into_element(),
                    );
                }
                for (index, tunnel) in tunnels.iter().enumerate() {
                    let row = crate::settings_app::settings_row(tunnel.device.clone())
                        .subtitle(tr("shell-managed-by-another-application"))
                        .icon("shield-check")
                        .control(self.status_badge(tunnel.state.label(), BadgeTone::Success))
                        .into_element();
                    rows = rows.push(if index == 0 && network.vpns.is_empty() {
                        self.mark_setting(route, row)
                    } else {
                        row
                    });
                }
                rows = rows.push(self.vpn_manual_form(writes));
                let import = crate::settings_app::settings_row(tr("shell-import-a-vpn-profile"))
                    .icon("plus")
                    .id("network-vpn-import".into());
                rows = rows.push(match &self.system.forms.vpn_path {
                    None => import
                        .action(
                            "",
                            Parent::FileChooser(
                                super::super::settings_file_chooser::Message::OpenVpn,
                            ),
                        )
                        .enabled(writes)
                        .into_element(),
                    Some(path) => {
                        let importing = self.busy_with(|r| matches!(r, Request::VpnImport(_)));
                        RowForm::new(
                            import
                                .disclosure(true, form(Form::VpnPath(None)))
                                .into_element(),
                            column![enz_text(path).wrap(true).into_element()],
                        )
                        .buttons(
                            enz_button(tr("shell-cancel"), form(Form::VpnPath(None)))
                                .id("network-vpn-path-cancel".into())
                                .enabled(!importing),
                            enz_button(
                                if importing {
                                    tr("shell-importing")
                                } else {
                                    tr("shell-import")
                                },
                                form(Form::VpnSubmit),
                            )
                            .id("network-vpn-submit".into())
                            .enabled(writes && !importing && !path.trim().is_empty()),
                        )
                        .view(self)
                    }
                });
            }
        }
        self.section_card_for(route, rows)
            .title("VPN")
            .description(tr("shell-private-tunnels-to-another-network"))
            .into_element()
    }
    fn vpn_manual_form<'a>(&'a self, writes: bool) -> Element<'a, Parent> {
        use super::forms::VpnField;
        use enzimos_shell::vpn_manual::Kind;
        let opener = crate::settings_app::settings_row(tr("shell-vpn-add-manually"))
            .subtitle(tr("shell-vpn-add-manually-detail"))
            .icon("plus")
            .id("network-vpn-manual".into());
        let Some(spec) = &self.system.forms.vpn_manual else {
            return opener
                .action("", form(Form::VpnManual(true)))
                .enabled(writes)
                .into_element();
        };
        let route = "network/vpn-kind";
        let adding = self.busy_with(|r| matches!(r, Request::VpnAdd(_)));
        let fields = spec.kind.fields();
        let choices: Vec<(String, Parent)> = Kind::ALL
            .into_iter()
            .map(|kind| (kind.label().to_owned(), form(Form::VpnManualKind(kind))))
            .collect();
        let text = |field: VpnField,
                    label: &'static str,
                    placeholder: &'static str,
                    value: &'a str,
                    id: &'static str| {
            enz_text_field(label, placeholder, value, move |t| {
                form(Form::VpnManualField(field, t))
            })
            .on_submit(form(Form::VpnManualSubmit))
            .id(id.into())
            .enabled(!adding)
        };
        let mut rows = column![
            form_row(tr("shell-vpn-type"))
                .subtitle(match spec.kind {
                    Kind::Pptp => tr("shell-vpn-pptp-warning"),
                    Kind::AnyConnect | Kind::GlobalProtect | Kind::Fortinet | Kind::Pulse =>
                        tr("shell-vpn-openconnect-detail"),
                    Kind::L2tp => tr("shell-vpn-l2tp-detail"),
                    Kind::Ikev2 => tr("shell-vpn-ikev2-detail"),
                    Kind::Vpnc => tr("shell-vpn-vpnc-detail"),
                })
                .subtitle_wrap(true)
                .value_menu(
                    spec.kind.label().to_owned(),
                    self.menu.as_deref() == Some(route),
                    Parent::Menu(route.into(), true),
                    Parent::Menu(route.into(), false),
                    choices
                )
                .enabled(!adding)
                .into_element(),
            text(
                VpnField::Name,
                tr("shell-vpn-name"),
                tr("shell-vpn-name-placeholder"),
                &spec.name,
                "network-vpn-manual-name",
            )
            .into_element(),
            text(
                VpnField::Server,
                tr("shell-vpn-server"),
                tr("shell-vpn-server-placeholder"),
                &spec.gateway,
                "network-vpn-manual-server",
            )
            .into_element(),
        ];
        if fields.method {
            rows = rows.push(
                form_row(tr("shell-vpn-ikev2-psk"))
                    .subtitle(tr("shell-vpn-ikev2-psk-detail"))
                    .switch(spec.psk, |on| form(Form::VpnManualPsk(on)))
                    .enabled(!adding)
                    .into_element(),
            );
        }
        if fields.group {
            rows = rows.push(
                text(
                    VpnField::Group,
                    tr("shell-vpn-group"),
                    tr("shell-vpn-group-placeholder"),
                    &spec.group,
                    "network-vpn-manual-group",
                )
                .into_element(),
            );
        }
        if fields.user && !(spec.kind == Kind::Ikev2 && spec.psk) {
            rows = rows.push(
                text(
                    VpnField::User,
                    tr("shell-vpn-user"),
                    "",
                    &spec.user,
                    "network-vpn-manual-user",
                )
                .description(tr("shell-vpn-password-asked"))
                .into_element(),
            );
        }
        let secret = match fields.secret {
            Some(enzimos_shell::vpn_manual::Secret::PreShared) => Some(tr("shell-vpn-psk")),
            Some(enzimos_shell::vpn_manual::Secret::Group) => Some(tr("shell-vpn-group-secret")),
            None if spec.kind == Kind::Ikev2 && spec.psk => Some(tr("shell-vpn-psk")),
            None => None,
        };
        if let Some(label) = secret {
            let revealed = self.system.forms.vpn_manual_reveal;
            rows = rows.push(
                text(
                    VpnField::Secret,
                    label,
                    "",
                    &spec.secret,
                    "network-vpn-manual-secret",
                )
                .secure(!revealed)
                .secret(true)
                .trailing(
                    enz_toolbar_icon(
                        if revealed { "eye-off" } else { "eye" },
                        form(Form::VpnManualReveal),
                    )
                    .id("network-vpn-manual-reveal".into())
                    .aria_label(if revealed {
                        tr("shell-hide-password")
                    } else {
                        tr("shell-show-password")
                    })
                    .tooltip("")
                    .into_element(),
                )
                .into_element(),
            );
        }
        if let Some(problem) = self.system.forms.vpn_manual_error {
            rows = rows.push(enz_banner(problem).tone(BannerTone::Danger).into_element());
        }
        RowForm::new(
            opener
                .disclosure(true, form(Form::VpnManual(false)))
                .into_element(),
            rows,
        )
        .buttons(
            enz_button(tr("shell-cancel"), form(Form::VpnManual(false)))
                .id("network-vpn-manual-cancel".into())
                .enabled(!adding),
            enz_button(
                if adding {
                    tr("shell-vpn-adding")
                } else {
                    tr("shell-vpn-add")
                },
                form(Form::VpnManualSubmit),
            )
            .id("network-vpn-manual-submit".into())
            .enabled(writes && !adding),
        )
        .view(self)
    }
    fn internet_card<'a>(&'a self, network: Option<&Network>) -> Element<'a, Parent> {
        use enzimos_shell::network_connectivity::State;
        let route = "network/internet";
        let mut rows = column![].spacing(2);
        let writes = self.system_writes();
        match network {
            None => rows = rows.push(self.mark_setting(route, self.loading_row())),
            Some(network) if network.networking.is_none() => {
                rows = rows.push(self.mark_setting(
                    route,
                    self.info_row(
                        "wifi-off",
                        tr("shell-network-service-not-running"),
                        tr("shell-network-service-not-running-detail"),
                    ),
                ));
            }
            Some(network) => {
                let connectivity = &network.connectivity;
                let checking = self.busy_with(|r| matches!(r, Request::ConnectivityCheck));
                let (icon, subtitle) = match (connectivity.checks, connectivity.state) {
                    (Some(false), _) => ("globe", tr("shell-not-checked-internet-checks-are-off")),
                    (None, State::Unknown) => (
                        "globe",
                        tr("shell-this-system-does-not-check-internet-access"),
                    ),
                    (_, State::Full) => ("globe", tr("shell-this-computer-reaches-the-internet")),
                    (_, State::Portal) => (
                        "log-in",
                        tr("shell-this-network-asks-you-to-sign-in-before-it-lets-traffic-through"),
                    ),
                    (_, State::Limited) => (
                        "globe-lock",
                        tr(
                            "shell-connected-to-a-network-but-the-internet-does-not-answer-a-vpn-or-dns-setting",
                        ),
                    ),
                    (_, State::None) => ("globe", tr("shell-no-network-connection")),
                    (_, State::Unknown) => ("globe", tr("shell-not-checked-yet")),
                };
                let mut status =
                    crate::settings_app::settings_row(if connectivity.checks == Some(false) {
                        tr("shell-internet")
                    } else {
                        connectivity.state.label()
                    })
                    .subtitle(subtitle)
                    .icon(icon);
                if connectivity.checks == Some(true) {
                    status = status.control(
                        enz_button(
                            if checking {
                                tr("shell-checking")
                            } else {
                                tr("shell-check-again")
                            },
                            Self::request(Request::ConnectivityCheck),
                        )
                        .id("network-connectivity-check".into())
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .enabled(writes && !checking)
                        .into_element(),
                    );
                }
                rows = rows.push(self.mark_setting(route, status.into_element()));
                if connectivity.sign_in().is_some() && !self.system.forms.portal_dismissed {
                    rows = rows.push(
                        container(
                            row![
                                enz_text(tr(
                                    "shell-signing-in-opens-the-network-s-page-in-your-browser"
                                ))
                                .size(enzui_widgets::text::TextSize::Caption)
                                .wrap(true)
                                .into_element(),
                                iced::widget::Space::new().width(Length::Fill),
                                enz_button(tr("shell-not-now"), form(Form::PortalDismiss))
                                    .id("network-portal-dismiss".into())
                                    .kind(ButtonKind::Plain)
                                    .size(ButtonSize::Sm)
                                    .into_element(),
                                enz_button(
                                    tr("shell-sign-in"),
                                    Self::request(Request::PortalSignIn)
                                )
                                .kind(ButtonKind::Accent)
                                .size(ButtonSize::Sm)
                                .id("network-portal-sign-in".into())
                                .enabled(writes)
                                .into_element(),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12]),
                    );
                }
                if let Some(enabled) = connectivity.checks {
                    rows = rows.push(
                        crate::settings_app::settings_row(tr("shell-check-for-internet-access"))
                            .icon("radar")
                            .subtitle(tr("shell-contacts-a-fixed-address-now-and-then-to-notice-sign-in-pages-and-outages"))
                            .id_prefix("control-network/internet-checks")
                            .switch(enabled, |on| Self::request(Request::ConnectivityChecks(on)))
                            .enabled(writes)
                            .into_element(),
                    );
                }
            }
        }
        rows = rows.push(match network {
            Some(_) => self.airplane_row(network),
            None => self.mark_control_anchor("network/airplane", iced::widget::Space::new()),
        });
        self.section_card_for(route, rows)
            .title(tr("shell-internet"))
            .into_element()
    }
    fn firewall_card<'a>(&self, network: Option<&Network>) -> Element<'a, Parent> {
        let route = "network/firewall";
        let content: Element<'a, Parent> = match network.map(|n| n.firewall.as_ref()) {
            None => self.loading_row(),
            Some(None) => self.info_row(
                "shield-off",
                tr("shell-no-firewall-is-installed"),
                tr("shell-install-firewalld-to-filter-incoming-connections"),
            ),
            Some(Some(firewall)) => {
                crate::settings_app::settings_row(tr("shell-block-incoming-connections"))
                    .subtitle(if firewall.running {
                        tr("shell-on-public-networks-trusted-networks-still-allow-local-sharing")
                    } else {
                        tr("shell-off-incoming-connections-are-not-filtered")
                    })
                    .icon(if firewall.running {
                        "shield-check"
                    } else {
                        "shield-off"
                    })
                    .id_prefix(format!("control-{route}"))
                    .switch(firewall.running, |on| Self::request(Request::Firewall(on)))
                    .enabled(self.system_writes())
                    .into_element()
            }
        };
        self.section_card_for(route, self.mark_setting(route, content))
            .title(tr("shell-firewall"))
            .description(tr(
                "shell-whether-a-network-is-trusted-is-set-per-connection-under-its-details",
            ))
            .into_element()
    }
    fn airplane_row<'a>(&self, network: Option<&Network>) -> Element<'a, Parent> {
        let route = "network/airplane";
        let content: Element<'a, Parent> = match network {
            Some(network) if network.has_wifi() => {
                crate::settings_app::settings_row(tr("shell-airplane-mode"))
                    .subtitle(tr("shell-turns-off-wi-fi-and-bluetooth"))
                    .icon("plane")
                    .id_prefix(format!("control-{route}"))
                    .switch(network.airplane(), |on| {
                        Self::request(Request::Airplane(on))
                    })
                    .enabled(self.system_writes())
                    .into_element()
            }
            Some(_) => self.info_row(
                "plane",
                tr("shell-airplane-mode"),
                tr("shell-available-when-this-computer-has-a-wireless-radio"),
            ),
            None => self.loading_row(),
        };
        self.mark_setting(route, content)
    }
    fn network_service_unavailable_card<'a>(&'a self) -> Element<'a, Parent> {
        let checking = self.system.in_flight == Some(Panel::Network);
        let row = crate::settings_app::settings_row(tr("shell-network-service-not-running"))
            .icon("wifi-off")
            .subtitle(tr("shell-network-service-not-running-detail"))
            .subtitle_wrap(true)
            .control(
                enz_button(
                    if checking {
                        tr("shell-checking")
                    } else {
                        tr("shell-check-again")
                    },
                    Parent::System(Message::RefreshPanel),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id("network-service-refresh".into())
                .enabled(!checking)
                .into_element(),
            )
            .into_element();
        self.section_card_for("network/wifi", self.mark_setting("network/wifi", row))
            .title(tr("shell-network"))
            .into_element()
    }
    pub(super) fn network_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let network = match self.reading(Panel::Network) {
            Some(Reading::Network(network)) => Some(network),
            _ => None,
        };
        let body = if network.as_ref().is_some_and(|n| n.networking.is_none()) {
            body.push(self.network_service_unavailable_card())
                .push(self.proxy_card(network.as_ref()))
        } else {
            body.push(self.internet_card(network.as_ref()))
                .push(self.wifi_card(network.as_ref()))
                .push(self.hotspot_card(network.as_ref()))
                .push(self.wired_card(network.as_ref()))
                .push(self.proxy_card(network.as_ref()))
                .push(self.vpn_card(network.as_ref()))
        };
        if self.offers(enzimos_shell::platform::Feature::FirewallSwitch) {
            body.push(self.firewall_card(network.as_ref()))
        } else {
            body
        }
    }
}

/// The metered row's value and subtitle message keys. An automatic profile
/// shows NetworkManager's current decision, and none while it has not made one.
fn metered_labels(
    profile: &enzimos_shell::system_settings::Profile,
    detected: Option<bool>,
) -> (&'static str, &'static str) {
    match (profile.metered_automatic, profile.metered, detected) {
        (true, _, Some(true)) => (
            "shell-automatic",
            "shell-metered-automatic-currently-metered",
        ),
        (true, _, Some(false)) => (
            "shell-automatic",
            "shell-metered-automatic-currently-not-metered",
        ),
        (true, _, None) => ("shell-automatic", "shell-automatic"),
        (false, true, _) => (
            "shell-metered",
            "shell-apps-avoid-large-downloads-while-it-is-connected",
        ),
        (false, false, _) => (
            "shell-not-metered",
            "shell-apps-download-normally-while-it-is-connected",
        ),
    }
}
