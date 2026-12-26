use enzimos_shell::i18n::tr;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum QuickAction {
    Network,
    Bluetooth,
    Appearance,
    Tiling,
    Volume,
    Brightness,
    Dnd,
    Screenshot,
    Lock,
    Power,
    NightLight,
    PowerMode,
    Keyboard,
    Drives,
    GameMode,
    Dictation,
    Phone,
    StayAwake,
}
impl QuickAction {
    pub const ALL: [Self; 18] = [
        Self::Network,
        Self::Bluetooth,
        Self::Phone,
        Self::Appearance,
        Self::Tiling,
        Self::Volume,
        Self::Brightness,
        Self::Dnd,
        Self::Screenshot,
        Self::Lock,
        Self::Power,
        Self::StayAwake,
        Self::NightLight,
        Self::PowerMode,
        Self::Keyboard,
        Self::Drives,
        Self::GameMode,
        Self::Dictation,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Bluetooth => "bluetooth",
            Self::Appearance => "appearance",
            Self::Tiling => "tiling",
            Self::Volume => "volume",
            Self::Brightness => "brightness",
            Self::Dnd => "dnd",
            Self::Screenshot => "screenshot",
            Self::Lock => "lock",
            Self::Power => "power",
            Self::NightLight => "night_light",
            Self::PowerMode => "power_mode",
            Self::Keyboard => "keyboard",
            Self::Drives => "drives",
            Self::GameMode => "game_mode",
            Self::Dictation => "dictation",
            Self::Phone => "phone",
            Self::StayAwake => "stay_awake",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Network => tr("shell-network"),
            Self::Bluetooth => tr("shell-bluetooth"),
            Self::Appearance => tr("shell-dark-mode"),
            Self::Tiling => tr("shell-tiling"),
            Self::Volume => tr("shell-volume-and-mute"),
            Self::Brightness => tr("shell-brightness"),
            Self::Dnd => tr("shell-do-not-disturb"),
            Self::Screenshot => tr("shell-screenshot"),
            Self::Lock => tr("shell-lock"),
            Self::Power => tr("shell-power-menu"),
            Self::NightLight => tr("shell-night-light"),
            Self::PowerMode => tr("shell-power-mode"),
            Self::Keyboard => tr("shell-keyboard"),
            Self::Drives => tr("shell-drives"),
            Self::GameMode => tr("shell-game-mode"),
            Self::Dictation => tr("shell-dictation"),
            Self::Phone => tr("shell-phone-link"),
            Self::StayAwake => tr("shell-stay-awake"),
        }
    }
    /// A shorter label for a tile too small for the full one, in the languages
    /// that have one.
    pub fn short_label(self) -> Option<&'static str> {
        crate::i18n::tr_own(match self {
            Self::Bluetooth => "shell-bluetooth-short",
            Self::Appearance => "shell-dark-mode-short",
            Self::Brightness => "shell-brightness-short",
            Self::Dnd => "shell-do-not-disturb-short",
            Self::Screenshot => "shell-screenshot-short",
            Self::Power => "shell-power-menu-short",
            Self::NightLight => "shell-night-light-short",
            Self::PowerMode => "shell-power-mode-short",
            Self::Keyboard => "shell-keyboard-short",
            Self::GameMode => "shell-game-mode-short",
            Self::Dictation => "shell-dictation-short",
            Self::Phone => "shell-phone-link-short",
            Self::StayAwake => "shell-stay-awake-short",
            Self::Network | Self::Tiling | Self::Volume | Self::Lock | Self::Drives => {
                return None;
            }
        })
    }
    pub(super) fn bit(self) -> u32 {
        1 << (self as u32)
    }
}
