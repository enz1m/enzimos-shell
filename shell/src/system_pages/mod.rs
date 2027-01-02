use enzimos_shell::i18n::tr;
mod accessibility;
mod agents;
mod apps;
mod backup_space;
pub(super) mod backups;
mod controllers;
mod developer;
mod devices;
mod scanners;
mod servers;
mod disk_unlock;
mod recovery_key;
mod disks;
mod display;
mod drivers;
mod enzimos;
mod face_unlock;
mod fingerprint;
mod fingerprint_dialog;
mod firmware;
mod forms;
pub(super) use forms::CertificateFor;
mod input;
mod live_updates;
pub(in crate::settings_app) use live_updates::LiveMessage;
mod network;
mod network_sharing;
pub(super) mod phone_link;
mod power;
mod remote;
mod remote_mesh;
mod sound;
mod thunderbolt;

use super::{Message as Parent, SettingsApp};
use enzimos_shell::settings_catalog::Category;
use enzimos_shell::system_settings::{
    Backed, LongJob, Panel, Reading, Request, SystemSettings, UpdateJobPhase,
};
use enzui_widgets::{
    badge::{BadgeTone, enz_badge},
    banner::{BannerTone, enz_banner},
    text::{TextSize, enz_text},
};
use iced::{Element, Task};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

type Layouts = (Vec<(String, String)>, Vec<String>);

pub(super) struct State {
    backend: SystemSettings,
    readings: HashMap<Panel, Reading>,
    read_at: HashMap<Panel, Instant>,
    in_flight: Option<Panel>,
    queue: VecDeque<Request>,
    busy: bool,
    // Requests whose outcome is shown before a reading confirms it, so a
    // dragged slider does not snap back while the tool runs.
    drafts: Vec<Request>,
    layouts: Option<Layouts>,
    layouts_loading: bool,
    /// No connected touchpad can tell a two-finger press apart.
    touchpad_buttons_fixed: bool,
    /// The keyboard the sign-in screen reads, once layouts are loaded.
    pub(super) sign_in: Option<enzimos_shell::desktop_preferences::SystemKeyboard>,
    pub(super) sign_in_busy: bool,
    pub(super) sign_in_error: Option<String>,
    all_wifi: bool,
    all_vpns: bool,
    pub(super) layout_query: Option<String>,
    display_selected: Option<String>,
    display_confirm: Option<display::DisplayConfirm>,
    display_revert: Option<display::DisplayRevert>,
    forms: forms::Forms,
    current: Option<Request>,
    failure: Option<(Request, String)>,
    // A change finished while a reading was in flight; that reading may
    // predate it, so read once more.
    reread: bool,
    pub(super) platform: Option<enzimos_shell::platform::Platform>,
    platform_at: Option<Instant>,
    platform_busy: bool,
    jobs: HashMap<LongJob, JobState>,
    deferred_job: Option<(LongJob, Option<String>)>,
    night_drafts: (Option<String>, Option<String>),
    night_text: (String, String),
    night_error: Option<String>,
    battery_risk: Option<String>,
    memory_risk: bool,
    display_drag: Option<(String, Option<iced::Point>, iced::Point)>,
    display_pointer: Option<iced::Point>,
    parental: Option<ParentalEdit>,
    controllers: Option<Vec<enzimos_shell::controllers::Controller>>,
    controller_test: Option<controllers::Test>,
    controller_seat: enzimos_shell::session_activity::State,
    controller_notice: Option<&'static str>,
    developer: developer::Developer,
    firmware: firmware::Firmware,
    drivers: drivers::Drivers,
    live: live_updates::LiveUpdates,
    update_check: Option<Result<(), String>>,
    checking_updates: bool,
    thunderbolt: thunderbolt::Thunderbolt,
    disks: disks::Disks,
    disk_unlock: disk_unlock::DiskUnlock,
    fingerprint: fingerprint::Fingerprint,
    face: face_unlock::FaceUnlock,
    backup_space: backup_space::BackupSpace,
    location: enzimos_shell::location::Mode,
    location_error: Option<String>,
    backups: backups::Backups,
    remote: remote::Remote,
    mesh: remote_mesh::Mesh,
    phone: phone_link::Phone,
    servers: servers::Servers,
    screen_reader: accessibility::ScreenReader,
    microphone: sound::Microphone,
    about_details: bool,
}

pub(super) struct ParentalEdit {
    account: enzimos_shell::parental::Account,
    apps: Vec<(enzimos_shell::default_apps::Launchable, String)>,
    // `None` while reading (which may ask for an administrator).
    controls: Option<Result<enzimos_shell::parental::Controls, String>>,
    saving: bool,
    saved: Option<Result<(), String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum JobState {
    Preparing,
    AwaitingApproval,
    Running,
    Done(Result<bool, String>),
}
impl JobState {
    fn is_active(&self) -> bool {
        !matches!(self, Self::Done(_))
    }
}
impl State {
    /// The localized name of a layout entry such as `de` or `us(intl)`.
    pub(super) fn layout_label(&self, code: &str) -> String {
        let localized = enzimos_shell::osk_letters::layout_name_translator();
        self.layouts
            .iter()
            .flat_map(|(all, _)| all)
            .find(|(entry, _)| entry == code)
            .map_or_else(|| code.to_uppercase(), |(_, name)| localized(name).to_owned())
    }
    pub(super) fn is_demo(&self) -> bool {
        self.backend.demo
    }
    pub(super) fn for_environment() -> Self {
        let backend = SystemSettings::from_environment();
        Self {
            microphone: sound::Microphone::new(backend.microphone_test_tool()),
            backend,
            readings: HashMap::new(),
            read_at: HashMap::new(),
            in_flight: None,
            queue: VecDeque::new(),
            busy: false,
            drafts: Vec::new(),
            layouts: None,
            layouts_loading: false,
            touchpad_buttons_fixed: false,
            sign_in: None,
            sign_in_busy: false,
            sign_in_error: None,
            all_wifi: false,
            all_vpns: false,
            layout_query: None,
            display_selected: None,
            display_confirm: None,
            display_revert: None,
            forms: {
                let mut forms = forms::Forms::default();
                forms.scanners.load();
                forms
            },
            current: None,
            failure: None,
            reread: false,
            platform: None,
            platform_at: None,
            platform_busy: false,
            jobs: HashMap::new(),
            deferred_job: None,
            night_drafts: (None, None),
            night_text: ("20:00".into(), "07:00".into()),
            night_error: None,
            battery_risk: None,
            memory_risk: false,
            display_drag: None,
            display_pointer: None,
            parental: None,
            controllers: None,
            controller_test: None,
            controller_seat: Default::default(),
            controller_notice: None,
            developer: developer::Developer::default(),
            firmware: firmware::Firmware::default(),
            drivers: drivers::Drivers::default(),
            live: live_updates::LiveUpdates::default(),
            update_check: None,
            checking_updates: false,
            thunderbolt: thunderbolt::Thunderbolt::default(),
            disks: disks::Disks::default(),
            disk_unlock: disk_unlock::DiskUnlock::default(),
            fingerprint: fingerprint::Fingerprint::default(),
            face: face_unlock::FaceUnlock::default(),
            backup_space: backup_space::BackupSpace::default(),
            location: enzimos_shell::location::load(),
            location_error: None,
            backups: backups::Backups::default(),
            remote: remote::Remote::default(),
            mesh: remote_mesh::Mesh::default(),
            phone: phone_link::Phone::default(),
            servers: servers::Servers::default(),
            screen_reader: accessibility::ScreenReader::default(),
            about_details: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Loaded(Box<Reading>),
    Microphone(sound::MicrophoneEvent),
    // A page's reading took too long; the last one stays.
    ReadTimedOut(Panel),
    Request(Request),
    Applied(Result<(), String>),
    Layouts(Vec<(String, String)>, Vec<String>),
    TouchpadButtons(bool),
    RefreshPanel,
    ShowAllWifi(bool),
    ShowAllVpns(bool),
    Controllers(Vec<enzimos_shell::controllers::Controller>),
    TestController(Option<String>),
    ControllerInput(u64, enzimos_shell::controllers::Input),
    ControllerSeat(enzimos_shell::session_activity::State),
    VibrateController(u64),
    ControllerVibration(u64, u64, enzimos_shell::controller_vibration::Event),
    Developer(developer::DeveloperMessage),
    Firmware(firmware::FirmwareMessage),
    Drivers(drivers::DriversMessage),
    Live(live_updates::LiveMessage),
    CheckUpdates,
    UpdatesChecked(Result<(), String>),
    Thunderbolt(thunderbolt::ThunderboltMessage),
    Disks(disks::DisksMessage),
    DiskUnlock(disk_unlock::Message),
    Fingerprint(fingerprint::FingerprintMessage),
    Face(face_unlock::FaceMessage),
    BackupSpace(backup_space::SpaceMessage),
    Location(enzimos_shell::location::Mode),
    LocationSaved(enzimos_shell::location::Mode, Result<(), String>),
    Remote(remote::RemoteMessage),
    Mesh(remote_mesh::MeshMessage),
    Phone(phone_link::PhoneMessage),
    Servers(servers::ServersMessage),
    ScreenReader(accessibility::ScreenReaderMessage),
    Backups(backups::BackupsMessage),
    LayoutQuery(Option<String>),
    AboutDetails(bool),
    SetLayouts(Vec<String>),
    UseLayoutsAtSignIn,
    SignInSaved(Result<(), String>),
    SelectDisplay(String),
    SetDisplay(Vec<enzimos_shell::system_settings::display::Change>),
    KeepDisplay,
    RevertDisplay,
    Form(forms::Form),
    VpnProfileSelected(String),
    CertificateSelected(CertificateFor, String),
    Pairing(Pairing),
    Platform(Box<enzimos_shell::platform::Platform>),
    StartJob(LongJob, Option<String>),
    UpdateJobPhase(LongJob, UpdateJobPhase),
    JobDone(LongJob, Result<bool, String>),
    Reboot,
    NightTime(bool, enzui_widgets::time_field::TimeFieldEvent),
    ChooseWorldClock(String),
    BatteryRisk(Option<String>),
    AcceptBatteryRisk,
    MemoryRisk(bool),
    AcceptMemoryRisk,
    DisplayDragStart,
    DisplayDragMove(iced::Point),
    DisplayDragEnd(bool),
    ParentalOpen(enzimos_shell::parental::Account),
    ParentalLoaded(
        u32,
        Result<
            (
                enzimos_shell::parental::Controls,
                Vec<(enzimos_shell::default_apps::Launchable, String)>,
            ),
            String,
        >,
    ),
    ParentalApp(String, bool),
    ParentalInstalling(bool),
    ParentalSave,
    ParentalSaved(u32, Result<(), String>),
    ParentalClose,
}

#[derive(Clone, Debug)]
pub(super) enum Pairing {
    Ask(enzimos_shell::system_settings::pairing::Prompt),
    Answer(enzimos_shell::system_settings::pairing::Answer),
    Done(Result<(), String>),
}

/// Subpages of AI that show what the MCP Center keeps.
const AGENT_PAGES: [&str; 3] = ["ai/permissions", "ai/activity", "ai/connected"];

pub(super) fn panel(category: Category) -> Option<Panel> {
    Some(match category {
        Category::Display => Panel::Display,
        Category::Network => Panel::Network,
        Category::Bluetooth => Panel::Bluetooth,
        Category::Sound => Panel::Sound,
        Category::Power | Category::Disks => Panel::Power,
        Category::Printers => Panel::Printers,
        Category::DateTime => Panel::DateTime,
        Category::About => Panel::About,
        Category::Updates => Panel::Updates,
        Category::Backups => Panel::Safety,
        Category::Apps | Category::PrivacySecurity | Category::Users => Panel::Apps,
        _ => return None,
    })
}

// How long a page's reading may take. The enzimOS pages may wait for the
// backup repository's lock; the app permission inventory has 30 s itself.
fn read_limit(panel: Panel) -> Duration {
    Duration::from_secs(match panel {
        Panel::Updates | Panel::Safety => 120,
        Panel::Apps => 45,
        _ => 20,
    })
}

fn refresh(panel: Panel) -> Option<Duration> {
    match panel {
        Panel::Sound => Some(Duration::from_secs(2)),
        // Connectivity signals refresh the page. Use the timer for scan results because nmcli
        // reloads NetworkManager objects.
        Panel::Network => Some(Duration::from_secs(15)),
        // Listing recovery points temporarily mounts the repository under its operation lock.
        Panel::Safety => Some(Duration::from_secs(60)),
        Panel::About => None,
        Panel::Updates | Panel::Apps => Some(Duration::from_secs(30)),
        _ => Some(Duration::from_secs(5)),
    }
}

pub(super) fn fingerprint_host(event: enzui_widgets::modal_host::ModalHostEvent) -> Parent {
    fingerprint::wrap(fingerprint::FingerprintMessage::Host(event))
}

pub(super) fn recovery_key_host(event: enzui_widgets::modal_host::ModalHostEvent) -> Parent {
    Parent::System(Message::DiskUnlock(disk_unlock::Message::Recovery(
        recovery_key::Message::Host(event),
    )))
}

impl SettingsApp {
    /// Reads the keyboard layouts and their names once.
    fn read_layouts(&mut self) -> Task<Parent> {
        if self.system.layouts.is_some() || self.system.layouts_loading {
            return Task::none();
        }
        self.system.layouts_loading = true;
        Task::perform(
            async { enzimos_shell::system_settings::keyboard_layouts() },
            |(layouts, system)| Parent::System(Message::Layouts(layouts, system)),
        )
    }
    pub(super) fn reveal_ready(&self) -> bool {
        self.highlighted.is_none_or(|route| self.route_ready(route))
            && self
                .restore_view
                .is_none_or(|(route, _)| route.is_none_or(|route| self.route_ready(route)))
    }

    /// The live update overview replaces a one-row placeholder above the
    /// drivers and firmware cards, and the drivers list replaces its own
    /// placeholder above firmware.
    fn updates_layout_ready(&self, route: &str) -> bool {
        route == "updates/install"
            || (self.live_loaded()
                && (!matches!(route, "updates/drivers" | "updates/firmware")
                    || self.drivers_loaded()))
    }

    pub(super) fn route_ready(&self, route: &str) -> bool {
        if route.starts_with("dock/") {
            return self.dock_settings_ready();
        }
        if route == "users/fingerprint" && self.fingerprint_loading() {
            return false;
        }
        if route.starts_with("users/") {
            return self.users_ready();
        }
        // These sit below cards that grow once they are read.
        if matches!(route, "apps/parental" | "apps/screen_time") && !self.users_ready()
            || route == "privacy-security/disk-unlock" && !self.system.disk_unlock.settled()
            || matches!(
                route,
                "about/storage" | "power/memory" | "power/temporary_storage"
            ) && !self.disks_ready()
        {
            return false;
        }
        if route.starts_with("ai/") {
            // The first inventory can change the height of every card above the target.
            let agents = AGENT_PAGES.contains(&self.subpage().unwrap_or_default());
            return self.local_ai_ready()
                && (!agents || self.system.readings.contains_key(&Panel::Agents));
        }
        if route.starts_with("updates/") && !self.updates_layout_ready(route) {
            return false;
        }
        let panel =
            enzimos_shell::settings_catalog::find(route).and_then(|entry| panel(entry.category()));
        panel.is_none_or(|panel| self.system.readings.contains_key(&panel))
            && (route != "apps/background" || self.background_ready())
    }

    /// Detects what this computer offers, at most every 30 s.
    pub(super) fn detect_platform(&mut self) -> Task<Parent> {
        if self.system.platform_busy
            || self
                .system
                .platform_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(30))
        {
            return Task::none();
        }
        self.system.platform_busy = true;
        let backend = self.system.backend.clone();
        Task::perform(async move { backend.platform().await }, |platform| {
            Parent::System(Message::Platform(Box::new(platform)))
        })
    }
    /// Shows the page until platform detection establishes that its backend is unavailable.
    pub(super) fn offers(&self, feature: enzimos_shell::platform::Feature) -> bool {
        self.system
            .platform
            .as_ref()
            .is_none_or(|platform| platform.offers(feature))
    }
    pub(super) fn category_available(&self, category: Category) -> bool {
        enzimos_shell::platform::shows(self.system.platform.as_ref(), category.page())
    }
    pub(super) fn disk_unlock_shown(&self) -> bool {
        self.system.disk_unlock.applies()
    }
    /// Whether it is known if this computer has disk unlock settings.
    pub(super) fn disk_unlock_settled(&self) -> bool {
        self.system.disk_unlock.settled()
    }
    pub(super) fn disk_unlock_fell_back(&self) -> bool {
        self.system.disk_unlock.fell_back()
    }
    /// What manages the network where NetworkManager's page is hidden.
    pub(super) fn network_elsewhere(&self) -> Option<String> {
        let services = self.system.platform.as_ref()?.network_elsewhere()?;
        Some(if services.is_empty() {
            tr("shell-no-network-service-is-running").to_owned()
        } else {
            enzimos_shell::tr!("shell-managed-by", "arg0" => services.join(", "))
        })
    }
    /// Whether a catalog route is listed: its page and the setting itself.
    pub(super) fn route_shown(&self, entry: enzimos_shell::settings_catalog::Entry) -> bool {
        self.category_available(entry.category())
            && (entry.route != "keyboard/backlight" || self.keyboard_light.value.is_some())
            && self.local_ai_route_shown(entry.route)
            && (entry.route != "privacy-security/disk-unlock" || self.disk_unlock_shown())
            && ((entry.route == "display/brightness" && self.system.is_demo())
                || enzimos_shell::platform::shows(self.system.platform.as_ref(), entry.route))
    }
    /// Whether a launch request or search choice for `route` is refused:
    /// only once the platform is known to lack it, so a request that
    /// arrives before detection opens and is moved on when it finishes.
    pub(super) fn route_refused(&self, route: &str) -> bool {
        (self.system.platform.is_some() || route.split('/').next() == Some("googlebook"))
            && !enzimos_shell::platform::shows(self.system.platform.as_ref(), route)
    }
    pub(super) fn microphone_window_events(&self) -> iced::Subscription<Parent> {
        iced::window::events().filter_map(|(id, event)| {
            let focused = match event {
                iced::window::Event::Focused => true,
                iced::window::Event::Unfocused => false,
                _ => return None,
            };
            Some(Parent::System(Message::Microphone(
                sound::MicrophoneEvent::Focused(id, focused),
            )))
        })
    }
    pub(super) fn display_confirm_pending(&self) -> bool {
        self.system.display_confirm.is_some()
    }
    /// How often the settings tick runs: every second for a countdown, the
    /// sound levels (read every 2 s) or a backup setup that is waiting;
    /// static pages only need the 30 s platform availability check.
    pub(super) fn tick_period(&self) -> Duration {
        if self.display_confirm_pending()
            || self.shown_panel() == Some(Panel::Sound)
            || self.backup_setup_waiting()
        {
            Duration::from_secs(1)
        } else if matches!(
            self.page,
            Category::Windows
                | Category::Search
                | Category::Notifications
                | Category::Clipboard
                | Category::Capture
                | Category::Googlebook
                | Category::Input
                | Category::Controllers
                | Category::About
        ) || (self.page == Category::Appearance && !self.live_wallpaper_preview_visible())
        {
            Duration::from_secs(30)
        } else {
            Duration::from_secs(5)
        }
    }
    pub(super) fn system_tick(&mut self) -> Task<Parent> {
        if self
            .system
            .display_confirm
            .as_ref()
            .is_some_and(|confirm| Instant::now() >= confirm.deadline)
        {
            return self.system_message(Message::RevertDisplay);
        }
        Task::batch([
            self.backup_setup_tick(),
            self.read_system(false),
            self.detect_platform(),
        ])
    }
    pub(super) fn network_changed(&mut self) -> Task<Parent> {
        // A new state brings the sign-in notice back if it was dismissed.
        self.system.forms.portal_dismissed = false;
        self.read_system(true)
    }
    /// Reads the levels again, also when a read that may predate the change is still running.
    pub(super) fn audio_changed(&mut self) -> Task<Parent> {
        self.system.reread |= self.system.in_flight.is_some();
        self.read_system(true)
    }
    /// The system reading the open page shows.
    fn shown_panel(&self) -> Option<Panel> {
        if let Some(panel) = self.search_popup.panel() {
            return Some(panel);
        }
        if self
            .subpage()
            .is_some_and(|route| AGENT_PAGES.contains(&route))
        {
            return Some(Panel::Agents);
        }
        panel(self.page)
    }
    // A read of another page held the reader while this one waited; it
    // starts now instead of at the next tick.
    fn read_page_left_waiting(&mut self, finished: Panel) -> Task<Parent> {
        if self.shown_panel().is_some_and(|shown| shown != finished) {
            self.read_system(true)
        } else {
            Task::none()
        }
    }
    pub(super) fn read_system(&mut self, force: bool) -> Task<Parent> {
        if let Some(panel) = self.search_popup.panel() {
            return self.read_reading(panel, force);
        }
        if self.page == Category::Users {
            return Task::batch([
                self.read_users(),
                self.fingerprint_read(force),
                self.face_read(force),
                self.read_panel(force),
            ]);
        }
        if self.page == Category::Developer {
            return self.developer_read(force);
        }
        if self.page == Category::Phone {
            return self.phone_read(force);
        }
        if self.page == Category::Servers {
            return self.servers_read(force);
        }
        if self.page == Category::Accessibility {
            return self.screen_reader_read();
        }
        if self.page == Category::Thunderbolt {
            return self.thunderbolt_read(force);
        }
        if self.page == Category::Backups {
            let running = self.system.jobs.values().any(JobState::is_active);
            let space = if running {
                Task::none()
            } else {
                self.backup_space_read(force)
            };
            let files = if running {
                Task::none()
            } else {
                self.backup_files_read()
            };
            return Task::batch([space, files, self.read_panel(force)]);
        }
        if self.page == Category::Disks {
            return Task::batch([
                self.storage_load(),
                self.disks_read(force),
                self.read_panel(force),
            ]);
        }
        if self.page == Category::Ai {
            return Task::batch([
                self.assistant_read(),
                self.local_ai_read(),
                self.read_panel(force),
            ]);
        }
        if self.page == Category::Apps {
            return Task::batch([self.services_read(force), self.read_panel(force)]);
        }
        if self.page == Category::PrivacySecurity {
            return Task::batch([self.read_disk_unlock(force), self.read_panel(force)]);
        }
        let firmware = if self.page == Category::Updates {
            self.system.live.check_on_open = true;
            Task::batch([
                self.firmware_read(force),
                self.drivers_read(force),
                self.live_read(force),
            ])
        } else {
            Task::none()
        };
        if firmware.units() > 0 {
            return Task::batch([firmware, self.read_panel(force)]);
        }
        self.read_panel(force)
    }

    fn read_panel(&mut self, force: bool) -> Task<Parent> {
        if self.page == Category::Remote {
            let remote = self.remote_read(force);
            let mesh = self.mesh_read(force);
            return Task::batch([remote, mesh]);
        }
        if self.page == Category::Input {
            return Task::perform(
                async { enzimos_shell::controllers::touchpad_buttons_fixed() },
                |fixed| Parent::System(Message::TouchpadButtons(fixed)),
            );
        }
        if self.page == Category::Keyboard {
            let layouts = self.read_layouts();
            if layouts.units() > 0 {
                return layouts;
            }
        }
        self.shown_panel()
            .map_or_else(Task::none, |panel| self.read_reading(panel, force))
    }
    fn read_reading(&mut self, panel: Panel, force: bool) -> Task<Parent> {
        if panel == Panel::Safety
            && self
                .safety_now()
                .is_some_and(|safety| safety.running.is_some())
        {
            return self.backup_running_poll();
        }
        if panel == Panel::Safety
            && (self.backup_read_blocked(force)
                || self.system.jobs.values().any(JobState::is_active))
        {
            return Task::none();
        }
        let state = &mut self.system;
        let stale = match (state.read_at.get(&panel), refresh(panel)) {
            (None, _) => true,
            (Some(at), Some(every)) => at.elapsed() >= every,
            (Some(_), None) => false,
        };
        if state.in_flight.is_some() || state.busy || !state.queue.is_empty() || !(force || stale) {
            return Task::none();
        }
        state.in_flight = Some(panel);
        let backend = state.backend.clone();
        // One page's stuck backend must not hold every other page's reads.
        Task::perform(
            // Started on a worker, so no part of a read runs on the UI thread.
            async move {
                tokio::spawn(async move {
                    tokio::time::timeout(read_limit(panel), backend.read(panel)).await
                })
                .await
            },
            move |reading| {
                Parent::System(match reading {
                    Ok(Ok(reading)) => Message::Loaded(Box::new(reading)),
                    _ => Message::ReadTimedOut(panel),
                })
            },
        )
    }
    pub(super) fn system_message(&mut self, message: Message) -> Task<Parent> {
        match message {
            Message::DiskUnlock(event) => self.disk_unlock_event(event),
            Message::Microphone(event) => self.microphone_event(event),
            Message::BatteryRisk(action) => {
                self.menu = None;
                self.system.battery_risk = action;
                Task::none()
            }
            Message::MemoryRisk(asking) => {
                self.menu = None;
                self.system.memory_risk = asking;
                Task::none()
            }
            Message::AcceptMemoryRisk => {
                self.system.memory_risk = false;
                self.system_message(Message::Request(Request::MemoryPolicy {
                    mode: "off".into(),
                    risk_acknowledged: true,
                }))
            }
            Message::AcceptBatteryRisk => match self.system.battery_risk.take() {
                Some(action) => self.system_message(Message::Request(Request::CriticalBattery {
                    action,
                    risk_acknowledged: true,
                })),
                None => Task::none(),
            },
            Message::Platform(platform) => {
                self.system.platform_busy = false;
                self.system.platform_at = Some(Instant::now());
                self.system.platform = Some(*platform);
                self.refresh_search();
                if self
                    .highlighted
                    .is_some_and(|route| self.route_refused(route))
                {
                    self.highlighted = None;
                    self.reveal_pending = false;
                }
                if self.route_refused(self.page.page()) {
                    return self.update(Parent::Page(Category::Appearance));
                }
                self.read_disk_unlock(false)
            }
            Message::CheckUpdates => {
                if self.system.checking_updates || !self.system_writes() {
                    return Task::none();
                }
                self.system.checking_updates = true;
                self.system.update_check = None;
                let backend = self.system.backend.clone();
                Task::perform(async move { backend.check_updates().await }, |result| {
                    Parent::System(Message::UpdatesChecked(result))
                })
            }
            Message::UpdatesChecked(result) => {
                self.system.checking_updates = false;
                self.system.update_check = Some(result);
                self.system.read_at.remove(&Panel::Updates);
                self.system.reread |= self.system.in_flight.is_some();
                self.read_system(true)
            }
            Message::StartJob(job, review) => {
                if self.system.jobs.get(&job).is_some_and(JobState::is_active) {
                    return Task::none();
                }
                if self.system.deferred_job.is_some() {
                    self.error = Some(tr("shell-a-system-job-is-already-waiting-for-the-current-reading-wait-for-it-to-finis").into());
                    return Task::none();
                }
                let state = match job {
                    LongJob::InstallUpdates | LongJob::RetryRecovery | LongJob::RecoverUpdate => {
                        JobState::Preparing
                    }
                    LongJob::BackupNow => JobState::Running,
                };
                self.system.jobs.insert(job, state);
                if self.system.in_flight.is_some() || self.system.backups.listing {
                    self.system.deferred_job = Some((job, review));
                    Task::none()
                } else {
                    self.start_system_job(job, review)
                }
            }
            Message::UpdateJobPhase(job, phase) => {
                let Some(state) = self
                    .system
                    .jobs
                    .get_mut(&job)
                    .filter(|state| state.is_active())
                else {
                    return Task::none();
                };
                *state = match phase {
                    UpdateJobPhase::AwaitingApproval => JobState::AwaitingApproval,
                    UpdateJobPhase::Installing => JobState::Running,
                };
                Task::none()
            }
            Message::JobDone(job, result) => {
                let approval_refused = result.is_err()
                    && self.system.jobs.get(&job) == Some(&JobState::AwaitingApproval);
                if job == LongJob::RecoverUpdate
                    && result.is_ok()
                    && matches!(
                        self.system.jobs.get(&LongJob::InstallUpdates),
                        Some(JobState::Done(Err(_)))
                    )
                {
                    self.system.jobs.remove(&LongJob::InstallUpdates);
                }
                self.system.jobs.insert(job, JobState::Done(result));
                self.system.reread |= self.system.in_flight.is_some();
                let read = self.read_system(true);
                if approval_refused && self.page == Category::Updates {
                    Task::batch([
                        read,
                        iced::widget::operation::focus(format!("enzimos-job-{job:?}")),
                    ])
                } else {
                    read
                }
            }
            Message::ChooseWorldClock(zone) => {
                self.system.forms.clock_query = None;
                self.update(Parent::Change(
                    enzimos_shell::settings::Change::WorldClockAdd(zone),
                ))
            }
            Message::NightTime(from, event) => {
                use enzui_widgets::time_field::TimeFieldEvent;
                let draft = if from {
                    &mut self.system.night_drafts.0
                } else {
                    &mut self.system.night_drafts.1
                };
                match event {
                    TimeFieldEvent::Drafted(text) => {
                        *draft = Some(text);
                        Task::none()
                    }
                    TimeFieldEvent::Committed(time) => {
                        *draft = None;
                        self.system.night_error = None;
                        let minutes = (time.seconds_since_midnight() / 60) as u16;
                        let change = if from {
                            enzimos_shell::night_light::Change::From(minutes)
                        } else {
                            enzimos_shell::night_light::Change::To(minutes)
                        };
                        self.update(Parent::Change(enzimos_shell::settings::Change::NightLight(
                            change,
                        )))
                    }
                    TimeFieldEvent::Refused(_) => {
                        self.system.night_error = Some(self.time_example_hint());
                        Task::none()
                    }
                }
            }
            Message::Reboot => {
                let backend = self.system.backend.clone();
                Task::perform(async move { backend.reboot().await }, |result| {
                    Parent::System(Message::Applied(result))
                })
            }
            Message::ReadTimedOut(panel) => {
                self.system.in_flight = None;
                self.system.read_at.insert(panel, Instant::now());
                if !self.system.backups.listing
                    && let Some((job, review)) = self.system.deferred_job.take()
                {
                    return self.start_system_job(job, review);
                }
                self.read_page_left_waiting(panel)
            }
            Message::Loaded(mut reading) => {
                let panel = reading.panel();
                self.system.in_flight = None;
                if !self.system.busy && self.system.queue.is_empty() {
                    self.system.drafts.clear();
                    if panel == Panel::Sound && !self.system.reread {
                        self.system.microphone.route_changing = false;
                    }
                }
                // A busy backend's refusal keeps the last good page and is
                // read again at the next refresh.
                let refused = self
                    .system
                    .readings
                    .get(&panel)
                    .is_some_and(|previous| reading.refused_over(previous));
                if !refused {
                    self.system.read_at.insert(panel, Instant::now());
                    self.settle_interrupted_update(&reading);
                    if let Reading::Printers(printers) = &mut *reading
                        && let Some(Reading::Printers(previous)) = self.system.readings.get(&panel)
                    {
                        printers.keep_from(previous);
                    }
                    if let Reading::Safety(Backed::Ready(safety)) = &mut *reading
                        && let Some(previous) = self.safety_now()
                    {
                        safety.keep_from(&previous);
                    }
                    self.system.readings.insert(panel, *reading);
                }
                if !self.system.backups.listing
                    && let Some((job, review)) = self.system.deferred_job.take()
                {
                    return self.start_system_job(job, review);
                }
                if std::mem::take(&mut self.system.reread) {
                    return self.read_system(true);
                }
                if panel == Panel::Apps {
                    return Task::batch([
                        self.mark_new_access(),
                        self.resume_permissions(),
                        self.read_page_left_waiting(panel),
                    ]);
                }
                if panel == Panel::Safety {
                    let resume = self.backup_share_resume();
                    let lists = if refused {
                        Task::none()
                    } else {
                        self.read_backup_lists()
                    };
                    return Task::batch([
                        resume,
                        lists,
                        self.earlier_backups(),
                        self.read_page_left_waiting(panel),
                    ]);
                }
                self.read_page_left_waiting(panel)
            }
            Message::LayoutQuery(query) => {
                let opened = self.system.layout_query.is_none() && query.is_some();
                self.system.layout_query = query.map(|q| q.chars().take(64).collect());
                if opened {
                    iced::widget::operation::focus("keyboard-layout-search")
                } else {
                    Task::none()
                }
            }
            Message::Form(form) => self.form_message(form),
            Message::VpnProfileSelected(path) => {
                self.form_message(forms::Form::VpnPath(Some(path)))
            }
            Message::CertificateSelected(target, path) => {
                self.form_message(forms::Form::CertificateChosen(target, path))
            }
            Message::Pairing(Pairing::Ask(prompt)) => {
                // Informational codes replace each other; questions wait
                // their turn so none is dropped unanswered.
                self.system
                    .forms
                    .pair_prompts
                    .retain(enzimos_shell::system_settings::pairing::Prompt::needs_answer);
                self.system.forms.pair_prompts.push(prompt);
                Task::none()
            }
            Message::Pairing(Pairing::Answer(answer)) => {
                if let Some(index) = self
                    .system
                    .forms
                    .pair_prompts
                    .iter()
                    .position(enzimos_shell::system_settings::pairing::Prompt::needs_answer)
                {
                    self.system.forms.pair_prompts.remove(index).answer(answer);
                }
                self.system.forms.pin.clear();
                Task::none()
            }
            Message::Pairing(Pairing::Done(result)) => {
                self.system.forms.pair_prompts.clear();
                self.system_message(Message::Applied(result))
            }
            Message::SelectDisplay(name) => {
                self.system.display_selected = Some(name);
                Task::none()
            }
            Message::ParentalOpen(account) => {
                let uid = account.uid;
                self.system.parental = Some(ParentalEdit {
                    account: account.clone(),
                    apps: Vec::new(),
                    controls: None,
                    saving: false,
                    saved: None,
                });
                Task::perform(
                    async move {
                        let controls = enzimos_shell::parental::controls(&account).await?;
                        let apps = tokio::task::spawn_blocking(|| {
                            let refs = enzimos_shell::parental::flatpak_refs();
                            enzimos_shell::default_apps::launchable()
                                .into_iter()
                                .filter_map(|app| {
                                    Some((enzimos_shell::parental::key(&app, &refs)?, app))
                                })
                                .map(|(key, app)| (app, key))
                                .collect()
                        })
                        .await
                        .map_err(|_| tr("shell-apps-could-not-be-listed").to_owned())?;
                        Ok((controls, apps))
                    },
                    move |result| Parent::System(Message::ParentalLoaded(uid, result)),
                )
            }
            Message::ParentalLoaded(uid, result) => {
                if let Some(edit) = self
                    .system
                    .parental
                    .as_mut()
                    .filter(|edit| edit.account.uid == uid)
                {
                    match result {
                        Ok((controls, apps)) => {
                            edit.apps = apps;
                            edit.controls = Some(Ok(controls));
                        }
                        Err(error) => edit.controls = Some(Err(error)),
                    }
                }
                Task::none()
            }
            Message::ParentalApp(key, allowed) => {
                if let Some(Some(Ok(controls))) = self
                    .system
                    .parental
                    .as_mut()
                    .map(|edit| edit.controls.as_mut())
                {
                    let filter = &mut controls.filter;
                    let listed = allowed == filter.allowlist;
                    filter.entries.retain(|entry| *entry != key);
                    if listed {
                        filter.entries.push(key);
                    }
                }
                Task::none()
            }
            Message::ParentalInstalling(on) => {
                if let Some(Some(Ok(controls))) = self
                    .system
                    .parental
                    .as_mut()
                    .map(|edit| edit.controls.as_mut())
                {
                    controls.allow_installing = on;
                }
                Task::none()
            }
            Message::ParentalSave => {
                let Some(edit) = self.system.parental.as_mut().filter(|edit| !edit.saving) else {
                    return Task::none();
                };
                let Some(Ok(controls)) = edit.controls.clone() else {
                    return Task::none();
                };
                edit.saving = true;
                edit.saved = None;
                let account = edit.account.clone();
                let uid = account.uid;
                Task::perform(
                    async move { enzimos_shell::parental::set_controls(&account, &controls).await },
                    move |result| Parent::System(Message::ParentalSaved(uid, result)),
                )
            }
            Message::ParentalSaved(uid, result) => {
                // Another account's editor opened meanwhile is not marked
                // saved by this one's answer.
                if let Some(edit) = self
                    .system
                    .parental
                    .as_mut()
                    .filter(|edit| edit.account.uid == uid)
                {
                    edit.saving = false;
                    edit.saved = Some(result);
                }
                Task::none()
            }
            Message::ParentalClose => {
                self.system.parental = None;
                Task::none()
            }
            Message::DisplayDragStart => {
                let (Some(point), Some(Reading::Display(displays))) = (
                    self.system.display_pointer,
                    self.system.readings.get(&Panel::Display),
                ) else {
                    return Task::none();
                };
                if let Some(name) = display::tile_at(displays, point) {
                    self.system.display_selected = Some(name.clone());
                    self.system.display_drag = Some((name, Some(point), point));
                }
                Task::none()
            }
            Message::DisplayDragMove(point) => {
                self.system.display_pointer = Some(point);
                if let Some((_, _, to)) = &mut self.system.display_drag {
                    *to = point;
                }
                Task::none()
            }
            Message::DisplayDragEnd(drop) => {
                if !drop {
                    self.system.display_pointer = None;
                }
                let Some((name, Some(from), to)) = self.system.display_drag.take() else {
                    return Task::none();
                };
                let Some(Reading::Display(displays)) =
                    self.system.readings.get(&Panel::Display).cloned()
                else {
                    return Task::none();
                };
                match display::dropped_layout(&displays, &name, (to.x - from.x, to.y - from.y))
                    .filter(|_| drop)
                {
                    Some(layout) => self.request_display(layout),
                    None => Task::none(),
                }
            }
            Message::SetDisplay(change) => self.request_display(change),
            Message::KeepDisplay => {
                let (layout, reapply) = if let Some(confirm) = self.system.display_confirm.take() {
                    confirm.finish();
                    (self.display_layout(), None)
                } else if let Some(revert) = self.system.display_revert.take() {
                    // The countdown ended as Keep was clicked; the click still wins.
                    let layout = revert.keep();
                    (layout.clone(), Some(layout))
                } else {
                    // Nothing is waiting, so the shown layout was never confirmed.
                    return Task::none();
                };
                let save = match self.system.readings.get(&Panel::Display) {
                    Some(Reading::Display(d)) => {
                        let saved = enzimos_shell::system_settings::display::saved(d, &layout);
                        self.update(Parent::Change(enzimos_shell::settings::Change::Displays(
                            saved,
                        )))
                    }
                    _ => Task::none(),
                };
                match reapply {
                    Some(layout) => Task::batch([
                        save,
                        self.system_message(Message::Request(Request::Display(layout))),
                    ]),
                    None => save,
                }
            }
            Message::RevertDisplay => match self.system.display_confirm.take() {
                Some(confirm) => {
                    let revert = confirm.revert(self.display_layout());
                    let layout = revert.layout.clone();
                    if let Some(earlier) = self.system.display_revert.replace(revert) {
                        earlier.finished(true);
                    }
                    self.system_message(Message::Request(Request::RestoreDisplay(layout)))
                }
                None => Task::none(),
            },
            Message::SetLayouts(layouts) => {
                self.system.layout_query = None;
                self.update(Parent::Change(
                    enzimos_shell::settings::Change::KeyboardLayouts(layouts),
                ))
            }
            Message::Controllers(list) => {
                if let Some(test) = &self.system.controller_test
                    && !list.iter().any(|c| c.id == test.id && c.node == test.node)
                {
                    self.system.controller_test = None;
                }
                self.system.controllers = Some(list);
                Task::none()
            }
            Message::TestController(id) => {
                if id.is_some() && enzimos_shell::controller_vibration::has_pending_job() {
                    self.system.controller_notice =
                        Some(enzimos_shell::controller_vibration::STOPPING);
                    return Task::none();
                }
                self.system.controller_notice = None;
                self.system.controller_test = self
                    .can_test_controllers()
                    .then_some(id)
                    .flatten()
                    .and_then(|id| {
                        let node = self
                            .system
                            .controllers
                            .as_ref()?
                            .iter()
                            .find(|c| c.id == id)?
                            .node
                            .clone();
                        Some(controllers::Test::new(id, node))
                    });
                Task::none()
            }
            Message::ControllerInput(generation, input) => {
                if let Some(test) = self.system.controller_test.as_mut() {
                    test.apply(generation, input);
                }
                Task::none()
            }
            Message::VibrateController(generation) => self.controller_vibrate(generation),
            Message::ControllerVibration(generation, epoch, event) => {
                self.controller_vibration_event(generation, epoch, event);
                Task::none()
            }
            Message::ControllerSeat(state) => {
                self.system.controller_seat = state;
                if !self.can_test_controllers() {
                    self.system.controller_test = None;
                }
                Task::none()
            }
            Message::Developer(message) => self.developer_message(message),
            Message::Firmware(message) => self.firmware_message(message),
            Message::Drivers(message) => self.drivers_message(message),
            Message::Live(message) => self.live_message(message),
            Message::Thunderbolt(message) => self.thunderbolt_message(message),
            Message::Disks(message) => self.disks_message(message),
            Message::Fingerprint(message) => self.fingerprint_message(message),
            Message::Face(message) => self.face_message(message),
            Message::BackupSpace(message) => self.backup_space_message(message),
            Message::AboutDetails(open) => {
                self.system.about_details = open;
                Task::none()
            }
            Message::Location(mode) => {
                self.menu = None;
                if self.system.backend.demo {
                    self.system.location = mode;
                    return Task::none();
                }
                Task::perform(enzimos_shell::location::set(mode), move |result| {
                    Parent::System(Message::LocationSaved(mode, result))
                })
            }
            Message::LocationSaved(mode, result) => {
                match result {
                    Ok(()) => {
                        self.system.location = mode;
                        self.system.location_error = None;
                    }
                    Err(error) => self.system.location_error = Some(error),
                }
                Task::none()
            }
            Message::Remote(message) => self.remote_message(message),
            Message::Mesh(message) => self.mesh_message(message),
            Message::Phone(message) => self.phone_message(message),
            Message::Servers(message) => self.servers_message(message),
            Message::ScreenReader(message) => self.screen_reader_message(message),
            Message::Backups(message) => self.backups_message(message),
            Message::RefreshPanel => self.read_panel(true),
            Message::ShowAllWifi(all) => {
                self.system.all_wifi = all;
                Task::none()
            }
            Message::ShowAllVpns(all) => {
                self.system.all_vpns = all;
                Task::none()
            }
            Message::Layouts(layouts, system) => {
                self.system.layouts_loading = false;
                self.system.layouts = Some((layouts, system));
                self.system.sign_in = Some(enzimos_shell::desktop_preferences::system_keyboard());
                Task::none()
            }
            Message::TouchpadButtons(fixed) => {
                self.system.touchpad_buttons_fixed = fixed;
                Task::none()
            }
            Message::UseLayoutsAtSignIn => {
                if self.system.sign_in_busy {
                    return Task::none();
                }
                self.system.sign_in_busy = true;
                self.system.sign_in_error = None;
                let keyboard = self.settings.compositor.sign_in_keyboard();
                Task::perform(
                    async move {
                        enzimos_shell::desktop_preferences::set_sign_in_keyboard(&keyboard).await
                    },
                    |result| Parent::System(Message::SignInSaved(result)),
                )
            }
            Message::SignInSaved(result) => {
                self.system.sign_in_busy = false;
                self.system.sign_in_error = result.err().filter(|error| !error.is_empty());
                self.system.sign_in = Some(enzimos_shell::desktop_preferences::system_keyboard());
                // The computer's default layout may have changed with it.
                self.system.layouts_loading = true;
                Task::perform(
                    async { enzimos_shell::system_settings::keyboard_layouts() },
                    |(layouts, system)| Parent::System(Message::Layouts(layouts, system)),
                )
            }
            Message::Request(request) => {
                if self.closing {
                    return Task::none();
                }
                if !self.system.backend.allows(&request) {
                    self.error = Some(tr("shell-system-changes-are-off-in-this-preview").into());
                    return Task::none();
                }
                if matches!(request, Request::AudioDevice(_)) {
                    self.system.microphone.route_changing = true;
                }
                self.system.drafts.retain(|d| !d.same_slot(&request));
                self.system.drafts.push(request.clone());
                self.system.queue.retain(|q| !q.same_slot(&request));
                self.system.queue.push_back(request);
                self.apply_next_system()
            }
            Message::Applied(result) => {
                self.system.busy = false;
                let request = self.system.current.take();
                let handled = request
                    .as_ref()
                    .is_some_and(|request| self.finish_form(request, &result));
                if let Some(Request::RestoreDisplay(layout)) = &request
                    && self
                        .system
                        .display_revert
                        .as_ref()
                        .is_some_and(|revert| &revert.layout == layout)
                    && let Some(revert) = self.system.display_revert.take()
                {
                    revert.finished(result.is_ok());
                }
                if result.is_ok()
                    && !matches!(request, Some(Request::RestoreDisplay(_)))
                    && let Some((failed, error)) = &self.system.failure
                    && request
                        .as_ref()
                        .is_some_and(|request| request == failed || request.same_slot(failed)
                            // A paired device that did not connect is connected or removed later.
                            || matches!((request, failed),
                                (Request::BluetoothDevice(done, _) | Request::BluetoothRemove(done), Request::BluetoothPair(paired)) if done == paired))
                {
                    if self.error.as_ref() == Some(error) {
                        self.error = None;
                    }
                    self.system.failure = None;
                }
                if result.is_ok() && matches!(&request, Some(Request::PrinterAdd(_))) {
                    self.system.forms.printer_address = None;
                }
                let printer_search = result.is_ok()
                    && matches!(&request, Some(Request::Trust { trusted: true, .. }))
                    && self.page == Category::Printers;
                // Applying closes the editor along with its focused fields.
                let clock_set = result.is_ok() && matches!(&request, Some(Request::SetTime(_)));
                if let Err(error) = result {
                    // A rejected edit may follow an applied, unconfirmed one.
                    // Keep the independent guard armed until rollback succeeds.
                    let display = matches!(request, Some(Request::Display(_)));
                    self.system.queue.retain(|queued| {
                        matches!(queued, Request::RestoreDisplay(_))
                            || (!display && matches!(queued, Request::Display(_)))
                    });
                    if display && let Some(confirm) = self.system.display_confirm.take() {
                        let revert = confirm.revert(self.display_layout());
                        self.system
                            .queue
                            .push_front(Request::RestoreDisplay(revert.layout.clone()));
                        self.system.display_revert = Some(revert);
                    }
                    if !handled {
                        self.system.failure = request.map(|request| (request, error.clone()));
                        self.error = Some(error);
                    }
                    self.system.drafts.clear();
                }
                let next = if self.system.queue.is_empty() {
                    self.system.reread |= self.system.in_flight.is_some();
                    self.read_system(true)
                } else {
                    self.apply_next_system()
                };
                if printer_search {
                    Task::batch([next, self.form_message(forms::Form::SearchPrinters)])
                } else if clock_set {
                    Task::batch([
                        next,
                        iced::widget::operation::focus(iced::widget::Id::new(forms::CLOCK_CHANGE)),
                    ])
                } else {
                    next
                }
            }
        }
    }
    /// Resolves stale install progress when the idle backend reports an interrupted update.
    fn settle_interrupted_update(&mut self, reading: &Reading) {
        let Reading::Updates(enzimos_shell::system_settings::Backed::Ready(state)) = reading else {
            return;
        };
        use enzimos_shell::system_settings::enzimos::UpdateRecovery;
        if state.update_recovery == UpdateRecovery::None
            || state.rolling_update
                == Some(enzimos_shell::system_settings::enzimos::RollingUpdate::InProgress)
        {
            return;
        }
        if state.update_recovery != UpdateRecovery::BootFiles
            && self.system.jobs.get(&LongJob::InstallUpdates) == Some(&JobState::Running)
        {
            self.system.jobs.insert(
                LongJob::InstallUpdates,
                JobState::Done(Err(tr("shell-update-stopped-before-finishing").into())),
            );
        }
        if matches!(
            self.system.jobs.get(&LongJob::RecoverUpdate),
            Some(JobState::Done(Ok(_)))
        ) {
            self.system.jobs.remove(&LongJob::RecoverUpdate);
        }
    }
    fn start_system_job(&self, job: LongJob, review: Option<String>) -> Task<Parent> {
        let backend = self.system.backend.clone();
        Task::run(
            iced::stream::channel(4, async move |mut events| {
                use iced::futures::SinkExt as _;
                let result = backend
                    .long_job(job, review.as_deref(), |phase| {
                        let _ = events.try_send(Message::UpdateJobPhase(job, phase));
                    })
                    .await;
                use enzimos_shell::system_settings::LongJobOutcome;
                let review_changed = matches!(result, Ok(LongJobOutcome::ReviewChanged));
                let result = result.and_then(|outcome| match outcome {
                    LongJobOutcome::Completed(changed) => Ok(changed),
                    LongJobOutcome::ReviewChanged => {
                        Err(tr("shell-rolling-update-review-changed").into())
                    }
                });
                let _ = events.send(Message::JobDone(job, result)).await;
                if review_changed {
                    let _ = events.send(Message::CheckUpdates).await;
                }
            }),
            Parent::System,
        )
    }
    fn apply_next_system(&mut self) -> Task<Parent> {
        if self.system.busy {
            return Task::none();
        }
        let Some(request) = self.system.queue.pop_front() else {
            return Task::none();
        };
        self.system.busy = true;
        self.system.current = Some(request.clone());
        let backend = self.system.backend.clone();
        if let Request::BluetoothPair(address) = request {
            use iced::futures::SinkExt;
            let stream = iced::stream::channel(
                8,
                async move |mut events: iced::futures::channel::mpsc::Sender<Pairing>| {
                    let asks = std::sync::Mutex::new(events.clone());
                    let result = backend
                        .pair_device(&address, move |prompt| {
                            let _ = asks
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .try_send(Pairing::Ask(prompt));
                        })
                        .await;
                    let _ = events.send(Pairing::Done(result)).await;
                },
            );
            return Task::run(stream, |event| Parent::System(Message::Pairing(event)));
        }
        Task::perform(async move { backend.apply(&request).await }, |result| {
            Parent::System(Message::Applied(result))
        })
    }
    #[cfg(test)]
    pub(super) fn live_system_backend(&mut self) {
        self.system.backend.demo = false;
        self.system.backend.writes_allowed = true;
    }
    pub(super) fn system_backend(&self) -> SystemSettings {
        self.system.backend.clone()
    }
    pub(super) fn system_writes_allowed(&self) -> bool {
        self.system.backend.allows(&Request::Ntp(true))
    }
    pub(super) fn system_idle(&self) -> bool {
        !self.system.busy && self.system.queue.is_empty()
    }
    pub(super) fn current_system_request(&self) -> Option<&Request> {
        self.system.current.as_ref()
    }
    pub(super) fn store_system_reading(&mut self, mut reading: Reading) {
        let panel = reading.panel();
        if self
            .system
            .readings
            .get(&panel)
            .is_some_and(|previous| reading.refused_over(previous))
        {
            return;
        }
        if let Reading::Printers(printers) = &mut reading
            && let Some(Reading::Printers(previous)) = self.system.readings.get(&panel)
        {
            printers.keep_from(previous);
        }
        self.system.read_at.insert(panel, Instant::now());
        self.system.readings.insert(panel, reading);
    }
    pub(super) fn reading(&self, panel: Panel) -> Option<Reading> {
        let mut reading = self.system.readings.get(&panel)?.clone();
        for draft in &self.system.drafts {
            if !matches!(draft, Request::PrinterAdd(_)) {
                reading.apply(draft);
            }
        }
        Some(reading)
    }
    pub(super) fn unseen_access(
        &self,
    ) -> Option<&std::collections::BTreeMap<String, enzimos_shell::new_access::Unseen>> {
        match self.system.readings.get(&Panel::Apps)? {
            Reading::Apps(apps) => Some(&apps.permissions.new_access),
            _ => None,
        }
    }
    fn system_writes(&self) -> bool {
        self.system.backend.writes_allowed && self.controls_live()
    }
    fn request(request: Request) -> Parent {
        Parent::System(Message::Request(request))
    }
    fn read_only_notice(&self) -> Option<Element<'_, Parent>> {
        if self.system.backend.writes_allowed {
            return None;
        }
        Some(
            enz_banner(tr("shell-read-only-in-this-preview"))
                .body(tr("shell-you-are-seeing-this-computer-s-real-settings-changes-to-them-are-turned-off"))
                .tone(BannerTone::Info)
                .icon("eye")
                .id("system-read-only")
                .into_element(),
        )
    }
    fn demo_notice(&self) -> Option<Element<'_, Parent>> {
        let hardware = matches!(
            self.page,
            Category::Network
                | Category::Bluetooth
                | Category::Phone
                | Category::Display
                | Category::Sound
                | Category::Power
                | Category::Printers
                | Category::Thunderbolt
                | Category::Disks
                | Category::Updates
                | Category::About
        );
        self.system.backend.demo.then(|| {
            enz_banner(if hardware {
                tr("shell-sample-devices")
            } else {
                tr("shell-sample-data")
            })
                .body(if hardware {
                    tr("shell-this-page-shows-example-hardware-so-it-can-be-reviewed-without-it-nothing-he")
                } else {
                    tr("shell-this-page-shows-example-data")
                })
                .tone(BannerTone::Warning)
                .icon("flask-conical")
                .id("system-demo")
                .into_element()
        })
    }
    pub(super) fn caption<'a>(&self, text: impl Into<String>) -> Element<'a, Parent> {
        enz_text(text.into())
            .size(TextSize::Footnote)
            .muted_on(self.tokens().palette.surface)
            .into_element()
    }
    pub(super) fn loading_row<'a>(&self) -> Element<'a, Parent> {
        crate::settings_app::settings_row(tr("shell-checking"))
            .enabled(false)
            .into_element()
    }
    pub(super) fn info_row<'a>(
        &self,
        icon: &'a str,
        title: impl Into<String>,
        subtitle: impl Into<String>,
    ) -> Element<'a, Parent> {
        crate::settings_app::settings_row(title.into())
            .subtitle(subtitle.into())
            .icon(icon)
            .into_element()
    }
    fn property_row<'a>(
        &self,
        title: impl Into<String>,
        value: impl Into<String>,
    ) -> Element<'a, Parent> {
        let palette = self.tokens().palette;
        let row = crate::settings_app::settings_row_tokens();
        iced::widget::container(
            iced::widget::row![
                enz_text(title)
                    .no_wrap()
                    .into_element(),
                enz_text(value.into())
                    .muted_on(palette.surface)
                    .align(enzui_widgets::text::TextAlign::Right)
                    .width(iced::Length::Fill)
                    .into_element(),
            ]
            .spacing(24)
            .align_y(iced::Alignment::Center),
        )
        .padding([8.0, row.padding_x])
        .width(iced::Length::Fill)
        .into()
    }
    fn detail_row<'a>(&self, title: &'a str, value: impl Into<String>) -> Element<'a, Parent> {
        let palette = self.tokens().palette;
        iced::widget::container(
            iced::widget::row![
                enz_text(title)
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface)
                    .width(iced::Length::Fixed(140.0))
                    .into_element(),
                enz_text(value.into())
                    .size(TextSize::Footnote)
                    .single_line_elided()
                    .into_element(),
            ]
            .spacing(12),
        )
        .padding([4, 12])
        .into()
    }
    fn detail_row_owned<'a>(&self, title: String, value: String) -> Element<'a, Parent> {
        let palette = self.tokens().palette;
        iced::widget::container(
            iced::widget::row![
                enz_text(title)
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface)
                    .width(iced::Length::Fill)
                    .into_element(),
                enz_text(value).size(TextSize::Footnote).into_element(),
            ]
            .spacing(12),
        )
        .padding([4, 10])
        .into()
    }
    fn caption_row<'a>(&self, text: impl Into<String>) -> Element<'a, Parent> {
        iced::widget::container(self.caption(text))
            .padding([6, 12])
            .into()
    }
    fn status_badge<'a>(&self, label: &str, tone: BadgeTone) -> Element<'a, Parent> {
        enz_badge(label).tone(tone).into_element()
    }
    pub(super) fn system_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let mut body = body;
        if matches!(
            self.page,
            Category::Thunderbolt | Category::Developer
        ) && let Some(notice) = self.demo_notice()
        {
            body = body.push(notice);
        }
        if let Some(panel) = self.shown_panel() {
            if let Some(notice) = self.demo_notice() {
                body = body.push(notice);
            } else if !matches!(
                panel,
                Panel::Sound | Panel::About | Panel::Display | Panel::Agents | Panel::Apps
            ) && let Some(notice) = self.read_only_notice()
            {
                body = body.push(notice);
            }
        }
        match self.page {
            Category::Display => self.display_page(body),
            Category::Network => self.network_page(body),
            Category::Bluetooth => self.bluetooth_page(body),
            Category::Sound => self.sound_page(body),
            Category::Power => self.power_page(body),
            Category::Googlebook => body.push(self.googlebook_page()),
            Category::Printers => self.printers_page(body),
            Category::Thunderbolt => self.thunderbolt_page(body),
            Category::Disks => self.storage_page(body),
            Category::PrivacySecurity => self.privacy_page(body),
            Category::DateTime => self.datetime_page(body),
            Category::About => self.about_page(body),
            Category::Updates => self.updates_page(body),
            Category::Backups => self.safety_page(body),
            Category::Ai => self.ai_page(body),
            Category::Input => self.pointer_page(body),
            Category::Keyboard => self.keyboard_page(body),
            Category::Controllers => self.controllers_page(body),
            Category::Accessibility => self.accessibility_page(body),
            Category::Apps => self.apps_page(body),
            Category::Developer => self.developer_page(body),
            Category::Remote => self.remote_page(body),
            Category::Phone => self.phone_page(body),
            Category::Servers => self.servers_page(body),
            _ => body,
        }
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;
    use crate::settings_app::Store;

    fn app() -> (SettingsApp, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let app = SettingsApp::model(Store::at(directory.path().join("settings.json")).unwrap());
        (app, directory)
    }

    #[test]
    fn a_slow_backup_list_holds_up_only_jobs() {
        use enzimos_shell::system_settings::enzimos::{Lists, Safety};

        let (mut app, _directory) = app();
        app.page = Category::Backups;
        let page = || {
            let safety = Safety {
                lists_points: true,
                ..Safety::default()
            };
            Message::Loaded(Box::new(Reading::Safety(Backed::Ready(Box::new(safety)))))
        };
        let listed = || {
            Message::Backups(backups::BackupsMessage::Listed(Lists {
                points_busy: false,
                points: Some(Ok(Vec::new())),
                candidates: None,
            }))
        };
        let _ = app.system_message(page());
        assert!(app.system.backups.listing);
        assert!(app.system.in_flight.is_none(), "other pages can be read");
        assert!(
            app.safety_now()
                .is_some_and(|safety| safety.points.is_none())
        );
        let _ = app.system_message(Message::StartJob(LongJob::BackupNow, None));
        assert!(app.system.deferred_job.is_some());
        let _ = app.system_message(listed());
        assert!(app.system.deferred_job.is_none(), "the backup started");
        assert!(!app.system.backups.listing);

        let _ = app.system_message(page());
        assert!(
            app.safety_now()
                .is_some_and(|safety| safety.points.is_some()),
            "a refresh keeps the list on screen"
        );

        let _ = app.system_message(listed());
        let _ = app.system_message(Message::Backups(backups::BackupsMessage::Listed(Lists {
            points_busy: false,
            points: Some(Err("no answer".into())),
            candidates: None,
        })));
        let _ = app.system_message(Message::Backups(backups::BackupsMessage::ReadAgain));
        assert!(app.system.backups.listing, "trying again reads the list");
        assert!(
            app.safety_now()
                .is_some_and(|safety| safety.points_error.is_none())
        );
    }

    #[test]
    fn a_hidden_network_joins_with_the_chosen_security() {
        use enzimos_shell::system_settings::ServerCheck;
        use forms::{Form, Security};

        let join = |security: Security, fill: &[Form]| {
            let (mut app, _directory) = app();
            app.page = Category::Network;
            app.system.backend.writes_allowed = true;
            let _ = app.system_message(Message::Form(Form::Join(Some((String::new(), true)))));
            let _ = app.system_message(Message::Form(Form::JoinSsid("Lab".into())));
            let _ = app.system_message(Message::Form(Form::JoinPassword("correct horse".into())));
            let _ = app.system_message(Message::Form(Form::JoinSecurity(security)));
            for message in fill {
                let _ = app.system_message(Message::Form(message.clone()));
            }
            let _ = app.system_message(Message::Form(Form::JoinSubmit));
            app.system.current.take()
        };

        assert!(matches!(
            join(Security::Open, &[]),
            Some(Request::WifiJoin {
                password: None,
                enterprise: None,
                wpa3: false,
                hidden: true,
                ..
            })
        ));
        assert!(matches!(
            join(Security::Personal, &[]),
            Some(Request::WifiJoin {
                password: Some(_),
                enterprise: None,
                wpa3: false,
                ..
            })
        ));
        assert!(matches!(
            join(Security::Wpa3Personal, &[]),
            Some(Request::WifiJoin {
                password: Some(_),
                enterprise: None,
                wpa3: true,
                ..
            })
        ));
        use enzimos_shell::system_settings::{Eap, InnerAuth, WiredField};
        let account = [
            Form::JoinIdentity("alice".into()),
            Form::JoinDomain("radius.example.org".into()),
        ];
        let submit = |extra: &[Form]| join(Security::Enterprise, &[&account[..], extra].concat());
        assert!(matches!(
            submit(&[Form::JoinEap(Eap::Ttls), Form::JoinInner(InnerAuth::Pap)]),
            Some(Request::WifiJoin { enterprise: Some(e), password: Some(_), .. })
                if e.eap == Eap::Ttls && e.inner == InnerAuth::Pap
        ));
        assert!(submit(&[Form::JoinEap(Eap::Tls)]).is_none());
        assert!(matches!(
            submit(&[
                Form::JoinEap(Eap::Tls),
                Form::JoinFile(WiredField::ClientCert, "client.pem".into()),
                Form::JoinFile(WiredField::PrivateKey, "client.key".into()),
            ]),
            Some(Request::WifiJoin { enterprise: Some(e), password: None, .. })
                if e.eap == Eap::Tls && e.client_cert == "client.pem" && e.private_key == "client.key"
        ));
        let enterprise = join(
            Security::Enterprise,
            &[
                Form::JoinIdentity("alice".into()),
                Form::JoinDomain("radius.example.org".into()),
            ],
        );
        assert!(matches!(
            enterprise,
            Some(Request::WifiJoin { ssid, hidden: true, wpa3: false, enterprise: Some(e), .. })
                if ssid == "Lab"
                    && e.identity == "alice"
                    && e.server == ServerCheck::Domain("radius.example.org".into())
        ));
    }
}
