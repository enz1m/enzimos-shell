use super::*;
use enzimos_shell::server_link::{self, Failure, Nearby, Server, Started};
use enzimos_shell::system_settings::backup_remote::RemoteShare;
use enzui_core::form::SecretText;
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    secure_field::enz_secure_field,
    text_field::enz_text_field,
};
use iced::widget::{column, row};

/// How often the page reads the paired servers while it is open.
const REFRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Servers {
    servers: Option<Result<Vec<Server>, String>>,
    reading: bool,
    last: Option<Instant>,
    nearby: Option<Vec<Nearby>>,
    searching: bool,
    pairing: Option<Pairing>,
    /// Pairings opened so far, which numbers each one.
    pairings: u64,
    forgetting: Option<String>,
    /// Where System1 copies backups to.
    destination: Option<RemoteShare>,
    busy: bool,
    error: Option<String>,
    /// Why backups did not move to a server, and where they still go.
    not_switched: Option<String>,
}

impl Servers {
    /// A device number alone does not identify a pairing across servers.
    fn elsewhere(&self, id: &str, device: &str) -> Option<String> {
        let place = self
            .destination
            .as_ref()
            .filter(|d| !d.is_device(device) || d.server_id != id)?;
        if !place.to_server() {
            return Some(format!("{}/{}", place.server, place.share));
        }
        let paired = self.servers.iter().flatten().flatten();
        Some(
            paired
                .into_iter()
                .find(|s| place.is_device(&s.device_id) && place.server_id == s.id)
                .map_or_else(|| place.host.clone(), |s| s.name.clone()),
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    SignIn,
    SigningIn,
    Code,
    Pairing,
}

#[derive(Default)]
struct Pairing {
    /// Tells its answers from those of a pairing cancelled earlier.
    serial: u64,
    /// What the person picked or typed: a name, `host` or `host:port`.
    address: String,
    /// Shown in titles: the server's announced name, or the address.
    name: String,
    typed_address: bool,
    account: String,
    password: Option<SecretText>,
    reveal: bool,
    second_factor: Option<String>,
    started: Option<Started>,
    code: String,
    features: Vec<&'static str>,
    stage: Stage,
    error: Option<String>,
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum ServersMessage {
    Read(Box<Result<Paired, Failure>>),
    /// Read again shortly after a change, once Server Link has reconnected.
    ReadSoon,
    Search,
    Found(Result<Vec<Nearby>, Failure>),
    Pair(String, String),
    PairByAddress,
    Address(String),
    Account(String),
    Password(SecretText),
    Reveal,
    SecondFactor(String),
    SignIn,
    SignedIn(u64, Result<Started, Failure>),
    Code(String),
    Feature(&'static str, bool),
    Finish,
    Finished(u64, Result<String, Failure>),
    Cancel,
    SetFeature(String, &'static str, bool),
    FeaturesSet(Result<(), Failure>),
    /// Back up to the server in place of the other destination, as answered.
    SwitchBackups(String),
    /// Turning backups on or off ended; `true` after a switch.
    BackupsSet(bool, Result<(), String>),
    Forget(String),
    ConfirmForget,
    CancelForget,
    Forgotten(Result<(), String>),
    OpenDashboard(String),
    Opened(Result<(), Failure>),
}

/// The paired servers and where System1 copies backups to.
type Paired = (Vec<Server>, Option<RemoteShare>);

/// The paired servers. Backups count as on only while System1 backs up to the
/// server.
async fn read_servers(backend: SystemSettings) -> Result<Paired, Failure> {
    let mut servers = server_link::list().await?;
    let destination = backend.backup_remote().await;
    for server in &mut servers {
        server.backs_up = server_link::has(&server.features, "backups")
            && destination
                .as_ref()
                .is_some_and(|d| d.is_device(&server.device_id) && d.server_id == server.id);
    }
    Ok((servers, destination))
}

/// Undo only a feature change made by this request if setup fails.
async fn set_backups(
    backend: SystemSettings,
    id: String,
    on: bool,
    replace: Option<String>,
) -> Result<(), String> {
    let servers = server_link::list().await.map_err(|e| e.message())?;
    let Some(server) = servers.into_iter().find(|s| s.id == id) else {
        return Ok(());
    };
    let was_enabled = server_link::has(&server.features, "backups");
    let mut features = server.features;
    features.retain(|f| f != "backups");
    if !on {
        remove_destination(&backend, &id, &server.device_id).await?;
        return server_link::set_features(id, features)
            .await
            .map_err(|e| e.message());
    }
    let setup = async {
        let status = match backend.enzimos().await {
            Some(client) => client.slow_query("backups").await.ok(),
            None => None,
        };
        if !status.is_some_and(|s| s["local_configured"] == true) {
            return Err(tr("shell-servers-backups-need-drive").to_owned());
        }
        let mut wanted = features.clone();
        wanted.push("backups".to_owned());
        server_link::set_features(id.clone(), wanted)
            .await
            .map_err(|e| e.message())?;
        let (share, identity) = server_link::system_backup_destination(id.clone())
            .await
            .map_err(|e| e.message())?;
        let failed = |code| enzimos_shell::system_settings::backup_remote::error_message(code);
        backend
            .remote_server_setup(share, identity, replace.is_some())
            .await
            .map_err(|reason| {
                let name = server.name.as_str();
                if reason == failed("remote-share-unreachable") {
                    enzimos_shell::tr!("shell-servers-backups-unreachable", "server" => name)
                } else if reason == failed("remote-share-unavailable") {
                    enzimos_shell::tr!("shell-servers-backups-unavailable", "server" => name)
                } else {
                    reason
                }
            })
    };
    let Err(reason) = setup.await else {
        return Ok(());
    };
    if !was_enabled {
        let _ = server_link::set_features(id.clone(), features).await;
    }
    if let Some(place) = replace
        && backend
            .backup_remote()
            .await
            .is_some_and(|d| !d.is_device(&server.device_id) || d.server_id != id)
    {
        let kept = enzimos_shell::tr!("shell-servers-backups-kept", "place" => place.as_str());
        return Err(format!("{reason} {kept}"));
    }
    Err(reason)
}

/// Leave an unverified destination in place until the pairing matches.
async fn remove_destination(
    backend: &SystemSettings,
    id: &str,
    device: &str,
) -> Result<(), String> {
    if backend
        .backup_remote()
        .await
        .is_some_and(|d| d.is_device(device) && d.server_id == id)
    {
        backend.remote_share_remove().await?;
    }
    Ok(())
}

/// Forgets the server, then stops system backups to it: its certificate no
/// longer works.
async fn forget_server(backend: SystemSettings, id: String, device: String) -> Result<(), String> {
    server_link::forget(id.clone())
        .await
        .map_err(|e| e.message())?;
    remove_destination(&backend, &id, &device).await
}

fn message(message: ServersMessage) -> Parent {
    Parent::System(Message::Servers(message))
}

/// A feature's row: its icon and title, with `subtitle` under it.
fn feature_row<'a>(
    feature: &'static str,
    subtitle: String,
) -> enzui_widgets::preferences_row::EnzPreferencesRow<'a, Parent> {
    let (icon, title) = match feature {
        "backups" => ("history", "shell-servers-feature-backups"),
        "files" => ("folder", "shell-servers-feature-files"),
        "ai" => ("sparkles", "shell-servers-feature-ai"),
        _ => ("bell", "shell-servers-feature-notifications"),
    };
    crate::settings_app::settings_row(tr(title))
        .icon(icon)
        .subtitle(subtitle)
}

/// Asks before backups go to `server` in place of `place`. Enter cancels.
fn ask_switch(server: &Server, place: &str) -> Parent {
    let name = server.name.as_str();
    crate::settings_app::removal::ask_change(
        enzimos_shell::tr!("shell-servers-backups-switch-title", "server" => name),
        enzimos_shell::tr!("shell-servers-backups-switch-detail", "server" => name, "place" => place),
        tr("shell-servers-backups-switch-confirm"),
        "control-servers/backups",
        message(ServersMessage::SwitchBackups(server.id.clone())),
    )
}

fn feature_detail(feature: &str) -> String {
    tr(match feature {
        "backups" => "shell-servers-feature-backups-detail",
        "files" => "shell-servers-feature-files-detail",
        "ai" => "shell-servers-feature-ai-detail",
        _ => "shell-servers-feature-notifications-detail",
    })
    .to_owned()
}

/// A newly paired server connects within a second or two.
fn read_soon() -> Task<Parent> {
    Task::perform(tokio::time::sleep(Duration::from_secs(2)), |()| {
        message(ServersMessage::ReadSoon)
    })
}

impl SettingsApp {
    pub(in crate::settings_app) fn servers_leave(&mut self) {
        let state = &mut self.system.servers;
        state.forgetting = None;
        state.not_switched = None;
        if let Some(pairing) = state.pairing.take()
            && let Some(started) = pairing.started
        {
            tokio::spawn(server_link::cancel_pairing(started.pairing_id));
        }
    }

    pub(super) fn servers_read(&mut self, force: bool) -> Task<Parent> {
        let state = &mut self.system.servers;
        if state.reading || (!force && state.last.is_some_and(|last| last.elapsed() < REFRESH)) {
            return Task::none();
        }
        state.reading = true;
        let backend = self.system_backend();
        let state = &mut self.system.servers;
        let read = Task::perform(read_servers(backend), |r| {
            message(ServersMessage::Read(Box::new(r)))
        });
        if state.nearby.is_none() && !state.searching {
            state.searching = true;
            return Task::batch([
                read,
                Task::perform(server_link::discover(), |r| {
                    message(ServersMessage::Found(r))
                }),
            ]);
        }
        read
    }

    fn servers_set_backups(
        &mut self,
        id: String,
        on: bool,
        replace: Option<String>,
    ) -> Task<Parent> {
        let backend = self.system_backend();
        let switch = replace.is_some();
        self.system.servers.busy = true;
        self.system.servers.not_switched = None;
        Task::perform(set_backups(backend, id, on, replace), move |r| {
            message(ServersMessage::BackupsSet(switch, r))
        })
    }

    pub(super) fn servers_message(&mut self, event: ServersMessage) -> Task<Parent> {
        use ServersMessage as M;
        let state = &mut self.system.servers;
        match event {
            M::Read(result) => {
                state.reading = false;
                state.last = Some(Instant::now());
                state.servers = Some(match *result {
                    Ok((servers, destination)) => {
                        state.destination = destination;
                        Ok(servers)
                    }
                    Err(e) => Err(e.message()),
                });
            }
            M::ReadSoon => return self.servers_read(true),
            M::Search => {
                if !state.searching {
                    state.searching = true;
                    return Task::perform(server_link::discover(), |r| {
                        message(ServersMessage::Found(r))
                    });
                }
            }
            M::Found(result) => {
                state.searching = false;
                match result {
                    Ok(found) => state.nearby = Some(found),
                    Err(e) => {
                        state.nearby = Some(Vec::new());
                        state.error = Some(e.message());
                    }
                }
            }
            M::Pair(address, name) => {
                state.error = None;
                state.pairings += 1;
                state.pairing = Some(Pairing {
                    serial: state.pairings,
                    address,
                    name,
                    features: server_link::FEATURES.to_vec(),
                    ..Pairing::default()
                });
            }
            M::PairByAddress => {
                state.error = None;
                state.pairings += 1;
                state.pairing = Some(Pairing {
                    serial: state.pairings,
                    typed_address: true,
                    features: server_link::FEATURES.to_vec(),
                    ..Pairing::default()
                });
            }
            M::Address(text) => {
                if let Some(p) = &mut state.pairing {
                    p.name.clone_from(&text);
                    p.address = text;
                }
            }
            M::Account(text) => {
                if let Some(p) = &mut state.pairing {
                    p.account = text;
                }
            }
            M::Password(text) => {
                if let Some(p) = &mut state.pairing {
                    p.password = Some(text);
                }
            }
            M::Reveal => {
                if let Some(p) = &mut state.pairing {
                    p.reveal = !p.reveal;
                }
            }
            M::SecondFactor(text) => {
                if let Some(p) = &mut state.pairing {
                    p.second_factor = Some(text);
                }
            }
            M::SignIn => {
                if let Some(p) = &mut state.pairing
                    && p.stage == Stage::SignIn
                {
                    p.stage = Stage::SigningIn;
                    p.error = None;
                    let serial = p.serial;
                    let password = p
                        .password
                        .as_ref()
                        .map_or_else(String::new, |s| s.expose_secret().to_owned());
                    return Task::perform(
                        server_link::start_pairing(
                            p.address.trim().to_owned(),
                            p.account.trim().to_ascii_lowercase(),
                            password,
                            p.second_factor.clone().unwrap_or_default(),
                            server_link::device_name(),
                        ),
                        move |r| message(ServersMessage::SignedIn(serial, r)),
                    );
                }
            }
            M::SignedIn(serial, result) => {
                let current = state.pairing.as_mut().filter(|p| p.serial == serial);
                if let Some(p) = current {
                    match result {
                        Ok(started) => {
                            p.password = None;
                            if !started.server.is_empty() {
                                p.name.clone_from(&started.server);
                            }
                            p.started = Some(started);
                            p.stage = Stage::Code;
                        }
                        Err(Failure::SecondFactorRequired) => {
                            p.stage = Stage::SignIn;
                            p.second_factor.get_or_insert_with(String::new);
                            p.error = Some(Failure::SecondFactorRequired.message());
                        }
                        Err(e) => {
                            p.stage = Stage::SignIn;
                            p.error = Some(e.message());
                        }
                    }
                } else if let Ok(started) = result {
                    // It was cancelled while signing in.
                    tokio::spawn(server_link::cancel_pairing(started.pairing_id));
                }
            }
            M::Code(text) => {
                if let Some(p) = &mut state.pairing {
                    p.code = text.chars().filter(|c| !c.is_control()).take(9).collect();
                }
            }
            M::Feature(feature, on) => {
                if let Some(p) = &mut state.pairing {
                    p.features.retain(|f| *f != feature);
                    if on {
                        p.features.push(feature);
                    }
                }
            }
            M::Finish => {
                if let Some(p) = &mut state.pairing
                    && p.stage == Stage::Code
                    && let Some(started) = &p.started
                {
                    p.stage = Stage::Pairing;
                    p.error = None;
                    let serial = p.serial;
                    // Backups are turned on once this computer is paired.
                    let features = p
                        .features
                        .iter()
                        .filter(|f| **f != "backups")
                        .map(|f| (*f).to_owned())
                        .collect();
                    return Task::perform(
                        server_link::finish_pairing(
                            started.pairing_id.clone(),
                            p.code.clone(),
                            features,
                        ),
                        move |r| message(ServersMessage::Finished(serial, r)),
                    );
                }
            }
            M::Finished(serial, result) => {
                let current = state.pairing.as_mut().filter(|p| p.serial == serial);
                match (result, current) {
                    (Ok(id), current) => {
                        let backups = state.destination.is_none()
                            && current.is_some_and(|p| p.features.contains(&"backups"));
                        state.pairing.take_if(|p| p.serial == serial);
                        state.nearby = None;
                        let read = Task::batch([self.servers_read(true), read_soon()]);
                        if backups {
                            return Task::batch([read, self.servers_set_backups(id, true, None)]);
                        }
                        return read;
                    }
                    // The server allows one try per code: start again.
                    (Err(e), Some(p)) => {
                        p.stage = Stage::SignIn;
                        p.started = None;
                        p.code.clear();
                        p.error = Some(e.message());
                    }
                    (Err(_), None) => {}
                }
            }
            M::Cancel => self.servers_leave(),
            M::SetFeature(id, "backups", on) => return self.servers_set_backups(id, on, None),
            M::SwitchBackups(id) => {
                let servers = state.servers.iter().flatten().flatten();
                let device = servers
                    .into_iter()
                    .find(|s| s.id == id)
                    .map_or("", |s| s.device_id.as_str());
                let place = state.elsewhere(&id, device);
                return self.servers_set_backups(id, true, place);
            }
            M::SetFeature(id, feature, on) => {
                let Some(Ok(servers)) = &state.servers else {
                    return Task::none();
                };
                let Some(server) = servers.iter().find(|s| s.id == id) else {
                    return Task::none();
                };
                let mut features: Vec<String> = server
                    .features
                    .iter()
                    .filter(|f| f.as_str() != feature)
                    .cloned()
                    .collect();
                if on {
                    features.push(feature.to_owned());
                }
                state.busy = true;
                return Task::perform(server_link::set_features(id, features), |r| {
                    message(ServersMessage::FeaturesSet(r))
                });
            }
            M::FeaturesSet(result) => {
                state.busy = false;
                state.error = result.err().map(|e| e.message());
                return Task::batch([self.servers_read(true), read_soon()]);
            }
            M::BackupsSet(switch, result) => {
                state.busy = false;
                state.error = None;
                if switch {
                    state.not_switched = result.err();
                } else {
                    state.error = result.err();
                }
                return Task::batch([self.servers_read(true), read_soon()]);
            }
            M::Forget(id) => state.forgetting = Some(id),
            M::CancelForget => state.forgetting = None,
            M::ConfirmForget => {
                if let Some(id) = state.forgetting.take() {
                    let device = state
                        .servers
                        .as_ref()
                        .and_then(|r| r.as_ref().ok())
                        .and_then(|servers| servers.iter().find(|s| s.id == id))
                        .map(|s| s.device_id.clone())
                        .unwrap_or_default();
                    state.busy = true;
                    let backend = self.system_backend();
                    return Task::perform(forget_server(backend, id, device), |r| {
                        message(ServersMessage::Forgotten(r))
                    });
                }
            }
            M::Forgotten(result) => {
                state.busy = false;
                state.error = result.err();
                state.nearby = None;
                return self.servers_read(true);
            }
            M::OpenDashboard(id) => {
                return Task::perform(server_link::open_dashboard(id), |r| {
                    message(ServersMessage::Opened(r))
                });
            }
            M::Opened(result) => state.error = result.err().map(|e| e.message()),
        }
        Task::none()
    }

    pub(super) fn servers_page<'a>(
        &'a self,
        mut body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let state = &self.system.servers;
        if let Some(error) = &state.error {
            body = body.push(self.info_row("triangle-alert", tr("shell-servers"), error.clone()));
        }
        if let Some(reason) = &state.not_switched {
            body = body.push(self.info_row(
                "triangle-alert",
                tr("shell-servers-backups-not-switched"),
                reason.clone(),
            ));
        }
        let paired: &[Server] = match &state.servers {
            Some(Ok(servers)) => servers,
            _ => &[],
        };
        for server in paired {
            body = body.push(
                self.section_card(self.servers_paired(server))
                    .into_element(),
            );
        }
        if let Some(Err(error)) = &state.servers {
            body =
                body.push(self.info_row("server", tr("shell-servers-unavailable"), error.clone()));
        }
        // Pairing replaces the list of servers to pair with.
        let pair = match &state.pairing {
            Some(pairing) => self.servers_pairing(pairing),
            None => self.servers_nearby(paired),
        };
        body.push(self.section_card(pair).into_element())
    }

    fn servers_button<'a>(
        &self,
        label: impl Into<String>,
        id: &str,
        event: ServersMessage,
        enabled: bool,
    ) -> Element<'a, Parent> {
        enz_button(label, message(event))
            .id(format!("servers-{id}").into())
            .kind(ButtonKind::Secondary)
            .size(ButtonSize::Sm)
            .enabled(enabled)
            .into_element()
    }

    fn servers_paired<'a>(&'a self, server: &'a Server) -> Element<'a, Parent> {
        let busy = self.system.servers.busy;
        let status = if server.removed {
            enzimos_shell::tr!("shell-servers-removed", "server" => server.name.as_str())
        } else if server.update.as_deref() == Some("computer") {
            enzimos_shell::tr!("shell-servers-update-computer", "server" => server.name.as_str())
        } else if server.update.as_deref() == Some("server") {
            enzimos_shell::tr!("shell-servers-update-server", "server" => server.name.as_str())
        } else if server.online {
            enzimos_shell::tr!("shell-servers-online", "account" => server.account.as_str())
        } else {
            enzimos_shell::tr!("shell-servers-offline", "account" => server.account.as_str())
        };
        let mut rows = column![].spacing(2);
        let forgetting = self.system.servers.forgetting.as_deref() == Some(server.id.as_str());
        let actions = if forgetting {
            row![
                self.servers_button(
                    tr("shell-cancel"),
                    "forget-cancel",
                    ServersMessage::CancelForget,
                    !busy
                ),
                enz_button(
                    tr("shell-servers-forget-confirm"),
                    message(ServersMessage::ConfirmForget)
                )
                .id("servers-forget-confirm".into())
                .kind(ButtonKind::Destructive)
                .size(ButtonSize::Sm)
                .enabled(!busy)
                .into_element(),
            ]
        } else {
            row![
                self.servers_button(
                    tr("shell-servers-open-dashboard"),
                    "open",
                    ServersMessage::OpenDashboard(server.id.clone()),
                    !server.removed,
                ),
                self.servers_button(
                    tr("shell-servers-forget"),
                    "forget",
                    ServersMessage::Forget(server.id.clone()),
                    !busy,
                ),
            ]
        }
        .spacing(6);
        rows = rows.push(
            crate::settings_app::settings_row(server.name.as_str())
                .icon("server")
                .subtitle(if forgetting {
                    enzimos_shell::tr!("shell-servers-forget-detail", "server" => server.name.as_str())
                } else {
                    status
                })
                .control(actions)
                .into_element(),
        );
        if server.removed {
            return rows.into();
        }
        let shares = server
            .shares
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let elsewhere = self.system.servers.elsewhere(&server.id, &server.device_id);
        let feature_row =
            |feature: &'static str, icon: &'static str, title: String, subtitle: String| {
                let on = if feature == "backups" {
                    server.backs_up
                } else {
                    server_link::has(&server.features, feature)
                };
                let id = server.id.clone();
                let switch = elsewhere
                    .as_ref()
                    .filter(|_| feature == "backups")
                    .map(|place| ask_switch(server, place));
                crate::settings_app::settings_row(title)
                    .icon(icon)
                    .subtitle(subtitle)
                    .id_prefix(format!("control-servers/{feature}"))
                    .switch(on, move |enabled| match &switch {
                        Some(ask) if enabled => ask.clone(),
                        _ => message(ServersMessage::SetFeature(id.clone(), feature, enabled)),
                    })
                    .enabled(!busy)
                    .into_element()
            };
        let name = server.name.as_str();
        rows = rows
            .push(feature_row(
                "backups",
                "history",
                enzimos_shell::tr!("shell-servers-feature-backups", "server" => name),
                if !server.backups_ready {
                    enzimos_shell::tr!("shell-servers-feature-backups-not-ready", "server" => name)
                } else if let Some(place) = &elsewhere {
                    enzimos_shell::tr!("shell-servers-backups-elsewhere", "place" => place.as_str())
                } else {
                    tr("shell-servers-feature-backups-detail").to_owned()
                },
            ))
            .push(feature_row(
                "files",
                "folder",
                tr("shell-servers-feature-files").to_owned(),
                if shares.is_empty() {
                    tr("shell-servers-feature-files-detail").to_owned()
                } else {
                    enzimos_shell::tr!("shell-servers-feature-files-shares", "shares" => shares)
                },
            ))
            .push(feature_row(
                "ai",
                "sparkles",
                enzimos_shell::tr!("shell-servers-feature-ai", "server" => name),
                if server.ai_models.is_empty() {
                    tr("shell-servers-feature-ai-detail").to_owned()
                } else {
                    enzimos_shell::tr!("shell-servers-feature-ai-models", "models" => server.ai_models.join(", "))
                },
            ))
            .push(feature_row(
                "notifications",
                "bell",
                tr("shell-servers-feature-notifications").to_owned(),
                enzimos_shell::tr!("shell-servers-feature-notifications-detail", "server" => name),
            ));
        rows.into()
    }

    fn servers_nearby<'a>(&'a self, paired: &[Server]) -> Element<'a, Parent> {
        let state = &self.system.servers;
        let mut rows = column![
            crate::settings_app::settings_row(tr("shell-servers-pair-title"))
                .icon("server")
                .subtitle(tr("shell-servers-pair-intro"))
                .control(self.servers_button(
                    if state.searching {
                        tr("shell-servers-searching")
                    } else {
                        tr("shell-servers-search")
                    },
                    "search",
                    ServersMessage::Search,
                    !state.searching,
                ))
                .into_element()
        ]
        .spacing(2);
        let unpaired: Vec<&Nearby> = state
            .nearby
            .iter()
            .flatten()
            .filter(|n| !n.paired && !paired.iter().any(|p| p.host.eq_ignore_ascii_case(&n.host)))
            .collect();
        for nearby in &unpaired {
            let address = if nearby.port == 443 || nearby.port == 0 {
                nearby.host.clone()
            } else {
                format!("{}:{}", nearby.host, nearby.port)
            };
            rows = rows.push(
                crate::settings_app::settings_row(nearby.name.as_str())
                    .icon("hard-drive")
                    .subtitle(enzimos_shell::tr!("shell-servers-nearby-detail", "host" => nearby.host.as_str()))
                    .control(self.servers_button(
                        tr("shell-servers-pair"),
                        "pair",
                        ServersMessage::Pair(address, nearby.name.clone()),
                        true,
                    ))
                    .into_element(),
            );
        }
        if unpaired.is_empty() && !state.searching && state.nearby.is_some() {
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-servers-none-found"))
                    .icon("search")
                    .subtitle(tr("shell-servers-none-found-detail"))
                    .into_element(),
            );
        }
        rows = rows.push(
            crate::settings_app::settings_row(tr("shell-servers-add-by-address"))
                .icon("plus")
                .subtitle(tr("shell-servers-add-by-address-detail"))
                .control(self.servers_button(
                    tr("shell-servers-add"),
                    "pair-address",
                    ServersMessage::PairByAddress,
                    true,
                ))
                .into_element(),
        );
        rows.into()
    }

    fn servers_pairing<'a>(&'a self, p: &'a Pairing) -> Element<'a, Parent> {
        // A typed address is not a name: the server's own name appears once
        // it is known.
        let known = !p.typed_address || p.started.is_some();
        let name = if known && !p.name.trim().is_empty() {
            p.name.clone()
        } else {
            tr("shell-servers-a-server").to_owned()
        };
        let error = p.error.as_ref().map(|error| {
            enz_banner(error.clone())
                .tone(BannerTone::Danger)
                .icon("triangle-alert")
                .into_element()
        });
        let cancel = self.servers_button(
            tr("shell-cancel"),
            "pair-cancel",
            ServersMessage::Cancel,
            true,
        );
        let accent = |label: &'static str, id: &str, event: ServersMessage, enabled: bool| {
            enz_button(tr(label), message(event))
                .id(format!("servers-{id}").into())
                .kind(ButtonKind::Accent)
                .size(ButtonSize::Sm)
                .enabled(enabled)
                .into_element()
        };
        // Text and fields are inset like the card's rows; the feature rows
        // are rows themselves.
        let mut top = column![
            enz_text(enzimos_shell::tr!("shell-servers-pair-with", "server" => name.as_str()))
                .size(TextSize::Headline)
                .into_element()
        ]
        .spacing(12);
        let mut bottom = column![].spacing(12);
        let mut toggles = column![].spacing(2);
        match p.stage {
            Stage::SignIn | Stage::SigningIn => {
                let waiting = p.stage == Stage::SigningIn;
                top = top.push(
                    enz_text(tr("shell-servers-sign-in-detail"))
                        .size(TextSize::Body)
                        .into_element(),
                );
                if p.typed_address {
                    top = top.push(
                        enz_text_field(
                            tr("shell-servers-address"),
                            "tower.local",
                            &p.address,
                            |t| message(ServersMessage::Address(t)),
                        )
                        .id("servers-address".into())
                        .into_element(),
                    );
                }
                top = top.push(
                    enz_text_field(tr("shell-servers-account"), "", &p.account, |t| {
                        message(ServersMessage::Account(t))
                    })
                    .id("servers-account".into())
                    .into_element(),
                );
                let password = p.password.as_ref().map_or("", SecretText::expose_secret);
                top = top.push(
                    enz_secure_field(
                        password,
                        |t| message(ServersMessage::Password(SecretText::new(t))),
                        p.reveal,
                        message(ServersMessage::Reveal),
                    )
                    .label(tr("shell-servers-password"))
                    .into_element(),
                );
                if let Some(code) = &p.second_factor {
                    top = top.push(
                        enz_text_field(tr("shell-servers-second-factor"), "", code, |t| {
                            message(ServersMessage::SecondFactor(t))
                        })
                        .id("servers-second-factor".into())
                        .into_element(),
                    );
                }
                let ready = !waiting
                    && !p.address.trim().is_empty()
                    && !p.account.trim().is_empty()
                    && !password.is_empty();
                if let Some(error) = error {
                    top = top.push(error);
                }
                top = top.push(
                    row![
                        cancel,
                        accent(
                            if waiting {
                                "shell-servers-signing-in"
                            } else {
                                "shell-servers-sign-in"
                            },
                            "sign-in",
                            ServersMessage::SignIn,
                            ready,
                        ),
                    ]
                    .spacing(8),
                );
            }
            Stage::Code | Stage::Pairing => {
                let waiting = p.stage == Stage::Pairing;
                top = top
                    .push(
                        enz_text(enzimos_shell::tr!("shell-servers-code-detail", "server" => name.as_str()))
                            .size(TextSize::Body)
                            .into_element(),
                    )
                    .push(
                        enz_text_field(tr("shell-servers-code"), "000 000", &p.code, |t| {
                            message(ServersMessage::Code(t))
                        })
                        .id("servers-code".into())
                        .on_submit(message(ServersMessage::Finish))
                        .into_element(),
                    );
                // Pairing never ends backups to another place; the server's
                // own switch asks about that later.
                let elsewhere = self.system.servers.elsewhere("", "");
                for feature in server_link::FEATURES {
                    let kept = elsewhere.as_ref().filter(|_| feature == "backups");
                    let detail = kept.map_or_else(
                        || feature_detail(feature),
                        |place| enzimos_shell::tr!("shell-servers-backups-elsewhere", "place" => place.as_str()),
                    );
                    toggles = toggles.push(
                        feature_row(feature, detail)
                            .id_prefix(format!("control-servers/pair-{feature}"))
                            .switch(kept.is_none() && p.features.contains(&feature), move |on| {
                                message(ServersMessage::Feature(feature, on))
                            })
                            .enabled(!waiting && kept.is_none())
                            .into_element(),
                    );
                }
                bottom = bottom.push(
                    enz_text(enzimos_shell::tr!(
                        "shell-servers-trust",
                        "account" => p.account.trim(),
                        "server" => name.as_str()
                    ))
                    .size(TextSize::Caption)
                    .into_element(),
                );
                if let Some(error) = error {
                    bottom = bottom.push(error);
                }
                bottom = bottom.push(
                    row![
                        cancel,
                        accent(
                            if waiting {
                                "shell-servers-pairing"
                            } else {
                                "shell-servers-pair-confirm"
                            },
                            "finish",
                            ServersMessage::Finish,
                            !waiting && server_link::code_complete(&p.code),
                        ),
                    ]
                    .spacing(8),
                );
            }
        }
        column![
            iced::widget::container(top).padding([4, 16]),
            toggles,
            iced::widget::container(bottom).padding([0, 16]),
        ]
        .spacing(12)
        .into()
    }
}
