//! Compositor binding commands received as enzui-command events.
//! Any process with this user's hyprctl access can emit them.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MicrophoneMute,
    BrightnessUp,
    BrightnessDown,
    KeyboardLightToggle,
    KeyboardLightUp,
    KeyboardLightDown,
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
    MediaStop,
    SwitchNext,
    SwitchPrevious,
    SwitchAppNext,
    SwitchCommit,
    SwitchCancel,
    SwitchState,
    EmojiPicker,
    Clipboard,
    WritingTools,
    Assistant,
    Overview,
    WindowSpread,
    Shortcuts,
    ShowShortcuts,
    Search,
    Launcher,
    Controls,
    Settings,
    DesktopLayout,
    Dock,
    FocusDock,
    Notifications,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Record,
    Keyboard,
    Capture,
    ScreenshotScreen,
    ScreenshotWindow,
    Lock,
    PowerMenu,
    /// A left press anywhere (a non-consuming compositor bind); the click
    /// itself still reaches whatever is under the pointer.
    PointerPress,
    /// The user left the panel the compositor watches; see `watch_panel_leave`.
    PanelLeft,
    /// Settings is about to change a display's scale: the shell hides its
    /// chrome first and answers once it is hidden.
    OutputRescaling,
    /// Settings has applied that change, or failed to.
    OutputRescaled,
    /// Settings turned on sharing with the login screen.
    PublishLoginAppearance,
    /// Settings closed before the service confirmed that sharing is off.
    StopLoginSharing,
    /// Super was pressed and released alone on a floating desktop.
    Activities,
    /// Super was pressed and released alone on a tiling desktop, where the
    /// overview has no window spread.
    ActivitiesSearch,
    ShowActivities,
    DismissActivities,
}

impl Command {
    const ALL: [(Self, &'static str); 55] = [
        (Self::VolumeUp, "volume-up"),
        (Self::VolumeDown, "volume-down"),
        (Self::VolumeMute, "volume-mute"),
        (Self::MicrophoneMute, "microphone-mute"),
        (Self::BrightnessUp, "brightness-up"),
        (Self::BrightnessDown, "brightness-down"),
        (Self::KeyboardLightToggle, "keyboard-light-toggle"),
        (Self::KeyboardLightUp, "keyboard-light-up"),
        (Self::KeyboardLightDown, "keyboard-light-down"),
        (Self::MediaPlayPause, "media-play-pause"),
        (Self::MediaNext, "media-next"),
        (Self::MediaPrevious, "media-previous"),
        (Self::MediaStop, "media-stop"),
        (Self::SwitchNext, "switch-next"),
        (Self::SwitchPrevious, "switch-previous"),
        (Self::SwitchAppNext, "switch-app-next"),
        (Self::SwitchCommit, "switch-commit"),
        (Self::SwitchCancel, "switch-cancel"),
        (Self::SwitchState, "switch-state"),
        (Self::EmojiPicker, "emoji-picker"),
        (Self::Clipboard, "clipboard"),
        (Self::WritingTools, "writing-tools"),
        (Self::Assistant, "assistant"),
        (Self::Overview, "overview"),
        (Self::WindowSpread, "window-spread"),
        (Self::Shortcuts, "shortcuts"),
        (Self::ShowShortcuts, "show-shortcuts"),
        (Self::Search, "search"),
        (Self::Launcher, "launcher"),
        (Self::Controls, "controls"),
        (Self::Settings, "settings"),
        (Self::DesktopLayout, "desktop-layout"),
        (Self::Dock, "dock"),
        (Self::FocusDock, "focus-dock"),
        (Self::Notifications, "notifications"),
        (Self::ZoomIn, "zoom-in"),
        (Self::ZoomOut, "zoom-out"),
        (Self::ZoomReset, "zoom-reset"),
        (Self::Record, "record"),
        (Self::Keyboard, "keyboard"),
        (Self::Capture, "capture"),
        (Self::ScreenshotScreen, "screenshot-screen"),
        (Self::ScreenshotWindow, "screenshot-window"),
        (Self::Lock, "lock"),
        (Self::PowerMenu, "power-menu"),
        (Self::PointerPress, "pointer-press"),
        (Self::PanelLeft, "panel-left"),
        (Self::OutputRescaling, "output-rescaling"),
        (Self::OutputRescaled, "output-rescaled"),
        (Self::PublishLoginAppearance, "publish-login-appearance"),
        (Self::StopLoginSharing, "stop-login-sharing"),
        (Self::Activities, "activities"),
        (Self::ActivitiesSearch, "activities-search"),
        (Self::ShowActivities, "show-activities"),
        (Self::DismissActivities, "dismiss-activities"),
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(command, _)| *command == self)
            .map_or("", |(_, name)| name)
    }

    /// The command an event line names: `custom>>enzui-command:NAME`.
    #[must_use]
    pub fn parse(line: &[u8]) -> Option<Self> {
        let line = std::str::from_utf8(line).ok()?.trim_end();
        let name = line.strip_prefix("custom>>enzui-command:")?;
        Self::ALL
            .iter()
            .find(|(_, known)| *known == name)
            .map(|(command, _)| *command)
    }
}

/// A vertical three-finger swipe from the compositor's gesture bindings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverviewSwipe {
    /// Motion crossed the compositor's axis-lock threshold.
    Begin {
        /// An upward swipe requests opening.
        opening: bool,
    },
    /// Signed travel toward the requested endpoint, clamped to the unit interval.
    Update(f32),
    /// The fingers lifted or the compositor cancelled the gesture.
    End {
        /// Travel in the unit interval.
        progress: f32,
        /// Release velocity in progress units per second toward the requested endpoint.
        velocity: f32,
        /// An interrupted gesture returns to its original endpoint.
        cancelled: bool,
    },
    /// Gesture reporting was interrupted by a settings change or disconnect.
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeContact {
    Enter,
    Leave,
    Tap,
    /// A window now lies over the Assistant's resting button.
    Covered,
    /// The desktop around the Assistant's button is free again.
    Clear,
}

/// A button of the dictation indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictationButton {
    Cancel,
    Done,
    Undo,
}

impl DictationButton {
    /// The name the compositor reports it by.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::Done => "done",
            Self::Undo => "undo",
        }
    }

    fn parse(name: &str) -> Option<Option<Self>> {
        if name.is_empty() {
            return Some(None);
        }
        [Self::Cancel, Self::Done, Self::Undo]
            .into_iter()
            .find(|button| button.name() == name)
            .map(Some)
    }
}

/// What the pointer or a finger does on the dictation indicator, which never takes the keyboard.
/// Beside its buttons there is no button to name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictationContact {
    Out,
    Over(Option<DictationButton>),
    Click(DictationButton),
    Tap(Option<DictationButton>),
}

/// Input from the compositor's event socket.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// A discrete compositor binding.
    Command(Command),
    /// A sample from the overview swipe.
    OverviewSwipe(OverviewSwipe),
    /// Active and adjacent workspace IDs and signed travel in ten-thousandths of an output.
    SpreadPosition(i64, i64, i32),
    AssistantEdge(EdgeContact),
    DockEdge(EdgeContact),
    Dictation(DictationContact),
    /// A middle click asked for the selected text; the compositor waits for the answer to
    /// this number.
    MiddleClickPaste(u32),
}

impl Event {
    fn parse(line: &[u8]) -> Option<Self> {
        if let Some(command) = Command::parse(line) {
            return Some(Self::Command(command));
        }
        let text = std::str::from_utf8(line).ok()?.trim_end();
        if let Some((edge, contact)) = text
            .strip_prefix("custom>>enzui-edge:")
            .and_then(|sample| sample.split_once(':'))
        {
            let contact = match contact {
                "enter" => EdgeContact::Enter,
                "leave" => EdgeContact::Leave,
                "tap" => EdgeContact::Tap,
                "covered" => EdgeContact::Covered,
                "clear" => EdgeContact::Clear,
                _ => return None,
            };
            return match edge {
                "assistant" => Some(Self::AssistantEdge(contact)),
                "dock" => Some(Self::DockEdge(contact)),
                _ => None,
            };
        }
        if let Some(contact) = text.strip_prefix("custom>>enzui-press:") {
            let (phase, name) = contact.split_once(':').unwrap_or((contact, ""));
            let button = DictationButton::parse(name)?;
            return Some(Self::Dictation(match phase {
                "out" => DictationContact::Out,
                "over" => DictationContact::Over(button),
                "click" => DictationContact::Click(button?),
                "tap" => DictationContact::Tap(button),
                _ => return None,
            }));
        }
        if let Some(click) = text.strip_prefix("middleclickpaste>>") {
            return Some(Self::MiddleClickPaste(
                click.split(',').next()?.parse().ok()?,
            ));
        }
        if let Some(position) = text.strip_prefix("custom>>enzui-spread:") {
            let mut fields = position.split(':');
            let active: u32 = fields.next()?.parse().ok()?;
            let other: u32 = fields.next()?.parse().ok()?;
            let offset: i32 = fields.next()?.parse().ok()?;
            return (active > 0 && fields.next().is_none() && offset.unsigned_abs() <= 15000)
                .then_some(Self::SpreadPosition(active.into(), other.into(), offset));
        }
        let swipe = match text {
            "configreloaded>>" | "custom>>enzui-overview-swipe:cancel" => OverviewSwipe::Cancel,
            "custom>>enzui-overview-swipe:begin:up" => OverviewSwipe::Begin { opening: true },
            "custom>>enzui-overview-swipe:begin:down" => OverviewSwipe::Begin { opening: false },
            _ => {
                let mut fields = text
                    .strip_prefix("custom>>enzui-overview-swipe:")?
                    .split(':');
                let phase = fields.next()?;
                let progress = fields.next()?.parse().ok()?;
                if !(0.0..=1.0).contains(&progress) {
                    return None;
                }
                let sample = match phase {
                    "update" => OverviewSwipe::Update(progress),
                    "end" => {
                        let velocity = fields.next()?.parse().ok()?;
                        if !(-8.0..=8.0).contains(&velocity) {
                            return None;
                        }
                        let cancelled = match fields.next()? {
                            "0" => false,
                            "1" => true,
                            _ => return None,
                        };
                        OverviewSwipe::End {
                            progress,
                            velocity,
                            cancelled,
                        }
                    }
                    _ => return None,
                };
                if fields.next().is_some() {
                    return None;
                }
                sample
            }
        };
        Some(Self::OverviewSwipe(swipe))
    }
}

/// Commands from the compositor's event socket, reconnecting after a loss.
pub fn subscription(socket: Option<std::path::PathBuf>) -> iced::Subscription<Event> {
    iced::Subscription::run_with(socket, stream)
}

#[allow(
    clippy::ref_option,
    reason = "Subscription::run_with borrows its hashed Option<PathBuf> data as a whole."
)]
fn stream(socket: &Option<std::path::PathBuf>) -> impl iced::futures::Stream<Item = Event> + use<> {
    use iced::futures::SinkExt;
    use std::os::unix::fs::MetadataExt;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let socket = socket.clone();
    iced::stream::channel(8, async move |mut output| {
        let Some(socket) = socket else {
            iced::futures::future::pending::<()>().await;
            return;
        };
        let uid = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
        loop {
            if let Ok(Ok(stream)) = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::net::UnixStream::connect(&socket),
            )
            .await
                && uid.is_some()
                && stream.peer_cred().ok().map(|c| c.uid()) == uid
            {
                let mut reader = tokio::io::BufReader::new(stream);
                loop {
                    let mut line = Vec::new();
                    match (&mut reader).take(65537).read_until(b'\n', &mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) if line.len() > 65536 => break,
                        Ok(_) => {
                            if let Some(event) = Event::parse(&line)
                                && output.send(event).await.is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                if output
                    .send(Event::OverviewSwipe(OverviewSwipe::Cancel))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    })
}
