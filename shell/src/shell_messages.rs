//! Desktop messages and their shared payloads.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SidebarConfiguration {
    pub(super) side: SidebarEdge,
    pub(super) bar: BarEdge,
    pub(super) metrics: Metrics,
    pub(super) motion: enzimos_shell::motion::Policy,
    // Sidebar options participate in the configuration key so standalone changes reach the
    // compositor.
    pub(super) enabled: bool,
    pub(super) behavior: enzimos_shell::sidebar_preferences::Preferences,
    pub(super) pin_scope: enzimos_shell::sidebar_preferences::PinScope,
    pub(super) dock_shares_edge: bool,
}

#[derive(Debug, Clone)]
pub(super) enum Message {
    Dock(dock_ui::Event),
    ApplicationSurface(plugin_applications::Event),
    QuickSearch(quick_search::Message),
    Connectivity(enzimos_shell::network_connectivity::Connectivity),
    Controllers(u64, Vec<enzimos_shell::controllers::Controller>),
    ControllerNotified(Result<(), String>),
    PluginStopNotified(Result<(), String>),
    Assistant(assistant::Message),
    Notification(notification_panel::Message),
    Activity(shell_activity::ActivityMessage),
    Command(enzimos_shell::commands::Command),
    OverviewSwipe(enzimos_shell::commands::OverviewSwipe),
    ShortcutOverlay(shortcut_overlay::Message),
    KeyboardLight(enzimos_shell::keyboard_light::Message),
    Osd(shell_osd::OsdMessage),
    Dictation(shell_dictation::Event),
    GlassBound(
        window::Id,
        Result<enzimos_shell::surface_input::SurfaceInput, String>,
    ),
    // Backdrop measurement or adaptive-ink animation wake.
    GlassBackdrop(bool),
    Media(shell_media::MediaMessage),
    Live(crate::shell_activity::LiveMessage),
    LightBarTick,
    LightBarPower(shell_light_bar::power::Event),
    LightBarPeak(u64, (u8, [u8; 3])),
    LightBarRetry,
    LightBarDone(
        u64,
        enzimos_shell::googlebook_light_bar::Command,
        Result<enzimos_shell::googlebook_light_bar::Outcome, String>,
    ),
    Switcher(shell_switcher::SwitcherMessage),
    Spread(window_spread::SpreadMessage),
    Emoji(shell_emoji::EmojiMessage),
    RemoveApp(crate::shell_remove_app::Message),
    ClipboardPanel(crate::clipboard_panel::Message),
    ClipboardPicker(crate::clipboard_panel::picker::Message),
    Writing(shell_writing::WritingMessage),
    Capture(shell_capture::CaptureMessage),
    Osk(shell_osk::OskMessage),
    Clock(shell_clock::ClockMessage),
    ToggleOsk,
    EmojiKey(window::Id, iced::keyboard::Key),
    /// Ctrl plus a letter in a capture overlay.
    CaptureShortcut(window::Id, char),
    BatteryWarned(Result<(), String>),
    ThermalWarningFailed(String),
    BackupCheck,
    BackupChecked(Result<(), String>),
    NoticePosted(Result<(), String>),
    InputMethodApplied(Result<(), String>),
    Drive(enzimos_shell::drives::Event),
    Privacy(enzimos_shell::privacy::Usage),
    CompositorCapture(bool),
    PrivatePreviewSlot(String, iced::Rectangle),
    PrivatePreviewPrepared(Result<iced::Rectangle, String>),
    PrivatePreviewCheckFullscreen,
    PrivatePreviewFullscreen(bool),
    PrivatePreviewPressed(iced::window::Id),
    RecordingTick,
    DiskChecked(std::time::Instant, bool),
    RecordOutput(Result<String, String>),
    StopRecording,
    RecordingSaved(enzimos_shell::recording::Ending),
    RecordingStarted(Result<enzimos_shell::recording::Started, String>),
    DriveOpened(Result<(), String>),
    Plugin(plugin_panel::Message),
    Tick,
    /// The remote-sharing grant folder changed.
    SharingChanged,
    SettingsTick,
    SidebarAction(enzimos_shell::sidebar::Action),
    SidebarScroll(f32),
    SidebarRead(
        Option<SidebarConfiguration>,
        Result<enzimos_shell::sidebar::Snapshot, String>,
    ),
    DesktopsRead(u64, Result<enzimos_shell::workspaces::Desktops, String>),
    DesktopWheel(iced::mouse::ScrollDelta),
    DesktopChanged,
    DesktopUpdated,
    ToggleOverview,
    OverviewHidden(window::Id),
    OverviewAnchor(u64, Option<iced::Rectangle>),
    LauncherAnchor(u64, Option<iced::Rectangle>),
    LauncherPrepared(
        u64,
        Result<(ControlGeometry, Vec<shell_chrome::LauncherApp>), String>,
    ),
    LauncherHidden(window::Id),
    LauncherFocusChecked(window::Id, u64, bool),
    ControlsHidden(window::Id),
    DismissRegions,
    DismissBarRegions,
    RegionInterior,
    OverviewPrepared(u64, Result<ControlGeometry, String>),
    PreviewsReady(
        u64,
        u64,
        Result<Vec<enzimos_shell::previews::Preview>, String>,
        Vec<iced::widget::image::Allocation>,
    ),
    /// The windows settled since previews were last wanted (see
    /// `start_previews`); carries the wait it ends.
    PreviewsDue(u64),
    OverviewFrame(window::Id),
    OverviewRevealCheck(u64),
    SelectDesktop(u32),
    FrameStopped(Result<(), String>),
    OutputsChecked(enzimos_shell::compositor::OutputChange),
    /// The chrome has faded out for an announced scale change.
    RescaleHidden(u64),
    /// Keeps the compositor drawing until an announced change is applied.
    RescaleFrames(u64),
    /// Checks whether the output has settled after a scale change.
    RescaleSettle(u64),
    /// The output after a scale change, and whether the compositor has
    /// settled it.
    RescaleChecked(u64, enzimos_shell::compositor::OutputChange, bool),
    /// An announced scale change has taken too long: the chrome comes back.
    RescaleLimit(u64),
    Tiling(bool),
    TilingDefault(bool),
    TilingFollowDefault,
    ControlMenuOpen(enzimos_shell::settings::QuickAction, iced::Point),
    ControlMenu(enzui_widgets::context_menu_host::ContextMenuEvent),
    Tray(crate::shell_tray::TrayMessage),
    QuickSetting(SettingChange),
    SwitchLayout(Option<usize>),
    LayoutSwitched(Result<(), String>),
    ToggleAccessibility,
    ScreenReader,
    ScreenReaderState(Result<(), String>, Option<bool>),
    ReduceMotion(bool),
    ShowLauncher,
    HideLauncher,
    Search(String),
    Launch(enzimos_shell::search::AppTarget),
    SettingsPage(&'static str),
    SettingsPlugin(String),
    PanelActionReady(u64, Box<Message>),
    Launched(u64, Option<window::Id>, Result<(), String>),
    ToggleTheme,
    ToggleControls,
    TogglePowerMenu,
    WarmControls,
    ControlsWarmed(window::Id),
    ControlsFrame(window::Id),
    ControlsWarmMeasured(window::Id, Option<iced::Size>),
    ControlsWarmHidden(window::Id),
    ControlsPrepared(u64, Result<ControlGeometry, String>),
    ControlsReflowed(u64, Result<ControlGeometry, String>),
    ControlsAnchor(u64, Option<iced::Rectangle>),
    SettingsShortcutReady(Result<bool, String>),
    SettingsLaunched(u64, Result<(), String>),
    DragMaximizeReady(Result<(), String>),
    TitleBarThemeApplied(Result<(), String>),
    CompositorConfigReloaded,
    ControlConnections(super::control_center::connections::Event),
    RefreshAudioDevices,
    AudioDevices(u64, Result<enzimos_shell::audio_devices::Devices, String>),
    SystemAction(Action),
    Idle(enzimos_shell::idle::Config, enzimos_shell::idle::Notice),
    IdleInhibited(Result<bool, String>),
    StayAwake(bool),
    PowerPolicy(String),
    ActionFinished(Action, Result<(), String>),
    SystemRefreshed(u64, u64, u64, Option<Action>, Option<SystemSnapshot>),
    Volume(f32),
    /// An app's playback level from its slider in the sound details.
    AppVolume(String, f32),
    AppMute(String, bool),
    AppAudioApplied(String),
    Brightness(f32),
    Confirm(Action),
    Inhibitors(Action, Vec<enzimos_shell::inhibitors::Inhibitor>),
    ControlDetails(Option<enzimos_shell::settings::QuickAction>),
    ControlSettings,
    CancelConfirm,
    ShowPower,
    SwitchUserAvailable(bool),
    Crashes(Option<Vec<enzimos_shell::crash_reports::Report>>),
    SessionApps(Result<(), String>),
    Mirrored(bool, Result<(), String>),
    ParentalFilter(Option<enzimos_shell::parental::AppFilter>),
    ScreenTimeRecorded(Result<(), String>),
    LockFinished(Result<(), String>),
    FocusReturned(Result<(), String>),
    OverviewBackdrop(Result<(), String>),
    CrashNotified(Result<(), String>),
    SwitchUser,
    SwitchedUser(Result<(), String>),
    Screenshot,
    CaptureScreenshot,
    /// Start or stop a hands-free dictation take, once the panel has closed
    /// and the window being typed in has focus again.
    Dictate,
    ToggleDictation,
    SettingsLoaded(u64, Result<Settings, String>),
    SettingsSaved(Result<Settings, String>),
    CheckHdr,
    HdrChecked(bool),
    DesktopPreferencesApplied(
        enzimos_shell::desktop_preferences::HdrSafety,
        enzimos_shell::desktop_preferences::CompositorPreferences,
        Result<(), String>,
    ),
    BarApplied(BarEdge, Metrics, Result<ControlGeometry, String>),
    SecondaryBarsReady(Result<Vec<ControlGeometry>, String>),
    BarStyleHidden,
    /// The frame fades while the shell changes style.
    FrameFadeTick,
    /// The rail's compositor fade takes its next step.
    RailAlphaTick,
    /// The rail's surface for its compositor fade.
    RailAlphaSurface(
        iced::window::Id,
        Result<enzimos_shell::surface_input::SurfaceInput, String>,
    ),
    Refreshed(Result<Snapshot, String>),
    SidebarSurfaceReady(
        window::Id,
        Result<enzimos_shell::surface_input::SurfaceInput, String>,
    ),
    BarGlassReady(Result<enzimos_shell::surface_input::SurfaceInput, String>),
    SurfaceInputReady(
        window::Id,
        Result<enzimos_shell::surface_input::SurfaceInput, String>,
    ),
    FocusSidebar(window::Id),
    BarGeometry(u64, u64, enzimos_shell::bar_geometry::BarGeometry),
    BarRegionsApplied(u64, u64, Result<(), String>),
    ControlBodyMeasured(window::Id, ControlBodyKey, Option<iced::Size>),
    ControlBodyRetry,
    SettingsChanged,
    Opened(window::Id),
    Window(window::Id, window::Event),
    Escape(window::Id),
    PanelFocusDue(window::Id),
    AssistantLeft(window::Id, Option<(f64, f64)>),
    Renderer(String, String),
}

#[derive(Debug, Clone)]
pub(super) enum Request {
    DesktopModes(bool, std::collections::BTreeMap<u32, bool>),
}

#[derive(Default)]
pub(super) struct SetupErrors {
    pub(super) settings: Option<String>,
    pub(super) lock: Option<String>,
    pub(super) bar: Option<String>,
    pub(super) preferences: Option<String>,
    pub(super) shortcut: Option<String>,
    pub(super) sidebar: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ControlBodyKey {
    pub(super) generation: u64,
    pub(super) width: f32,
}
impl SetupErrors {
    pub(super) fn message(&self) -> Option<&str> {
        self.lock
            .as_deref()
            .or(self.bar.as_deref())
            .or(self.preferences.as_deref())
            .or(self.settings.as_deref())
            .or(self.shortcut.as_deref())
            .or(self.sidebar.as_deref())
    }
}
