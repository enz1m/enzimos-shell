//! Settings → Remote access → Private networks: install, sign in to and remove Tailscale and
//! NetBird.
use super::*;
use crate::settings_app::row_form::{OpenForm, RowForm};
use enzimos_shell::i18n::tr;
use enzimos_shell::mesh::{self, Action, Change, Connected, Network, Overview, Packages, Sign};
use enzimos_shell::system_settings::enzimos::Planned;
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use enzui_widgets::text_field::enz_text_field;
use iced::widget::{column, container, row};

/// The sign-in form of one provider.
#[derive(Clone, Debug, Default)]
pub(super) struct Form {
    provider: String,
    with_key: bool,
    key: String,
    own_server: bool,
    server: String,
    hostname: String,
    /// Filled in for a network that signs in by itself, so it isn't shown.
    unasked: bool,
}

#[derive(Default)]
pub(super) struct Mesh {
    packages: Option<Option<Packages>>,
    overview: Option<Option<Overview>>,
    loading: bool,
    epoch: u64,
    /// A package change being reviewed: provider and change.
    job: Option<(String, Change)>,
    plan: Option<Planned>,
    running: bool,
    form: Option<Form>,
    /// The provider with a request in flight.
    working: Option<String>,
    /// A browser sign-in waiting: provider and page.
    browser: Option<(String, String)>,
    outcome: Option<(String, Result<String, String>)>,
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum MeshMessage {
    Read(u64, Option<Packages>, Option<Overview>),
    Change(String, Change),
    Planned(Result<Planned, String>),
    Confirm,
    Cancel,
    Changed(Result<(), String>),
    Prepared(String, Result<(), String>),
    Open(String),
    FormWithKey(bool),
    FormKey(String),
    FormOwnServer(bool),
    FormServer(String),
    FormHostname(String),
    FormCancel,
    Connect,
    Reconnect(String),
    Connected(String, Result<Connected, String>),
    Act(String, Action),
    Acted(String, Action, Result<(), String>),
    Refresh,
    PhoneLink(bool),
    PhoneLinkSet(Result<(), String>),
    OpenPage(String),
    Copy(String),
}

fn wrap(message: MeshMessage) -> Parent {
    Parent::System(Message::Mesh(message))
}

fn size(bytes: u64) -> String {
    enzimos_shell::hardware_drivers::size_text(bytes)
}

impl SettingsApp {
    pub(super) fn mesh_read(&mut self, force: bool) -> Task<Parent> {
        let state = &mut self.system.mesh;
        if self.system.backend.demo {
            if state.overview.is_some() {
                return Task::none();
            }
            let (packages, overview) = mesh::demo();
            state.packages = Some(Some(packages));
            state.overview = Some(Some(overview));
            // Screenshots open a state directly: `install:ID`, `remove:ID`, `form:ID`,
            // `key-form:ID` or `browser:ID`.
            let action = std::env::var("ENZUI_DEMO_MESH_ACTION").unwrap_or_default();
            let Some((action, id)) = action.split_once(':') else {
                return Task::none();
            };
            let id = id.to_owned();
            return match action {
                "install" => Task::done(wrap(MeshMessage::Change(id, Change::Install))),
                "remove" => Task::done(wrap(MeshMessage::Change(id, Change::Remove))),
                "form" => Task::done(wrap(MeshMessage::Open(id))),
                "key-form" => Task::done(wrap(MeshMessage::Open(id)))
                    .chain(Task::done(wrap(MeshMessage::FormWithKey(true))))
                    .chain(Task::done(wrap(MeshMessage::FormOwnServer(true))))
                    .chain(Task::done(wrap(MeshMessage::FormServer(
                        "https://headscale.example.org".into(),
                    )))),
                "browser" => {
                    state.browser = Some((id, "https://login.example.org/a/demo".into()));
                    Task::none()
                }
                _ => Task::none(),
            };
        }
        if state.loading || state.running || !(force || state.overview.is_none()) {
            return Task::none();
        }
        let Some(epoch) = state.epoch.checked_add(1) else {
            return Task::none();
        };
        state.epoch = epoch;
        state.loading = true;
        Task::perform(
            async { tokio::join!(mesh::packages(), mesh::read()) },
            move |(packages, overview)| wrap(MeshMessage::Read(epoch, packages, overview)),
        )
    }

    /// While a browser sign-in waits, check every few seconds whether it finished.
    pub(super) fn mesh_subscription(&self) -> iced::Subscription<Parent> {
        if self.system.mesh.browser.is_some() {
            iced::time::every(std::time::Duration::from_secs(3)).map(|_| wrap(MeshMessage::Refresh))
        } else {
            iced::Subscription::none()
        }
    }

    fn mesh_outcome(&mut self, provider: &str, result: Result<String, String>) {
        self.system.mesh.outcome = Some((mesh::title(provider).to_owned(), result));
    }

    pub(super) fn mesh_message(&mut self, message: MeshMessage) -> Task<Parent> {
        let demo = self.system.backend.demo;
        let writes = self.system_writes();
        let changes = !matches!(
            message,
            MeshMessage::Read(..)
                | MeshMessage::Planned(_)
                | MeshMessage::Changed(_)
                | MeshMessage::Prepared(..)
                | MeshMessage::Connected(..)
                | MeshMessage::Acted(..)
                | MeshMessage::PhoneLinkSet(_)
                | MeshMessage::Cancel
                | MeshMessage::Refresh
                | MeshMessage::FormCancel
                | MeshMessage::Copy(_)
                | MeshMessage::OpenPage(_)
                | MeshMessage::FormWithKey(_)
                | MeshMessage::FormKey(_)
                | MeshMessage::FormOwnServer(_)
                | MeshMessage::FormServer(_)
                | MeshMessage::FormHostname(_)
        );
        if changes && !writes {
            self.error = Some(tr("shell-system-changes-are-off-in-this-preview").into());
            return Task::none();
        }
        let state = &mut self.system.mesh;
        match message {
            MeshMessage::Read(epoch, packages, overview) => {
                if epoch == state.epoch {
                    state.loading = false;
                    state.packages = Some(packages);
                    if let Some(overview) = &overview
                        && let Some((provider, _)) = &state.browser
                        && overview
                            .providers
                            .iter()
                            .any(|n| &n.id == provider && n.connected())
                    {
                        state.browser = None;
                    }
                    state.overview = Some(overview);
                }
                Task::none()
            }
            MeshMessage::Change(provider, change) => {
                if state.job.is_some() || state.working.is_some() || self.closing {
                    return Task::none();
                }
                state.outcome = None;
                state.form = None;
                state.job = Some((provider.clone(), change));
                if demo {
                    state.plan = Some(Planned::demo(serde_json::json!({
                        "ai_component_review": {"packages": [{"name": provider, "version": "1.104.5-1"}],
                            "removals": [{"name": provider, "version": "1.104.5-1"}]}
                    })));
                    return Task::none();
                }
                let signed_in = state
                    .overview
                    .as_ref()
                    .and_then(Option::as_ref)
                    .is_some_and(|o| o.providers.iter().any(|n| n.id == provider && n.installed));
                if change == Change::Remove && signed_in {
                    // Sign out and stop the daemon first, so no node key outlives the package.
                    state.working = Some(provider.clone());
                    let id = provider.clone();
                    return Task::perform(
                        mesh::act(provider, Action::PrepareRemoval),
                        move |result| wrap(MeshMessage::Prepared(id, result)),
                    );
                }
                Task::perform(mesh::plan(provider, change), |result| {
                    wrap(MeshMessage::Planned(result))
                })
            }
            MeshMessage::Prepared(provider, result) => {
                state.working = None;
                match result {
                    Ok(()) => {
                        // The provider is signed out now; show that while the removal is reviewed.
                        let refresh = self.mesh_read(true);
                        Task::batch([
                            Task::perform(mesh::plan(provider, Change::Remove), |result| {
                                wrap(MeshMessage::Planned(result))
                            }),
                            refresh,
                        ])
                    }
                    Err(error) => {
                        state.job = None;
                        self.mesh_outcome(&provider, Err(error));
                        self.mesh_read(true)
                    }
                }
            }
            MeshMessage::Planned(result) => {
                match result {
                    Ok(plan) => state.plan = Some(plan),
                    Err(error) => {
                        let provider = state.job.take().map(|(p, _)| p).unwrap_or_default();
                        self.mesh_outcome(&provider, Err(error));
                    }
                }
                Task::none()
            }
            MeshMessage::Cancel => {
                state.plan = None;
                state.job = None;
                Task::none()
            }
            MeshMessage::Confirm => {
                let (Some((_, change)), Some(plan)) = (state.job.clone(), state.plan.take()) else {
                    return Task::none();
                };
                state.running = true;
                if demo {
                    return Task::done(wrap(MeshMessage::Changed(Ok(()))));
                }
                Task::perform(mesh::change(plan, change), |result| {
                    wrap(MeshMessage::Changed(result))
                })
            }
            MeshMessage::Changed(result) => {
                state.running = false;
                let (provider, change) =
                    state.job.take().unwrap_or((String::new(), Change::Install));
                let done = match change {
                    Change::Install => {
                        tr!("shell-mesh-installed", "name" => mesh::title(&provider))
                    }
                    Change::Remove => tr!("shell-mesh-removed", "name" => mesh::title(&provider)),
                };
                if demo && result.is_ok() {
                    if let Some(Some(overview)) = state.overview.as_mut()
                        && let Some(network) =
                            overview.providers.iter_mut().find(|n| n.id == provider)
                    {
                        *network = Network {
                            id: provider.clone(),
                            installed: change == Change::Install,
                            state: "needs-login".into(),
                            ..Network::default()
                        };
                    }
                    if let Some(Some(packages)) = state.packages.as_mut()
                        && let Some(package) =
                            packages.providers.iter_mut().find(|p| p.id == provider)
                    {
                        package.version = (change == Change::Install).then(|| "1.0.0-1".into());
                    }
                }
                self.mesh_outcome(&provider, result.map(|()| done));
                if demo {
                    Task::none()
                } else {
                    self.mesh_read(true)
                }
            }
            MeshMessage::Open(provider) => {
                state.outcome = None;
                state.form = Some(Form {
                    provider,
                    ..Form::default()
                });
                Task::none()
            }
            MeshMessage::FormWithKey(on) => {
                if let Some(form) = state.form.as_mut() {
                    form.with_key = on;
                }
                Task::none()
            }
            MeshMessage::FormKey(text) => {
                if let Some(form) = state.form.as_mut() {
                    form.key = text;
                }
                Task::none()
            }
            MeshMessage::FormOwnServer(on) => {
                if let Some(form) = state.form.as_mut() {
                    form.own_server = on;
                }
                Task::none()
            }
            MeshMessage::FormServer(text) => {
                if let Some(form) = state.form.as_mut() {
                    form.server = text;
                }
                Task::none()
            }
            MeshMessage::FormHostname(text) => {
                if let Some(form) = state.form.as_mut() {
                    form.hostname = text;
                }
                Task::none()
            }
            MeshMessage::FormCancel => {
                state.form = None;
                Task::none()
            }
            MeshMessage::Reconnect(provider) => {
                state.form = Some(Form {
                    provider,
                    unasked: true,
                    ..Form::default()
                });
                Task::done(wrap(MeshMessage::Connect))
            }
            MeshMessage::Connect => {
                let Some(form) = state.form.as_ref() else {
                    return Task::none();
                };
                if state.working.is_some() {
                    return Task::none();
                }
                let sign = Sign {
                    provider: form.provider.clone(),
                    key: form.with_key.then(|| form.key.clone()),
                    server: form.own_server.then(|| form.server.clone()),
                    hostname: Some(form.hostname.clone()),
                };
                let provider = form.provider.clone();
                state.working = Some(provider.clone());
                state.outcome = None;
                if demo {
                    let result = if sign.key.is_some() {
                        Ok(Connected::Done)
                    } else {
                        Ok(Connected::Browser(
                            "https://login.example.org/a/demo".into(),
                        ))
                    };
                    return Task::done(wrap(MeshMessage::Connected(provider, result)));
                }
                Task::perform(mesh::connect(sign), move |result| {
                    wrap(MeshMessage::Connected(provider, result))
                })
            }
            MeshMessage::Connected(provider, result) => {
                state.working = None;
                match result {
                    Ok(Connected::Done) => {
                        state.form = None;
                        state.browser = None;
                        let text = tr!("shell-mesh-connected-to", "name" => mesh::title(&provider));
                        self.mesh_outcome(&provider, Ok(text));
                    }
                    Ok(Connected::Browser(url)) => {
                        state.form = None;
                        state.browser = Some((provider, url.clone()));
                        return Task::done(wrap(MeshMessage::OpenPage(url)));
                    }
                    Err(error) => {
                        if let Some(form) = state.form.as_mut() {
                            form.unasked = false;
                        }
                        self.mesh_outcome(&provider, Err(error));
                    }
                }
                if demo {
                    Task::none()
                } else {
                    self.mesh_read(true)
                }
            }
            MeshMessage::Act(provider, action) => {
                if state.working.is_some() || state.job.is_some() {
                    return Task::none();
                }
                state.outcome = None;
                state.working = Some(provider.clone());
                if demo {
                    return Task::done(wrap(MeshMessage::Acted(provider, action, Ok(()))));
                }
                let id = provider.clone();
                Task::perform(mesh::act(provider, action), move |result| {
                    wrap(MeshMessage::Acted(id.clone(), action, result))
                })
            }
            MeshMessage::Acted(provider, action, result) => {
                state.working = None;
                if action == Action::Logout {
                    state.browser = None;
                }
                if let Err(error) = result {
                    self.mesh_outcome(&provider, Err(error));
                }
                if demo {
                    if let Some(Some(overview)) = self.system.mesh.overview.as_mut()
                        && let Some(network) =
                            overview.providers.iter_mut().find(|n| n.id == provider)
                    {
                        network.state = match action {
                            Action::Disconnect => "stopped",
                            _ => "needs-login",
                        }
                        .into();
                    }
                    return Task::none();
                }
                self.mesh_read(true)
            }
            MeshMessage::Refresh => self.mesh_read(true),
            MeshMessage::PhoneLink(on) => {
                if state.working.is_some() {
                    return Task::none();
                }
                if demo {
                    if let Some(Some(overview)) = state.overview.as_mut() {
                        overview.phone_link = on;
                    }
                    return Task::none();
                }
                state.working = Some(String::new());
                Task::perform(mesh::set_phone_link(on), |result| {
                    wrap(MeshMessage::PhoneLinkSet(result))
                })
            }
            MeshMessage::PhoneLinkSet(result) => {
                state.working = None;
                if let Err(error) = result {
                    state.outcome = Some((String::new(), Err(error)));
                }
                self.mesh_read(true)
            }
            MeshMessage::OpenPage(url) => {
                // Mesh1 returns plain http only for a private self-hosted server.
                if !(url.starts_with("https://") || url.starts_with("http://")) || demo {
                    return Task::none();
                }
                Task::perform(
                    async move {
                        let _ = tokio::process::Command::new("xdg-open")
                            .arg(url)
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status()
                            .await;
                    },
                    |()| Parent::Noop,
                )
            }
            MeshMessage::Copy(text) => iced::clipboard::write(text).discard(),
        }
    }

    /// Which approved remote access listeners a tunnel address serves.
    fn mesh_reachable(&self, network: &Network, phone_link: bool) -> Vec<&'static str> {
        let mut reachable = Vec::new();
        if let Some(overview) = self.system.remote.listeners() {
            let (ssh, sharing) = overview;
            if ssh.iter().any(|a| network.addresses.contains(a)) {
                reachable.push(tr("shell-mesh-reachable-ssh"));
            }
            if sharing.iter().any(|a| network.addresses.contains(a)) {
                reachable.push(tr("shell-mesh-reachable-sharing"));
            }
        }
        if phone_link {
            reachable.push(tr("shell-mesh-reachable-phone"));
        }
        reachable
    }

    pub(super) fn mesh_open_form(&self) -> Option<OpenForm> {
        let state = &self.system.mesh;
        let form = state.form.as_ref().filter(|form| !form.unasked)?;
        Some(OpenForm {
            name: format!("mesh/{}", form.provider),
            opener: format!("mesh-{}-open", form.provider),
            busy: state.working.is_some(),
            close: wrap(MeshMessage::FormCancel),
        })
    }

    fn mesh_form<'a>(
        &'a self,
        opener: Element<'a, Parent>,
        form: &'a Form,
        enabled: bool,
    ) -> Element<'a, Parent> {
        let id = |suffix: &str| format!("mesh-{}-{suffix}", form.provider);
        let netbird = form.provider == "netbird";
        let mut fields = column![];
        let method = row![
            enzui_widgets::radio_button::enz_radio_button(
                tr("shell-mesh-sign-in-browser"),
                true,
                Some(!form.with_key),
                |_| wrap(MeshMessage::FormWithKey(false)),
            )
            .id(id("browser").into())
            .enabled(enabled),
            enzui_widgets::radio_button::enz_radio_button(
                if netbird {
                    tr("shell-mesh-sign-in-setup-key")
                } else {
                    tr("shell-mesh-sign-in-auth-key")
                },
                true,
                Some(form.with_key),
                |_| wrap(MeshMessage::FormWithKey(true)),
            )
            .id(id("key").into())
            .enabled(enabled),
        ]
        .spacing(16)
        .wrap();
        fields = fields
            .push(self.caption(tr("shell-mesh-sign-in")))
            .push(method);
        if form.with_key {
            fields = fields.push(
                enz_text_field(
                    enzimos_shell::i18n::current().text(if netbird {
                        "shell-mesh-setup-key"
                    } else {
                        "shell-mesh-auth-key"
                    }),
                    if netbird {
                        "XXXXXXXX-XXXX-…"
                    } else {
                        "tskey-auth-…"
                    },
                    &form.key,
                    |t| wrap(MeshMessage::FormKey(t)),
                )
                .secure(true)
                .id(id("key-field").into())
                .enabled(enabled)
                .into_element(),
            );
        }
        fields = fields.push(
            enzui_widgets::checkbox::enz_checkbox(
                form.own_server,
                if netbird {
                    tr("shell-mesh-own-server-netbird")
                } else {
                    tr("shell-mesh-own-server-tailscale")
                },
                |on| wrap(MeshMessage::FormOwnServer(on)),
            )
            .id(id("own-server").into())
            .enabled(enabled)
            .into_element(),
        );
        if form.own_server {
            fields = fields.push(
                enz_text_field(
                    enzimos_shell::i18n::current().text("shell-mesh-server-address"),
                    "https://",
                    &form.server,
                    |t| wrap(MeshMessage::FormServer(t)),
                )
                .id(id("server").into())
                .enabled(enabled)
                .into_element(),
            );
        }
        fields = fields.push(
            enz_text_field(
                enzimos_shell::i18n::current().text("shell-mesh-device-name"),
                tr("shell-mesh-device-name-placeholder"),
                &form.hostname,
                |t| wrap(MeshMessage::FormHostname(t)),
            )
            .id(id("hostname").into())
            .enabled(enabled)
            .into_element(),
        );
        fields = fields.push(self.caption(mesh::privacy_notice(&form.provider)));
        let ready = (!form.with_key || form.key.trim().len() >= 8)
            && (!form.own_server || form.server.trim().starts_with("http"));
        RowForm::new(opener, fields)
            .buttons(
                enz_button(tr("shell-cancel"), wrap(MeshMessage::FormCancel))
                    .id(id("cancel").into())
                    .enabled(self.system.mesh.working.is_none()),
                enz_button(tr("shell-mesh-connect"), wrap(MeshMessage::Connect))
                    .id(id("connect").into())
                    .enabled(enabled && ready),
            )
            .view(self)
    }

    fn mesh_review<'a>(&'a self, provider: &str) -> Option<Element<'a, Parent>> {
        let state = &self.system.mesh;
        let (job, change) = state.job.as_ref()?;
        if job != provider || state.running {
            return None;
        }
        let Some(plan) = &state.plan else {
            return Some(
                crate::settings_app::settings_row(tr("shell-mesh-preparing").to_owned())
                    .icon("loader")
                    .enabled(false)
                    .into_element(),
            );
        };
        let details = mesh::package_details(plan, *change).unwrap_or_default();
        let (summary, note, confirm, kind) = match change {
            Change::Install => (
                tr!("shell-mesh-review-install", "packages" => details),
                tr("shell-mesh-review-install-note"),
                tr("shell-install"),
                ButtonKind::Accent,
            ),
            Change::Remove => (
                tr!("shell-mesh-review-remove", "packages" => details),
                tr("shell-mesh-review-remove-note"),
                tr("shell-remove"),
                ButtonKind::Destructive,
            ),
        };
        Some(
            crate::settings_app::settings_row(summary)
                .icon("package")
                .subtitle(note)
                .subtitle_wrap(true)
                .control(
                    row![
                        enz_button(tr("shell-cancel"), wrap(MeshMessage::Cancel))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("mesh-review-cancel".into()),
                        enz_button(confirm, wrap(MeshMessage::Confirm))
                            .kind(kind)
                            .size(ButtonSize::Sm)
                            .id("mesh-review-confirm".into())
                            .enabled(self.system_writes()),
                    ]
                    .spacing(8),
                )
                .into_element(),
        )
    }

    pub(super) fn mesh_card<'a>(&'a self) -> Element<'a, Parent> {
        let route = mesh::SETTINGS_ROUTE;
        let state = &self.system.mesh;
        let mut rows = column![].spacing(2);
        let small = |label: &str, msg: MeshMessage, id: String, kind: ButtonKind, enabled: bool| {
            enz_button(label.to_owned(), wrap(msg))
                .kind(kind)
                .size(ButtonSize::Sm)
                .id(id.into())
                .enabled(enabled)
                .into_element()
        };
        let idle = state.job.is_none()
            && state.working.is_none()
            && !state.running
            && self.controls_live()
            && self.system_writes();
        let packages = state.packages.clone().flatten();
        let overview = state.overview.clone().flatten();
        match (&state.overview, &overview) {
            (None, _) => rows = rows.push(self.loading_row()),
            (Some(None), _) if packages.is_none() => {
                rows = rows.push(self.info_row(
                    "network",
                    tr("shell-mesh-unavailable"),
                    tr("shell-mesh-unavailable-detail"),
                ));
            }
            _ => {
                let overview = overview.unwrap_or_default();
                for id in ["tailscale", "netbird"] {
                    let title = mesh::title(id);
                    let network = overview
                        .providers
                        .iter()
                        .find(|n| n.id == id)
                        .cloned()
                        .unwrap_or_else(|| Network {
                            id: id.into(),
                            ..Network::default()
                        });
                    let package = packages
                        .as_ref()
                        .and_then(|p| p.providers.iter().find(|p| p.id == id));
                    let installed =
                        network.installed || package.is_some_and(|p| p.version.is_some());
                    let working = state.working.as_deref() == Some(id)
                        || state.job.as_ref().is_some_and(|(p, _)| p == id) && state.running;
                    let mut controls = row![].spacing(8).align_y(iced::Alignment::Center);
                    let subtitle;
                    let mut icon = "network";
                    if !installed {
                        subtitle = match (packages.as_ref(), package.and_then(|p| p.download_bytes))
                        {
                            (Some(p), Some(bytes)) if p.available => {
                                tr!("shell-mesh-not-installed-size", "size" => size(bytes))
                            }
                            (Some(p), _) if p.available => {
                                tr("shell-mesh-not-installed").to_owned()
                            }
                            _ => tr!("shell-mesh-install-manually", "package" => id),
                        };
                        let reviewing = state.job.as_ref().is_some_and(|(p, _)| p == id);
                        if !reviewing
                            && packages
                                .as_ref()
                                .is_some_and(|p| p.available && !p.restart_first)
                        {
                            controls = controls.push(small(
                                tr("shell-install"),
                                MeshMessage::Change(id.into(), Change::Install),
                                format!("mesh-{id}-install"),
                                ButtonKind::Primary,
                                idle,
                            ));
                        }
                    } else if network.connected() {
                        icon = "circle-check";
                        let mut parts = Vec::new();
                        if let Some(name) =
                            network.dns_name.clone().or_else(|| network.name.clone())
                        {
                            parts.push(name);
                        }
                        if let Some(address) = network.addresses.first() {
                            parts.push(address.clone());
                        }
                        parts.push(tr!(
                            "shell-mesh-devices-online",
                            "online" => network.peers.online.to_string(),
                            "total" => network.peers.total.to_string()
                        ));
                        subtitle = format!("{}\n{}", tr("shell-mesh-connected"), parts.join(" · "));
                        controls = controls.push(small(
                            tr("shell-disconnect"),
                            MeshMessage::Act(id.into(), Action::Disconnect),
                            format!("mesh-{id}-disconnect"),
                            ButtonKind::Secondary,
                            idle,
                        ));
                    } else if network.expired() {
                        icon = "triangle-alert";
                        subtitle = tr("shell-mesh-expired").to_owned();
                        controls = controls.push(small(
                            tr("shell-mesh-sign-in-again"),
                            MeshMessage::Open(id.into()),
                            format!("mesh-{id}-open"),
                            ButtonKind::Primary,
                            idle && state.form.as_ref().is_none_or(|f| f.provider != id),
                        ));
                    } else if network.state == "stopped" {
                        subtitle = tr("shell-mesh-disconnected").to_owned();
                        controls = controls.push(small(
                            tr("shell-mesh-connect"),
                            MeshMessage::Reconnect(id.into()),
                            format!("mesh-{id}-reconnect"),
                            ButtonKind::Primary,
                            idle,
                        ));
                    } else {
                        subtitle = tr("shell-mesh-not-connected").to_owned();
                        controls = controls.push(small(
                            tr("shell-mesh-sign-in-ellipsis"),
                            MeshMessage::Open(id.into()),
                            format!("mesh-{id}-open"),
                            ButtonKind::Primary,
                            idle && state.browser.is_none()
                                && state.form.as_ref().is_none_or(|f| f.provider != id),
                        ));
                    }
                    let removable = installed && packages.as_ref().is_some_and(|p| p.available);
                    let detailed = network.signed_in() || network.expired();
                    if removable && !detailed {
                        controls = controls.push(small(
                            tr("shell-remove"),
                            MeshMessage::Change(id.into(), Change::Remove),
                            format!("mesh-{id}-remove"),
                            ButtonKind::Secondary,
                            idle,
                        ));
                    }
                    let subtitle = if working {
                        tr("shell-mesh-working").to_owned()
                    } else {
                        subtitle
                    };
                    let row = crate::settings_app::settings_row(title)
                        .icon(icon)
                        .subtitle(subtitle)
                        .subtitle_wrap(true)
                        .control(Element::from(controls))
                        .into_element();
                    let form = state
                        .form
                        .as_ref()
                        .filter(|form| form.provider == id && !form.unasked);
                    rows = rows.push(match form {
                        Some(form) => self.mesh_form(row, form, idle || state.working.is_none()),
                        None => row,
                    });
                    if let Some((provider, url)) = &state.browser
                        && provider == id
                        && !network.connected()
                    {
                        rows = rows.push(
                            crate::settings_app::settings_row(tr("shell-mesh-finish-in-browser"))
                                .icon("external-link")
                                .subtitle(tr("shell-mesh-finish-in-browser-detail"))
                                .subtitle_wrap(true)
                                .control(Element::from(
                                    row![
                                        small(
                                            tr("shell-mesh-open-again"),
                                            MeshMessage::OpenPage(url.clone()),
                                            format!("mesh-{id}-open-page"),
                                            ButtonKind::Secondary,
                                            true,
                                        ),
                                        small(
                                            tr("shell-mesh-copy-link"),
                                            MeshMessage::Copy(url.clone()),
                                            format!("mesh-{id}-copy-page"),
                                            ButtonKind::Secondary,
                                            true,
                                        ),
                                    ]
                                    .spacing(8),
                                ))
                                .into_element(),
                        );
                    }
                    if detailed {
                        let server = if network.custom_server {
                            network.server.clone().unwrap_or_default()
                        } else {
                            title.to_owned()
                        };
                        rows = rows.push(inset(self.detail_row(tr("shell-mesh-server"), server)));
                        if let Some(expiry) = &network.expiry {
                            rows = rows.push(inset(self.detail_row(
                                if network.expired() {
                                    tr("shell-mesh-key-expired")
                                } else {
                                    tr("shell-mesh-key-expires")
                                },
                                expiry.get(..10).unwrap_or(expiry).to_owned(),
                            )));
                        }
                        if network.connected() {
                            let reachable = self.mesh_reachable(&network, overview.phone_link);
                            rows = rows.push(inset(self.detail_row(
                                tr("shell-mesh-reachable"),
                                if reachable.is_empty() {
                                    tr("shell-mesh-reachable-nothing").to_owned()
                                } else {
                                    reachable.join(" · ")
                                },
                            )));
                        }
                        let mut footer =
                            row![iced::widget::Space::new().width(iced::Length::Fill)].spacing(8);
                        if network.signed_in() && !network.expired() {
                            footer = footer.push(small(
                                tr("shell-mesh-sign-out"),
                                MeshMessage::Act(id.into(), Action::Logout),
                                format!("mesh-{id}-sign-out"),
                                ButtonKind::Secondary,
                                idle,
                            ));
                        }
                        if removable {
                            footer = footer.push(small(
                                tr("shell-remove"),
                                MeshMessage::Change(id.into(), Change::Remove),
                                format!("mesh-{id}-remove"),
                                ButtonKind::Secondary,
                                idle,
                            ));
                        }
                        rows = rows.push(Element::from(container(footer).padding([4, 12])));
                    }
                    if let Some(review) = self.mesh_review(id) {
                        rows = rows.push(inset(review));
                    }
                }
                if overview.providers.iter().any(|n| n.installed) {
                    rows = rows.push(
                        crate::settings_app::settings_row(tr("shell-mesh-phone-link"))
                            .subtitle(tr("shell-mesh-phone-link-detail"))
                            .subtitle_wrap(true)
                            .icon("smartphone")
                            .id_prefix("control-mesh-phone-link")
                            .switch(overview.phone_link, |on| wrap(MeshMessage::PhoneLink(on)))
                            .enabled(idle && overview.providers.iter().any(Network::connected))
                            .into_element(),
                    );
                }
            }
        }
        let mut card = column![].spacing(8);
        if let Some((name, outcome)) = &state.outcome {
            let (tone, text) = match outcome {
                Ok(text) => (BannerTone::Success, text.clone()),
                Err(error) if name.is_empty() => (BannerTone::Danger, error.clone()),
                Err(error) => (BannerTone::Danger, format!("{name}: {error}")),
            };
            card = card.push(enz_banner(text).tone(tone).into_element());
        }
        card = card.push(self.mark_setting(route, rows));
        self.section_card_for(route, card)
            .title(tr("shell-mesh-title"))
            .description(tr("shell-mesh-description"))
            .into_element()
    }
}

/// Lines a row up with the provider name above it rather than its icon.
fn inset(element: Element<'_, Parent>) -> Element<'_, Parent> {
    container(element)
        .padding(iced::Padding::ZERO.left(32.0))
        .into()
}
