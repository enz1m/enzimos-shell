use super::*;
use crate::settings_app::row_form::OpenForm;
use enzimos_shell::system_settings::{
    Discovered, Eap, Enterprise, InnerAuth, Ipv6, Ipv6Field, Ipv6Method, ManualIpv4, Secret,
    ServerCheck, Wired8021x, WiredField,
};

#[derive(Default)]
pub(super) struct Forms {
    pub(super) scanners: super::scanners::Scanners,
    pub join: Option<Join>,
    pub details: Option<String>,
    pub dns: Option<(String, String)>,
    pub ipv4: Option<Ipv4Edit>,
    pub ipv6: Option<Ipv6Edit>,
    pub wired: Option<WiredEdit>,
    pub proxy: Option<enzimos_shell::network_proxy::Configuration>,
    pub hotspot: Option<HotspotEdit>,
    pub vpn_path: Option<String>,
    /// The VPN (by UUID) whose options are shown.
    pub vpn_open: Option<String>,
    /// The sign-in name being edited for that VPN.
    pub vpn_username: Option<(String, String)>,
    /// A VPN being added by hand.
    pub vpn_manual: Option<enzimos_shell::vpn_manual::Spec>,
    pub vpn_manual_error: Option<&'static str>,
    /// The shared key is shown in clear.
    pub vpn_manual_reveal: bool,
    /// The sign-in notice was dismissed; it returns when the state changes.
    pub portal_dismissed: bool,
    pub trust_prompt: Option<String>,
    pub printers_nearby: Option<Vec<Discovered>>,
    pub printer_search: bool,
    pub printer_address: Option<(String, String)>,
    pub zone_query: Option<String>,
    /// The search for a world clock's time zone, while adding one.
    pub clock_query: Option<String>,
    pub hostname: Option<String>,
    pub clock: Option<ClockEdit>,
    // Questions from the pairing agent, oldest first.
    pub pair_prompts: Vec<enzimos_shell::system_settings::pairing::Prompt>,
    pub pin: String,
}

/// The manual clock row's Change button.
pub(super) const CLOCK_CHANGE: &str = "datetime-manual-change";

/// A date and time being chosen for the system clock.
pub(super) struct ClockEdit {
    pub date: enzui_core::civil_date::Date,
    pub picker: enzui_widgets::date_picker::DatePickerState,
    pub time: enzui_core::time_of_day::TimeOfDay,
    pub draft: String,
    pub error: bool,
}

impl ClockEdit {
    pub(super) fn new(
        now: chrono::NaiveDateTime,
        format: &enzui_core::time_of_day::TimeFormat,
    ) -> Option<Self> {
        use chrono::{Datelike, Timelike};
        let date = enzui_core::civil_date::Date::new(now.year(), now.month(), now.day())?;
        let time = enzui_core::time_of_day::TimeOfDay::hm(now.hour(), now.minute())?;
        Some(Self {
            date,
            picker: enzui_widgets::date_picker::DatePickerState::new(
                date,
                enzui_core::localization::current()
                    .locale_for(enzui_core::localization::LocaleCategory::Time)
                    .first_weekday()
                    .unwrap_or(enzui_core::civil_date::Weekday::Monday),
                enzui_core::civil_date::DateBounds::unbounded(),
            ),
            time,
            draft: format.format(time),
            error: false,
        })
    }

    /// The chosen local date and time, at the start of its minute.
    pub(super) fn at(&self) -> Option<chrono::NaiveDateTime> {
        let seconds = self.time.seconds_since_midnight();
        chrono::NaiveDate::from_ymd_opt(self.date.year(), self.date.month(), self.date.day())?
            .and_hms_opt(seconds / 3600, seconds / 60 % 60, 0)
    }
}

pub(super) struct HotspotEdit {
    pub ssid: String,
    pub password: Secret,
}

#[derive(Default)]
pub(super) struct Join {
    pub ssid: String,
    /// The network as listed when the form opened.
    pub point: Option<enzimos_shell::system_settings::AccessPoint>,
    pub password: String,
    pub revealed: bool,
    /// A network that does not broadcast its name; the SSID is typed in.
    pub hidden: bool,
    pub security: Security,
    pub eap: Eap,
    pub inner: InnerAuth,
    pub client_cert: String,
    pub private_key: String,
    pub identity: String,
    /// The domain the sign-in server's certificate names.
    pub domain: String,
    /// A certificate authority file from the organisation, by full path.
    pub authority: String,
    /// The user chose to join without checking the sign-in server.
    pub unchecked: bool,
    pub error: Option<String>,
}

impl Join {
    fn is(&self, ssid: &str, security: Option<enzimos_shell::system_settings::WifiSecurity>) -> bool {
        self.ssid == ssid && self.point.as_ref().map(enzimos_shell::system_settings::AccessPoint::security) == security
    }
}

/// How a network checks who joins it. A scan shows this for visible
/// networks; for a hidden one the user chooses it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Security {
    Open,
    #[default]
    Personal,
    Wpa3Personal,
    /// WPA Enterprise: a username as well as a password.
    Enterprise,
}

impl Security {
    pub(super) const ALL: [Self; 4] = [
        Self::Open,
        Self::Personal,
        Self::Wpa3Personal,
        Self::Enterprise,
    ];
}

impl Join {
    pub(super) fn enterprise(&self) -> bool {
        self.security == Security::Enterprise
    }
    pub(super) fn server_check(&self) -> ServerCheck {
        if self.unchecked {
            ServerCheck::Unchecked
        } else if self.authority.trim().is_empty() {
            ServerCheck::Domain(self.domain.trim().to_owned())
        } else {
            ServerCheck::Authority {
                file: self.authority.trim().to_owned(),
                domain: self.domain.trim().to_owned(),
            }
        }
    }
    pub(super) fn server_named(&self) -> bool {
        self.unchecked || !self.domain.trim().is_empty() || !self.authority.trim().is_empty()
    }
    /// Whether the form can be sent. Connect and Enter both follow it.
    pub(super) fn ready(&self) -> bool {
        (1..=32).contains(&self.ssid.len())
            && match self.security {
                Security::Open => true,
                Security::Enterprise => {
                    !self.identity.trim().is_empty()
                        && if self.eap == Eap::Tls {
                            !self.client_cert.trim().is_empty()
                                && !self.private_key.trim().is_empty()
                        } else {
                            !self.password.is_empty()
                        }
                        && self.server_named()
                }
                Security::Personal | Security::Wpa3Personal => self.password.chars().count() >= 8,
            }
    }
}

pub(super) struct Ipv4Edit {
    pub connection: String,
    pub manual: bool,
    pub address: String,
    pub gateway: String,
    pub error: Option<String>,
}

pub(super) struct Ipv6Edit {
    pub connection: String,
    pub method: Ipv6Method,
    /// Addresses as typed, separated by commas or spaces.
    pub addresses: String,
    pub gateway: String,
    pub dns: String,
    pub error: Option<(Ipv6Field, String)>,
}

impl Ipv6Edit {
    pub(super) fn config(&self) -> Ipv6 {
        Ipv6 {
            method: self.method,
            addresses: enzimos_shell::system_settings::split_list(&self.addresses),
            gateway: self.gateway.trim().to_owned(),
            dns: enzimos_shell::system_settings::split_list(&self.dns),
        }
    }
}

/// The 802.1X form of a wired link.
#[derive(Default)]
pub(super) struct WiredEdit {
    pub device: String,
    /// The link's profile UUID; empty when Settings will create one.
    pub connection: String,
    pub enabled: bool,
    pub eap: Eap,
    pub inner: InnerAuth,
    pub identity: String,
    pub anonymous: String,
    /// The account password, or the TLS private key's.
    pub password: String,
    pub revealed: bool,
    pub domain: String,
    pub authority: String,
    pub unchecked: bool,
    pub client_cert: String,
    pub private_key: String,
    /// The method the profile already stores a secret for; the password
    /// can then be left empty.
    pub stored: Option<Eap>,
    pub error: Option<(Option<WiredField>, String)>,
}

impl WiredEdit {
    pub(super) fn new(device: String, connection: String, stored: Option<&Wired8021x>) -> Self {
        let mut edit = Self {
            device,
            connection,
            enabled: true,
            stored: stored.map(|s| s.eap),
            ..Self::default()
        };
        if let Some(security) = stored {
            edit.eap = security.eap;
            edit.inner = security.inner;
            edit.identity.clone_from(&security.identity);
            edit.anonymous.clone_from(&security.anonymous_identity);
            edit.client_cert.clone_from(&security.client_cert);
            edit.private_key.clone_from(&security.private_key);
            match &security.server {
                ServerCheck::Domain(domain) => edit.domain.clone_from(domain),
                ServerCheck::Authority { file, domain } => {
                    edit.authority.clone_from(file);
                    edit.domain.clone_from(domain);
                }
                ServerCheck::Unchecked => edit.unchecked = true,
            }
        }
        edit
    }
    pub(super) fn server_check(&self) -> ServerCheck {
        if self.unchecked {
            ServerCheck::Unchecked
        } else if self.authority.trim().is_empty() {
            ServerCheck::Domain(self.domain.trim().to_owned())
        } else {
            ServerCheck::Authority {
                file: self.authority.trim().to_owned(),
                domain: self.domain.trim().to_owned(),
            }
        }
    }
    pub(super) fn security(&self) -> Wired8021x {
        Wired8021x {
            eap: self.eap,
            inner: self.inner,
            identity: self.identity.trim().to_owned(),
            anonymous_identity: self.anonymous.trim().to_owned(),
            server: self.server_check(),
            client_cert: self.client_cert.trim().to_owned(),
            private_key: self.private_key.trim().to_owned(),
        }
    }
    /// The saved secret stays when the password field is left empty.
    pub(super) fn keeps_secret(&self) -> bool {
        self.stored == Some(self.eap)
    }
    pub(super) fn error_for(&self, field: WiredField) -> Option<String> {
        self.error
            .as_ref()
            .filter(|(f, _)| *f == Some(field))
            .map(|(_, e)| e.clone())
    }
}

/// Which certificate field a file chosen in the portal fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CertificateFor {
    /// An enterprise Wi-Fi certificate or key.
    JoinFile(WiredField),
    /// A wired 802.1X field: the authority, client certificate or key.
    Wired(WiredField),
}

/// A field of the manual VPN form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VpnField {
    Name,
    Server,
    User,
    Group,
    Secret,
}

#[derive(Clone, Debug)]
pub(crate) enum Form {
    Scanner(super::scanners::Action),
    Join(Option<(String, bool)>),
    JoinListed(enzimos_shell::system_settings::AccessPoint),
    JoinSsid(String),
    JoinSecurity(Security),
    JoinPassword(String),
    JoinEap(Eap),
    JoinInner(InnerAuth),
    JoinFile(WiredField, String),
    JoinIdentity(String),
    JoinDomain(String),
    JoinAuthority(String),
    JoinUnchecked(bool),
    JoinReveal,
    JoinSubmit,
    Details(Option<String>),
    Dns(Option<(String, String)>),
    DnsEdit(String),
    DnsSave,
    Ipv4(Option<String>),
    Ipv4Manual(bool),
    Ipv4Address(String),
    Ipv4Gateway(String),
    Ipv4Save,
    Ipv6(Option<String>),
    Ipv6Method(Ipv6Method),
    Ipv6Addresses(String),
    Ipv6Gateway(String),
    Ipv6Dns(String),
    Ipv6Save,
    /// Opens the 802.1X form for a wired device and its profile UUID.
    Wired(Option<(String, String)>),
    WiredEnabled(bool),
    WiredEap(Eap),
    WiredInner(InnerAuth),
    WiredText(WiredField, String),
    WiredUnchecked(bool),
    WiredReveal,
    WiredSave,
    ChooseCertificate(CertificateFor),
    CertificateChosen(CertificateFor, String),
    ProxyEdit(bool),
    ProxyMode(enzimos_shell::network_proxy::Mode),
    ProxyHost(String),
    ProxyPort(String),
    ProxyBypass(String),
    ProxyPac(String),
    ProxySave,
    HotspotEdit(bool),
    HotspotName(String),
    HotspotPassword(Secret),
    HotspotStart,
    VpnPath(Option<String>),
    VpnSubmit,
    VpnOpen(Option<String>),
    VpnUsername(String, String),
    VpnUsernameSave,
    /// Open (`true`) or close the form for adding a VPN by hand.
    VpnManual(bool),
    VpnManualKind(enzimos_shell::vpn_manual::Kind),
    VpnManualField(VpnField, String),
    VpnManualPsk(bool),
    VpnManualReveal,
    VpnManualSubmit,
    PortalDismiss,
    Trust(bool),
    SearchPrinters,
    PrintersFound(Vec<Discovered>, Box<Reading>),
    ManualPrinter(bool),
    PrinterAddress(bool, String),
    AddManualPrinter,
    ZoneQuery(Option<String>),
    ClockQuery(Option<String>),
    Hostname(Option<String>),
    HostnameSave,
    Pin(String),
    /// Opens (`true`) or closes the manual date and time editor.
    Clock(bool),
    ClockDate(enzui_widgets::date_picker::DatePickerEvent),
    ClockTime(enzui_widgets::time_field::TimeFieldEvent),
    ClockSave,
}

impl SettingsApp {
    pub(super) fn form_message(&mut self, form: Form) -> Task<Parent> {
        let network = match self.system.readings.get(&Panel::Network) {
            Some(Reading::Network(n)) => Some(n.clone()),
            _ => None,
        };
        let network_writes = self.system_writes();
        let joining = self.busy_with(|r| matches!(r, Request::WifiJoin { .. }));
        let clock_format = self.clock_format();
        let forms = &mut self.system.forms;
        match form {
            Form::Scanner(action) => return forms.scanners.update(action),
            Form::ProxyEdit(open) => {
                forms.proxy = if open { network.and_then(|network| network.proxy) } else { None };
            }
            Form::ProxyMode(mode) => {
                self.menu = None;
                if let Some(proxy) = &mut forms.proxy {
                    proxy.mode = mode;
                }
            }
            Form::ProxyHost(host) => {
                if let Some(proxy) = &mut forms.proxy {
                    proxy.host = host.chars().take(253).collect();
                }
            }
            Form::ProxyPort(port) => {
                if let Some(proxy) = &mut forms.proxy {
                    proxy.port = port.chars().take(64).collect();
                }
            }
            Form::ProxyBypass(bypass) => {
                if let Some(proxy) = &mut forms.proxy {
                    proxy.bypass = bypass.chars().take(2048).collect();
                }
            }
            Form::ProxyPac(url) => {
                if let Some(proxy) = &mut forms.proxy {
                    proxy.pac = url.chars().take(2048).collect();
                }
            }
            Form::ProxySave => {
                if network_writes
                    && let Some(proxy) = forms
                        .proxy
                        .clone()
                        .filter(enzimos_shell::network_proxy::Configuration::valid)
                {
                    return self.system_message(Message::Request(Request::Proxy(proxy)));
                }
            }
            Form::HotspotEdit(open) => {
                forms.hotspot = open.then(|| HotspotEdit {
                    ssid: "enzimOS".into(),
                    password: Secret(String::new()),
                });
            }
            Form::HotspotName(ssid) => {
                if let Some(hotspot) = &mut forms.hotspot {
                    hotspot.ssid = ssid.chars().take(32).collect();
                }
            }
            Form::HotspotPassword(password) => {
                if let Some(hotspot) = &mut forms.hotspot {
                    hotspot.password = Secret(password.0.chars().take(63).collect());
                }
            }
            Form::HotspotStart => {
                if network_writes
                    && let Some(hotspot) = &forms.hotspot
                    && enzimos_shell::system_settings::hotspot::valid_credentials(&hotspot.ssid, &hotspot.password.0)
                {
                    let request = Request::HotspotStart {
                        ssid: hotspot.ssid.clone(),
                        password: hotspot.password.clone(),
                    };
                    return self.system_message(Message::Request(request));
                }
            }
            Form::Join(target) => {
                forms.join = target.map(|(ssid, hidden)| Join {
                    ssid,
                    hidden,
                    security: Security::Personal,
                    ..Join::default()
                });
            }
            Form::JoinListed(point) => {
                forms.join = Some(Join {
                    ssid: point.ssid.clone(),
                    security: if point.enterprise {
                        Security::Enterprise
                    } else {
                        Security::Personal
                    },
                    point: Some(point),
                    ..Join::default()
                });
            }
            Form::JoinSsid(ssid) => {
                if let Some(join) = forms.join.as_mut() {
                    join.ssid = ssid.chars().take(32).collect();
                    join.error = None;
                }
            }
            Form::JoinSecurity(security) => {
                self.menu = None;
                if let Some(join) = forms.join.as_mut().filter(|join| join.hidden) {
                    if join.enterprise() && join.eap == Eap::Tls && security != Security::Enterprise
                    {
                        join.password.clear();
                        join.revealed = false;
                    }
                    join.security = security;
                    join.error = None;
                    if !join.enterprise() {
                        join.password = join.password.chars().take(63).collect();
                    }
                    if security == Security::Open {
                        join.password.clear();
                    }
                }
            }
            Form::JoinPassword(password) => {
                if let Some(join) = forms.join.as_mut() {
                    // WPA keys stop at 63 characters; account passwords may be longer.
                    join.password = password
                        .chars()
                        .take(if join.enterprise() { 256 } else { 63 })
                        .collect();
                    join.error = None;
                }
            }
            Form::JoinEap(eap) => {
                self.menu = None;
                if let Some(join) = forms.join.as_mut() {
                    if (join.eap == Eap::Tls) != (eap == Eap::Tls) {
                        join.password.clear();
                        join.revealed = false;
                    }
                    join.eap = eap;
                    join.inner = InnerAuth::Mschapv2;
                    join.error = None;
                }
            }
            Form::JoinInner(inner) => {
                self.menu = None;
                if let Some(join) = forms.join.as_mut() {
                    join.inner = inner;
                    join.error = None;
                }
            }
            Form::JoinFile(field, path) => {
                if let Some(join) = forms.join.as_mut() {
                    let path = path.chars().take(4096).collect();
                    match field {
                        WiredField::ClientCert => join.client_cert = path,
                        WiredField::PrivateKey => join.private_key = path,
                        WiredField::Authority => join.authority = path,
                        _ => return Task::none(),
                    }
                    join.error = None;
                }
            }
            Form::JoinIdentity(identity) => {
                if let Some(join) = forms.join.as_mut() {
                    join.identity = identity.chars().take(128).collect();
                    join.error = None;
                }
            }
            Form::JoinDomain(domain) => {
                if let Some(join) = forms.join.as_mut() {
                    join.domain = domain.chars().take(253).collect();
                    join.error = None;
                }
            }
            Form::JoinAuthority(path) => {
                if let Some(join) = forms.join.as_mut() {
                    join.authority = path.chars().take(4096).collect();
                    join.error = None;
                }
            }
            Form::JoinUnchecked(unchecked) => {
                if let Some(join) = forms.join.as_mut() {
                    join.unchecked = unchecked;
                    join.error = None;
                }
            }
            Form::JoinReveal => {
                if let Some(join) = forms.join.as_mut() {
                    join.revealed = !join.revealed;
                }
            }
            Form::JoinSubmit => {
                let Some(join) = forms
                    .join
                    .as_ref()
                    .filter(|join| network_writes && !joining && join.ready())
                else {
                    return Task::none();
                };
                let password = (join.security != Security::Open && !join.password.is_empty())
                    .then(|| Secret(join.password.clone()));
                let enterprise = join.enterprise().then(|| Enterprise {
                    identity: join.identity.trim().to_owned(),
                    server: join.server_check(),
                    eap: join.eap,
                    inner: join.inner,
                    client_cert: join.client_cert.clone(),
                    private_key: join.private_key.clone(),
                    ..Enterprise::default()
                });
                let request = Request::WifiJoin {
                    ssid: join.ssid.clone(),
                    password,
                    hidden: join.hidden,
                    enterprise,
                    wpa3: join.security == Security::Wpa3Personal,
                    security: join.point.as_ref().map(enzimos_shell::system_settings::AccessPoint::security),
                };
                return self.system_message(Message::Request(request));
            }
            Form::Details(connection) => {
                forms.dns = None;
                forms.ipv4 = None;
                forms.ipv6 = None;
                forms.wired = None;
                forms.details = if forms.details == connection {
                    None
                } else {
                    connection
                };
            }
            Form::Dns(edit) => {
                forms.dns = edit;
            }
            Form::DnsEdit(text) => {
                if let Some((_, value)) = forms.dns.as_mut() {
                    *value = text.chars().take(160).collect();
                }
            }
            Form::DnsSave => {
                let Some((connection, text)) = forms.dns.clone() else {
                    return Task::none();
                };
                let servers = text
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                return self.system_message(Message::Request(Request::Dns {
                    connection,
                    servers,
                }));
            }
            Form::Ipv4(connection) => {
                let profile = connection.as_ref().and_then(|c| {
                    network
                        .as_ref()?
                        .interfaces
                        .iter()
                        .find(|i| i.connection == *c)?
                        .profile
                        .clone()
                });
                forms.ipv4 = connection.map(|connection| {
                    let manual = profile.as_ref().and_then(|p| p.ipv4.clone());
                    Ipv4Edit {
                        connection,
                        manual: manual.is_some(),
                        address: manual
                            .as_ref()
                            .map(|m| m.address.clone())
                            .unwrap_or_default(),
                        gateway: manual.map(|m| m.gateway).unwrap_or_default(),
                        error: None,
                    }
                });
            }
            Form::Ipv4Manual(manual) => {
                if let Some(edit) = forms.ipv4.as_mut() {
                    edit.manual = manual;
                    edit.error = None;
                    let details = network.as_ref().and_then(|n| {
                        n.interfaces
                            .iter()
                            .find(|i| i.connection == edit.connection)?
                            .details
                            .clone()
                    });
                    if manual
                        && edit.address.is_empty()
                        && let Some(details) = details
                    {
                        edit.address = details.ipv4.unwrap_or_default();
                        edit.gateway = details.gateway.unwrap_or_default();
                    }
                    if manual {
                        return iced::widget::operation::focus("network-ipv4-address");
                    }
                }
            }
            Form::Ipv4Address(text) => {
                if let Some(edit) = forms.ipv4.as_mut() {
                    edit.address = text.chars().take(24).collect();
                    edit.error = None;
                }
            }
            Form::Ipv4Gateway(text) => {
                if let Some(edit) = forms.ipv4.as_mut() {
                    edit.gateway = text.chars().take(16).collect();
                    edit.error = None;
                }
            }
            Form::Ipv4Save => {
                let Some(edit) = forms.ipv4.as_mut() else {
                    return Task::none();
                };
                let manual = if edit.manual {
                    match (ManualIpv4 {
                        address: edit.address.clone(),
                        gateway: edit.gateway.clone(),
                    })
                    .validated()
                    {
                        Ok(manual) => Some(manual),
                        Err(error) => {
                            edit.error = Some(error);
                            return Task::none();
                        }
                    }
                } else {
                    None
                };
                let connection = edit.connection.clone();
                return self.system_message(Message::Request(Request::Ipv4 { connection, manual }));
            }
            Form::Ipv6(connection) => {
                let profile = connection.as_ref().and_then(|c| {
                    network
                        .as_ref()?
                        .interfaces
                        .iter()
                        .find(|i| i.connection == *c)?
                        .profile
                        .clone()
                });
                forms.ipv6 = connection.map(|connection| {
                    let current = profile.map(|p| p.ipv6).unwrap_or_default();
                    Ipv6Edit {
                        connection,
                        method: current.method,
                        addresses: current.addresses.join(", "),
                        gateway: current.gateway,
                        dns: current.dns.join(", "),
                        error: None,
                    }
                });
            }
            Form::Ipv6Method(method) => {
                self.menu = None;
                if let Some(edit) = forms.ipv6.as_mut() {
                    edit.method = method;
                    edit.error = None;
                    if method == Ipv6Method::Manual {
                        return iced::widget::operation::focus("network-ipv6-addresses");
                    }
                }
            }
            Form::Ipv6Addresses(text) => {
                if let Some(edit) = forms.ipv6.as_mut() {
                    edit.addresses = text.chars().take(400).collect();
                    edit.error = None;
                }
            }
            Form::Ipv6Gateway(text) => {
                if let Some(edit) = forms.ipv6.as_mut() {
                    edit.gateway = text.chars().take(64).collect();
                    edit.error = None;
                }
            }
            Form::Ipv6Dns(text) => {
                if let Some(edit) = forms.ipv6.as_mut() {
                    edit.dns = text.chars().take(200).collect();
                    edit.error = None;
                }
            }
            Form::Ipv6Save => {
                let Some(edit) = forms.ipv6.as_mut() else {
                    return Task::none();
                };
                let config = match edit.config().validated() {
                    Ok(config) => config,
                    Err(error) => {
                        edit.error = Some(error);
                        return Task::none();
                    }
                };
                let connection = edit.connection.clone();
                return self.system_message(Message::Request(Request::Ipv6 { connection, config }));
            }
            Form::Wired(target) => {
                let stored = target.as_ref().and_then(|(device, _)| {
                    network
                        .as_ref()?
                        .interfaces
                        .iter()
                        .find(|i| i.device == *device)?
                        .profile
                        .as_ref()?
                        .wired_security
                        .clone()
                });
                forms.wired = target.map(|(device, connection)| {
                    WiredEdit::new(device, connection, stored.as_ref())
                });
            }
            Form::WiredEnabled(on) => {
                if let Some(edit) = forms.wired.as_mut() {
                    edit.enabled = on;
                    edit.error = None;
                }
            }
            Form::WiredEap(eap) => {
                self.menu = None;
                if let Some(edit) = forms.wired.as_mut() {
                    edit.eap = eap;
                    if !InnerAuth::offered(eap).contains(&edit.inner) {
                        edit.inner = InnerAuth::Mschapv2;
                    }
                    edit.error = None;
                }
            }
            Form::WiredInner(inner) => {
                self.menu = None;
                if let Some(edit) = forms.wired.as_mut() {
                    edit.inner = inner;
                    edit.error = None;
                }
            }
            Form::WiredText(field, text) => {
                if let Some(edit) = forms.wired.as_mut() {
                    let (value, limit) = match field {
                        WiredField::Identity => (&mut edit.identity, 128),
                        WiredField::AnonymousIdentity => (&mut edit.anonymous, 128),
                        WiredField::Password => (&mut edit.password, 256),
                        WiredField::Domain => (&mut edit.domain, 253),
                        WiredField::Authority => (&mut edit.authority, 4096),
                        WiredField::ClientCert => (&mut edit.client_cert, 4096),
                        WiredField::PrivateKey => (&mut edit.private_key, 4096),
                    };
                    *value = text.chars().take(limit).collect();
                    edit.error = None;
                }
            }
            Form::WiredUnchecked(unchecked) => {
                if let Some(edit) = forms.wired.as_mut() {
                    edit.unchecked = unchecked;
                    edit.error = None;
                }
            }
            Form::WiredReveal => {
                if let Some(edit) = forms.wired.as_mut() {
                    edit.revealed = !edit.revealed;
                }
            }
            Form::WiredSave => {
                let busy = self.busy_with(|r| matches!(r, Request::Wired8021x { .. }));
                let Some(edit) = self.system.forms.wired.as_mut().filter(|_| network_writes && !busy)
                else {
                    return Task::none();
                };
                let secret = (!edit.password.is_empty()).then(|| Secret(edit.password.clone()));
                let security = if edit.enabled {
                    let security = edit.security();
                    // Checked here so each mistake shows beside its field.
                    if let Err((field, error)) = security.settings(secret.as_ref(), edit.keeps_secret()) {
                        edit.error = Some((Some(field), error));
                        return Task::none();
                    }
                    Some(security)
                } else {
                    None
                };
                let request = Request::Wired8021x {
                    device: edit.device.clone(),
                    connection: edit.connection.clone(),
                    security,
                    secret,
                };
                return self.system_message(Message::Request(request));
            }
            Form::ChooseCertificate(target) => {
                return Task::done(Parent::FileChooser(
                    crate::settings_app::settings_file_chooser::Message::OpenCertificate(target),
                ));
            }
            Form::CertificateChosen(target, path) => match target {
                CertificateFor::JoinFile(field) => {
                    return self.form_message(Form::JoinFile(field, path));
                }
                CertificateFor::Wired(field) => {
                    return self.form_message(Form::WiredText(field, path));
                }
            },
            Form::VpnPath(path) => {
                forms.vpn_path = path;
            }
            Form::VpnOpen(uuid) => {
                forms.vpn_open = uuid;
                forms.vpn_username = None;
                return Task::none();
            }
            Form::VpnUsername(uuid, name) => {
                forms.vpn_username = Some((uuid, name.chars().take(128).collect()));
                return Task::none();
            }
            Form::VpnUsernameSave => {
                let Some((uuid, name)) = forms.vpn_username.take() else {
                    return Task::none();
                };
                return self.system_message(Message::Request(Request::VpnUsername { uuid, name }));
            }
            Form::VpnManual(open) => {
                forms.vpn_manual = open.then(enzimos_shell::vpn_manual::Spec::default);
                forms.vpn_manual_error = None;
                forms.vpn_manual_reveal = false;
                return Task::none();
            }
            Form::VpnManualKind(kind) => {
                self.menu = None;
                if let Some(spec) = &mut self.system.forms.vpn_manual {
                    spec.kind = kind;
                    spec.psk = false;
                }
                return Task::none();
            }
            Form::VpnManualField(field, value) => {
                if let Some(spec) = &mut forms.vpn_manual {
                    let value: String = value.chars().take(256).collect();
                    match field {
                        VpnField::Name => spec.name = value,
                        VpnField::Server => spec.gateway = value,
                        VpnField::User => spec.user = value,
                        VpnField::Group => spec.group = value,
                        VpnField::Secret => spec.secret = value,
                    }
                }
                forms.vpn_manual_error = None;
                return Task::none();
            }
            Form::VpnManualReveal => {
                forms.vpn_manual_reveal = !forms.vpn_manual_reveal;
                return Task::none();
            }
            Form::VpnManualPsk(psk) => {
                if let Some(spec) = &mut forms.vpn_manual {
                    spec.psk = psk;
                }
                return Task::none();
            }
            Form::VpnManualSubmit => {
                let Some(mut spec) = forms.vpn_manual.clone() else {
                    return Task::none();
                };
                if spec.name.trim().is_empty() {
                    spec.gateway.trim().clone_into(&mut spec.name);
                }
                if let Err(problem) = enzimos_shell::vpn_manual::validate(&spec) {
                    forms.vpn_manual_error = Some(problem);
                    return Task::none();
                }
                return self.system_message(Message::Request(Request::VpnAdd(Box::new(spec))));
            }
            Form::PortalDismiss => {
                forms.portal_dismissed = true;
                return Task::none();
            }
            Form::VpnSubmit => {
                let Some(path) = forms.vpn_path.clone() else {
                    return Task::none();
                };
                return self
                    .system_message(Message::Request(Request::VpnImport(path.trim().to_owned())));
            }
            Form::Trust(trusted) => {
                let Some(connection) = forms.trust_prompt.take() else {
                    return Task::none();
                };
                // A new network starts untrusted, which requires no authorization.
                let active = network.as_ref().and_then(|n| {
                    n.wifi
                        .iter()
                        .find(|p| p.active && p.ssid.as_deref() == Some(&connection))
                        .and_then(|p| n.interfaces.iter().find(|i| i.connection_uuid == p.uuid))
                });
                if active.and_then(|i| i.profile.as_ref()).map(|p| p.trusted) == Some(trusted) {
                    return Task::none();
                }
                let connection = active
                    .map(|interface| interface.connection_uuid.clone())
                    .unwrap_or(connection);
                return self.system_message(Message::Request(Request::Trust {
                    connection,
                    trusted,
                }));
            }
            Form::SearchPrinters => {
                if forms.printer_search {
                    return Task::none();
                }
                forms.printer_search = true;
                forms.printers_nearby.get_or_insert_default();
                let backend = self.system.backend.clone();
                return Task::perform(
                    async move {
                        let network = tokio::time::timeout(
                            read_limit(Panel::Network),
                            backend.read(Panel::Network),
                        );
                        tokio::join!(backend.printers_nearby(), network)
                    },
                    |(found, reading)| {
                        let reading = reading.unwrap_or_else(|_| Reading::Network(Default::default()));
                        Parent::System(Message::Form(Form::PrintersFound(found, Box::new(reading))))
                    },
                );
            }
            Form::PrintersFound(found, reading) => {
                forms.printer_search = false;
                forms.printers_nearby = Some(found);
                self.store_system_reading(*reading);
            }
            Form::ManualPrinter(open) => {
                forms.printer_address = open.then(|| (String::new(), String::new()));
            }
            Form::PrinterAddress(address, value) => {
                if let Some((name, uri)) = &mut forms.printer_address {
                    if address {
                        *uri = value.chars().take(256).collect();
                    } else {
                        *name = value.chars().take(64).collect();
                    }
                }
            }
            Form::AddManualPrinter => {
                if let Some((name, address)) = &forms.printer_address
                    && let Some(name) = enzimos_shell::cups_admin::display_name(name)
                    && let Some(uri) = enzimos_shell::cups_admin::manual_uri(address)
                {
                    return self.system_message(Message::Request(Request::PrinterAdd(
                        Discovered {
                            name,
                            uri,
                            driver: None,
                            unsupported: false,
                        },
                    )));
                }
            }
            Form::ZoneQuery(query) => {
                let opened = forms.zone_query.is_none() && query.is_some();
                forms.zone_query = query.map(|q| q.chars().take(64).collect());
                return if opened {
                    iced::widget::operation::focus("datetime-zone-search")
                } else {
                    Task::none()
                };
            }
            Form::ClockQuery(query) => {
                let opened = forms.clock_query.is_none() && query.is_some();
                forms.clock_query = query.map(|q| q.chars().take(64).collect());
                return if opened {
                    iced::widget::operation::focus("datetime-clock-search")
                } else {
                    Task::none()
                };
            }
            Form::Hostname(name) => {
                forms.hostname = name.map(|n| n.chars().take(63).collect());
            }
            Form::Pin(pin) => {
                forms.pin = pin.chars().filter(char::is_ascii_digit).take(16).collect();
            }
            Form::HostnameSave => {
                let Some(name) = forms.hostname.clone() else {
                    return Task::none();
                };
                return self
                    .system_message(Message::Request(Request::Hostname(name.trim().to_owned())));
            }
            Form::Clock(open) => {
                forms.clock = open
                    .then(|| ClockEdit::new(chrono::Local::now().naive_local(), &clock_format))
                    .flatten();
            }
            Form::ClockDate(event) => {
                use enzui_widgets::date_picker::DatePickerEvent;
                let Some(edit) = forms.clock.as_mut() else {
                    return Task::none();
                };
                let focus = match event {
                    DatePickerEvent::TriggerPressed => edit
                        .picker
                        .toggle(Some(edit.date), Some(edit.picker.trigger_id())),
                    DatePickerEvent::Calendar(event) => {
                        let (selected, focus) = edit.picker.apply_calendar_event_and_close(event);
                        if let Some(date) = selected {
                            edit.date = date;
                        }
                        focus
                    }
                    DatePickerEvent::Dismissed => edit.picker.close(),
                };
                return focus.map_or_else(Task::none, iced::widget::operation::focus);
            }
            Form::ClockTime(event) => {
                use enzui_widgets::time_field::TimeFieldEvent;
                let Some(edit) = forms.clock.as_mut() else {
                    return Task::none();
                };
                match event {
                    TimeFieldEvent::Drafted(draft) => {
                        edit.draft = draft;
                        edit.error = false;
                    }
                    TimeFieldEvent::Committed(time) => {
                        edit.time = time;
                        edit.draft = clock_format.format(time);
                        edit.error = false;
                    }
                    TimeFieldEvent::Refused(_) => edit.error = true,
                }
            }
            Form::ClockSave => {
                let Some(at) = forms
                    .clock
                    .as_ref()
                    .filter(|edit| !edit.error)
                    .and_then(ClockEdit::at)
                else {
                    return Task::none();
                };
                return self.system_message(Message::Request(Request::SetTime(at)));
            }
        }
        Task::none()
    }
    pub(super) fn finish_form(&mut self, request: &Request, result: &Result<(), String>) -> bool {
        // The reading still describes the network as it was before the join.
        let known = match (request, self.system.readings.get(&Panel::Network)) {
            (Request::WifiJoin { ssid, security, .. }, Some(Reading::Network(n))) => {
                n.access_points.iter().any(|p| {
                    p.saved && p.ssid == *ssid && security.is_none_or(|s| s == p.security())
                })
            }
            _ => false,
        };
        let trust = self.offers(enzimos_shell::platform::Feature::NetworkTrust);
        let forms = &mut self.system.forms;
        match (request, result) {
            (Request::Proxy(_), Ok(())) => {
                forms.proxy = None;
                false
            }
            (Request::HotspotStart { .. }, Ok(())) => {
                forms.hotspot = None;
                false
            }
            (Request::HotspotStart { .. }, Err(_)) => {
                if let Some(hotspot) = &mut forms.hotspot {
                    hotspot.password.0.clear();
                }
                false
            }
            (Request::WifiJoin { ssid, .. }, Ok(())) => {
                forms.join = None;
                // Ask after the first successful join only when firewalld can apply the choice.
                if !known && trust {
                    forms.trust_prompt = Some(ssid.clone());
                }
                true
            }
            (Request::WifiJoin { ssid, security, .. }, Err(error))
                if error.as_str() == enzimos_shell::system_settings::wifi_address_error() =>
            {
                if forms.join.as_ref().is_some_and(|join| join.is(ssid, *security)) {
                    forms.join = None;
                }
                false
            }
            (Request::WifiJoin { ssid, security, .. }, Err(error)) => match forms.join.as_mut() {
                Some(join) if join.is(ssid, *security) => {
                    join.error = Some(error.clone());
                    join.revealed = false;
                    true
                }
                // A saved or open network joins without a form, and a form open
                // for another network keeps its key: the page reports the failure.
                _ => false,
            },
            (Request::Dns { .. }, Ok(())) => {
                forms.dns = None;
                false
            }
            (Request::Ipv4 { .. }, Ok(())) => {
                forms.ipv4 = None;
                false
            }
            (Request::Ipv6 { .. }, Ok(())) => {
                forms.ipv6 = None;
                false
            }
            (Request::Ipv6 { .. }, Err(error)) => match forms.ipv6.as_mut() {
                Some(edit) => {
                    edit.error = Some((Ipv6Field::Addresses, error.clone()));
                    true
                }
                None => false,
            },
            (Request::Wired8021x { .. }, Ok(())) => {
                forms.wired = None;
                false
            }
            (Request::Wired8021x { device, .. }, Err(error)) => match forms.wired.as_mut() {
                Some(edit) if edit.device == *device => {
                    edit.error = Some((None, error.clone()));
                    edit.password.clear();
                    true
                }
                _ => false,
            },
            (Request::Ipv4 { .. }, Err(error)) => match forms.ipv4.as_mut() {
                Some(edit) => {
                    edit.error = Some(error.clone());
                    true
                }
                None => false,
            },
            (Request::VpnImport(_), Ok(())) => {
                forms.vpn_path = None;
                false
            }
            (Request::VpnAdd(_), Ok(())) => {
                forms.vpn_manual = None;
                false
            }
            (Request::Hostname(_), Ok(())) => {
                forms.hostname = None;
                false
            }
            (Request::SetTime(_), Ok(())) => {
                forms.clock = None;
                false
            }
            (Request::Timezone(_), Ok(())) => {
                forms.zone_query = None;
                false
            }
            (Request::PrinterAdd(added), Ok(())) => {
                if let Some(nearby) = forms.printers_nearby.as_mut() {
                    nearby.retain(|d| d != added);
                    if nearby.is_empty() {
                        forms.printers_nearby = None;
                    }
                }
                false
            }
            (Request::Forget(ssid, _), Ok(())) => {
                if forms.details.as_ref() == Some(ssid) {
                    forms.details = None;
                }
                false
            }
            _ => false,
        }
    }
    pub(super) fn busy_with(&self, matches: impl Fn(&Request) -> bool) -> bool {
        self.system.current.as_ref().is_some_and(&matches) || self.system.queue.iter().any(matches)
    }
}

impl SettingsApp {
    /// The forms open on the current page.
    pub(in crate::settings_app) fn system_forms(&self) -> Vec<OpenForm> {
        match self.page {
            Category::Network => self.network_forms(),
            Category::Disks => self.disk_open_form().into_iter().collect(),
            Category::Remote => self
                .remote_open_form()
                .into_iter()
                .chain(self.mesh_open_form())
                .collect(),
            Category::Backups => self.backup_forms(),
            Category::PrivacySecurity => self.disk_unlock_form().into_iter().collect(),
            _ => self.device_forms(),
        }
    }

    fn network_forms(&self) -> Vec<OpenForm> {
        let forms = &self.system.forms;
        let form =
            |name: String, opener: String, busy: fn(&Request) -> bool, close: Form| OpenForm {
                name,
                opener,
                busy: self.busy_with(busy),
                close: Parent::System(Message::Form(close)),
            };
        let mut open = Vec::new();
        if let Some(join) = &forms.join {
            // The name of a hidden network is typed in the form itself.
            let (name, opener) = if join.hidden {
                ("join-hidden".into(), "network-join-hidden".into())
            } else {
                let key = join.point.as_ref().map_or_else(|| join.ssid.clone(), enzimos_shell::system_settings::AccessPoint::key);
                (format!("join/{key}"), format!("wifi-connect-{key}"))
            };
            open.push(form(
                name,
                opener,
                |r| matches!(r, Request::WifiJoin { .. }),
                Form::Join(None),
            ));
        }
        if let Some((connection, _)) = &forms.dns {
            open.push(form(
                format!("dns/{connection}"),
                format!("network-dns-edit-{connection}"),
                |r| matches!(r, Request::Dns { .. }),
                Form::Dns(None),
            ));
        }
        if let Some(edit) = &forms.ipv4 {
            open.push(form(
                format!("ipv4/{}", edit.connection),
                format!("network-ipv4-edit-{}", edit.connection),
                |r| matches!(r, Request::Ipv4 { .. }),
                Form::Ipv4(None),
            ));
        }
        if let Some(edit) = &forms.ipv6 {
            open.push(form(
                format!("ipv6/{}", edit.connection),
                format!("network-ipv6-edit-{}", edit.connection),
                |r| matches!(r, Request::Ipv6 { .. }),
                Form::Ipv6(None),
            ));
        }
        if let Some(edit) = &forms.wired {
            open.push(form(
                format!("wired/{}", edit.device),
                format!("network-wired-edit-{}", edit.device),
                |r| matches!(r, Request::Wired8021x { .. }),
                Form::Wired(None),
            ));
        }
        if forms.proxy.is_some() {
            open.push(form(
                "proxy".into(),
                "network-proxy-edit".into(),
                |r| matches!(r, Request::Proxy(_)),
                Form::ProxyEdit(false),
            ));
        }
        if forms.hotspot.is_some() {
            open.push(form(
                "hotspot".into(),
                "network-hotspot-edit".into(),
                |r| matches!(r, Request::HotspotStart { .. }),
                Form::HotspotEdit(false),
            ));
        }
        if forms.vpn_path.is_some() {
            open.push(form(
                "vpn-import".into(),
                "network-vpn-import".into(),
                |r| matches!(r, Request::VpnImport(_)),
                Form::VpnPath(None),
            ));
        }
        if forms.vpn_manual.is_some() {
            open.push(form(
                "vpn-manual".into(),
                "network-vpn-manual".into(),
                |r| matches!(r, Request::VpnAdd(_)),
                Form::VpnManual(false),
            ));
        }
        open
    }

    /// The printer, device name and clock forms.
    fn device_forms(&self) -> Vec<OpenForm> {
        let forms = &self.system.forms;
        let (open, name, opener, busy, close): (_, &str, &str, _, _) = match self.page {
            Category::Printers => (
                forms.printer_address.is_some(),
                "printer",
                "printer-manual-add",
                self.busy_with(|r| matches!(r, Request::PrinterAdd(_))),
                Form::ManualPrinter(false),
            ),
            Category::About => (
                forms.hostname.is_some(),
                "hostname",
                "about-rename",
                self.busy_with(|r| matches!(r, Request::Hostname(_))),
                Form::Hostname(None),
            ),
            Category::DateTime => (
                forms.clock.is_some(),
                "clock",
                CLOCK_CHANGE,
                self.busy_with(|r| matches!(r, Request::SetTime(_))),
                Form::Clock(false),
            ),
            _ => return Vec::new(),
        };
        open.then(|| OpenForm {
            name: name.into(),
            opener: opener.into(),
            busy,
            close: Parent::System(Message::Form(close)),
        })
        .into_iter()
        .collect()
    }

    /// The hint for a refused time, with an example in the chosen clock format.
    pub(super) fn time_example_hint(&self) -> String {
        let example = enzui_core::time_of_day::TimeOfDay::hm(20, 0)
            .map(|time| self.clock_format().format(time))
            .unwrap_or_default()
            // "8:00 PM" stays on one line when the hint wraps.
            .replace(' ', "\u{a0}");
        enzimos_shell::tr!("shell-type-a-time-like", "arg0" => example)
    }

    pub(super) fn clock_format(&self) -> enzui_core::time_of_day::TimeFormat {
        use enzui_core::time_of_day::{DayPeriodLabels, HourCycle, TimeFormat};
        let localizer = enzimos_shell::i18n::current();
        TimeFormat::new(if self.settings.session.clock_24h {
            HourCycle::H23
        } else {
            HourCycle::H12
        })
        .with_day_period_labels(DayPeriodLabels::new(
            localizer.text("enzui-time-am"),
            localizer.text("enzui-time-pm"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_form_is_open_and_escape_keeps_a_sent_one() {
        let directory = tempfile::tempdir().unwrap();
        let store = enzimos_shell::settings::Store::at(directory.path().join("settings.json"));
        let mut app = SettingsApp::model(store.unwrap());
        app.page = Category::Network;
        let form = |form| Parent::System(Message::Form(form));
        let _ = app.update(form(Form::Join(Some((String::new(), true)))));
        let _ = app.update(form(Form::JoinSsid("Cafe".into())));
        let _ = app.update(form(Form::VpnPath(Some("/tmp/office.ovpn".into()))));
        assert!(app.system.forms.join.is_none());
        assert!(app.system.forms.vpn_path.is_some());

        app.system.current = Some(Request::VpnImport("/tmp/office.ovpn".into()));
        let _ = app.update(Parent::Escape);
        assert!(app.system.forms.vpn_path.is_some());
        app.system.current = None;
        let _ = app.update(Parent::Escape);
        assert!(app.system.forms.vpn_path.is_none());
    }
}
