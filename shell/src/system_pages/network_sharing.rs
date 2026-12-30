use super::forms::Form;
use super::*;
use crate::settings_app::row_form::{RowForm, form_row};
use enzimos_shell::network_proxy::{self, Mode};
use enzimos_shell::system_settings::{Network, Secret, hotspot};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    text_field::enz_text_field,
};
use iced::widget::column;

fn form(event: Form) -> Parent {
    Parent::System(Message::Form(event))
}

fn mode_label(mode: Mode) -> &'static str {
    tr(match mode {
        Mode::Off => "shell-off",
        Mode::Manual => "shell-network-proxy-manual",
        Mode::Automatic => "shell-automatic",
    })
}

impl SettingsApp {
    pub(super) fn proxy_card<'a>(&'a self, network: Option<&Network>) -> Element<'a, Parent> {
        let route = "network/proxy";
        let writes = self.system_writes();
        let content = match network {
            None => self.loading_row(),
            Some(network) => match &network.proxy {
                None => self.info_row(
                    "globe",
                    tr("shell-network-proxy"),
                    tr("shell-network-proxy-unavailable"),
                ),
                Some(config) => crate::settings_app::settings_row(tr("shell-network-proxy"))
                    .icon("globe")
                    .subtitle(mode_label(config.mode))
                    .control(
                        enz_button(tr("shell-edit"), form(Form::ProxyEdit(true)))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .enabled(writes && self.system.forms.proxy.is_none())
                            .id("network-proxy-edit".into())
                            .into_element(),
                    )
                    .into_element(),
            },
        };
        let content = match &self.system.forms.proxy {
            Some(edit) => self.proxy_form(content, edit, writes),
            None => content,
        };
        self.section_card_for(route, self.mark_setting(route, content))
            .title(tr("shell-network-proxy"))
            .into_element()
    }

    fn proxy_form<'a>(
        &'a self,
        opener: Element<'a, Parent>,
        edit: &'a network_proxy::Configuration,
        writes: bool,
    ) -> Element<'a, Parent> {
        let menu = "network/proxy-mode";
        let locale = enzimos_shell::i18n::current();
        let saving = self.busy_with(|request| matches!(request, Request::Proxy(_)));
        let interactive = writes && !saving;
        // An empty field shows its example instead.
        let wrong = |value: &str, valid: bool, message: &'static str| {
            if valid || value.trim().is_empty() {
                ""
            } else {
                tr(message)
            }
        };
        let mut rows = column![
            form_row(tr("shell-network-proxy-mode"))
                .id_prefix("control-network-proxy-mode")
                .value_menu(
                    mode_label(edit.mode),
                    self.menu.as_deref() == Some(menu),
                    Parent::Menu(menu.into(), true),
                    Parent::Menu(menu.into(), false),
                    [Mode::Off, Mode::Manual, Mode::Automatic]
                        .map(|mode| { (mode_label(mode).into(), form(Form::ProxyMode(mode))) })
                        .into(),
                )
                .enabled(interactive)
                .into_element(),
        ];
        match edit.mode {
            Mode::Manual => {
                rows = rows
                    .push(
                        enz_text_field(
                            locale.text("shell-network-proxy-host"),
                            "proxy.example.com",
                            &edit.host,
                            |value| form(Form::ProxyHost(value)),
                        )
                        .error(wrong(
                            &edit.host,
                            edit.valid_host(),
                            "shell-network-proxy-host-invalid",
                        ))
                        .id("network-proxy-host".into())
                        .enabled(interactive)
                        .into_element(),
                    )
                    .push(
                        enz_text_field(
                            locale.text("shell-network-proxy-port"),
                            "8080",
                            &edit.port,
                            |value| form(Form::ProxyPort(value)),
                        )
                        .error(wrong(
                            &edit.port,
                            edit.valid_port(),
                            "shell-network-proxy-port-invalid",
                        ))
                        .id("network-proxy-port".into())
                        .enabled(interactive)
                        .into_element(),
                    );
            }
            Mode::Automatic => {
                rows = rows.push(
                    enz_text_field(
                        locale.text("shell-network-proxy-pac"),
                        "https://example.com/proxy.pac",
                        &edit.pac,
                        |value| form(Form::ProxyPac(value)),
                    )
                    .description(locale.text("shell-network-proxy-pac-description"))
                    .error(wrong(
                        &edit.pac,
                        edit.valid_pac(),
                        "shell-network-proxy-pac-invalid",
                    ))
                    .id("network-proxy-pac".into())
                    .enabled(interactive)
                    .into_element(),
                );
            }
            Mode::Off => {}
        }
        if edit.mode != Mode::Off {
            rows = rows.push(
                enz_text_field(
                    locale.text("shell-network-proxy-bypass"),
                    "localhost, 127.0.0.0/8",
                    &edit.bypass,
                    |value| form(Form::ProxyBypass(value)),
                )
                .description(locale.text("shell-network-proxy-bypass-description"))
                .error(wrong(
                    &edit.bypass,
                    edit.valid_bypass(),
                    "shell-network-proxy-bypass-invalid",
                ))
                .id("network-proxy-bypass".into())
                .enabled(interactive)
                .into_element(),
            );
        }
        rows = rows.push(self.caption(tr("shell-network-proxy-apps")));
        RowForm::new(opener, rows)
            .buttons(
                enz_button(tr("shell-cancel"), form(Form::ProxyEdit(false)))
                    .id("network-proxy-cancel".into())
                    .enabled(!saving),
                enz_button(
                    tr(if saving {
                        "shell-applying"
                    } else {
                        "shell-apply"
                    }),
                    form(Form::ProxySave),
                )
                .id("network-proxy-save".into())
                .enabled(interactive && edit.valid()),
            )
            .view(self)
    }

    pub(super) fn hotspot_card<'a>(&'a self, network: Option<&Network>) -> Element<'a, Parent> {
        let route = "network/hotspot";
        let writes = self.system_writes();
        let busy = self.busy_with(|request| {
            matches!(
                request,
                Request::HotspotStart { .. } | Request::HotspotStop(_)
            )
        });
        let title = tr("shell-hotspot");
        let content = match network {
            None => self.loading_row(),
            Some(network) if network.networking.is_none() => self.info_row(
                "wifi-off",
                tr("shell-network-service-not-running"),
                tr("shell-network-service-not-running-detail"),
            ),
            Some(network) => {
                let status = &network.hotspot;
                if let Some(active) = &status.active {
                    crate::settings_app::settings_row(title)
                        .icon("wifi")
                        .subtitle(active.ssid.clone())
                        .control(
                            enz_button(
                                tr("shell-hotspot-stop"),
                                Self::request(Request::HotspotStop(active.uuid.clone())),
                            )
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .enabled(writes && !busy)
                            .id("network-hotspot-stop".into())
                            .into_element(),
                        )
                        .into_element()
                } else if !status.supported {
                    self.info_row("wifi-off", title, tr("shell-hotspot-unsupported"))
                } else {
                    let (label, ready) =
                        if network.wifi_radio != Some(true) || network.networking != Some(true) {
                            (tr("shell-hotspot-enable-wifi"), false)
                        } else if !status.ready {
                            (tr("shell-hotspot-unavailable"), false)
                        } else {
                            (tr("shell-hotspot-share"), true)
                        };
                    crate::settings_app::settings_row(title)
                        .icon("wifi")
                        .subtitle(label)
                        .control(
                            enz_button(tr("shell-hotspot-set-up"), form(Form::HotspotEdit(true)))
                                .kind(ButtonKind::Secondary)
                                .size(ButtonSize::Sm)
                                .enabled(
                                    writes && ready && !busy && self.system.forms.hotspot.is_none(),
                                )
                                .id("network-hotspot-edit".into())
                                .into_element(),
                        )
                        .into_element()
                }
            }
        };
        let content = if let Some(edit) = &self.system.forms.hotspot {
            let writable = writes && !busy;
            let locale = enzimos_shell::i18n::current();
            let ready = network.is_some_and(|n| {
                n.hotspot.ready && n.hotspot.active.is_none() && n.wifi_radio == Some(true)
            });
            RowForm::new(
                content,
                column![
                    enz_text_field(
                        locale.text("shell-network-name"),
                        "enzimOS",
                        &edit.ssid,
                        |value| form(Form::HotspotName(value))
                    )
                    .id("network-hotspot-name".into())
                    .enabled(writable)
                    .into_element(),
                    enz_text_field(
                        locale.text("shell-password"),
                        "",
                        &edit.password.0,
                        |value| form(Form::HotspotPassword(Secret(value)))
                    )
                    .secure(true)
                    .description(locale.text("shell-hotspot-password-description"))
                    .id("network-hotspot-password".into())
                    .enabled(writable)
                    .into_element(),
                    self.caption(tr("shell-hotspot-wifi-disconnect")),
                ],
            )
            .buttons(
                enz_button(tr("shell-cancel"), form(Form::HotspotEdit(false)))
                    .enabled(!busy)
                    .id("network-hotspot-cancel".into()),
                enz_button(
                    tr(if busy {
                        "shell-applying"
                    } else {
                        "shell-hotspot-start"
                    }),
                    form(Form::HotspotStart),
                )
                .enabled(
                    writable && ready && hotspot::valid_credentials(&edit.ssid, &edit.password.0),
                )
                .id("network-hotspot-start".into()),
            )
            .view(self)
        } else {
            content
        };
        self.section_card_for(route, self.mark_setting(route, content))
            .title(title)
            .into_element()
    }
}
