use crate::shell_style::ShellStyle;
use enzimos_shell::i18n::tr;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]

pub enum BarEdge {
    #[default]
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarEdge {
    #[default]
    Left,
    Right,
}

impl BarEdge {
    pub const ALL: [Self; 2] = [Self::Top, Self::Bottom];
    pub fn label(self) -> &'static str {
        match self {
            Self::Top => tr("shell-top"),
            Self::Bottom => tr("shell-bottom"),
        }
    }
}

/// The screen corner the assistant's button and panel use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssistantCorner {
    #[default]
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

impl AssistantCorner {
    pub const ALL: [Self; 4] = [
        Self::BottomRight,
        Self::BottomLeft,
        Self::TopRight,
        Self::TopLeft,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::BottomRight => tr("shell-bottom-right"),
            Self::BottomLeft => tr("shell-bottom-left"),
            Self::TopRight => tr("shell-top-right"),
            Self::TopLeft => tr("shell-top-left"),
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::BottomRight => "bottom_right",
            Self::BottomLeft => "bottom_left",
            Self::TopRight => "top_right",
            Self::TopLeft => "top_left",
        }
    }
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|corner| corner.key() == key)
    }
    pub fn bottom(self) -> bool {
        matches!(self, Self::BottomRight | Self::BottomLeft)
    }
    pub fn right(self) -> bool {
        matches!(self, Self::BottomRight | Self::TopRight)
    }
}

/// Where the Assistant's button lives: in its screen corner or in the bar.
/// Never both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssistantEntry {
    /// In its corner, or in the bar when the bar is on that edge.
    #[default]
    Automatic,
    Corner,
    Bar,
}

impl AssistantEntry {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::Corner, Self::Bar];
    pub fn label(self, style: ShellStyle) -> &'static str {
        match (self, style) {
            (Self::Automatic, _) => tr("shell-automatic"),
            (Self::Corner, ShellStyle::Frame) => tr("shell-assistant-entry-frame"),
            (Self::Corner, ShellStyle::Islands) => tr("shell-assistant-entry-corner"),
            (Self::Bar, _) => tr("shell-assistant-entry-bar"),
        }
    }
}

/// Where the Assistant's chat opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssistantPlace {
    #[default]
    Corner,
    Bar,
}

impl AssistantPlace {
    pub const ALL: [Self; 2] = [Self::Corner, Self::Bar];
    pub fn label(self) -> &'static str {
        match self {
            Self::Corner => tr("shell-assistant-place-corner"),
            Self::Bar => tr("shell-assistant-place-bar"),
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Corner => "corner",
            Self::Bar => "ask_bar",
        }
    }
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|place| place.key() == key)
    }
}

impl SidebarEdge {
    pub const ALL: [Self; 2] = [Self::Left, Self::Right];
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => tr("shell-left"),
            Self::Right => tr("shell-right"),
        }
    }
}
