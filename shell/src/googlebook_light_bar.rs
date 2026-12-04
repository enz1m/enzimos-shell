//! Googlebook light bar preferences and four-segment effects.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::OnceLock;

fn googlebook_at(dmi: &Path) -> bool {
    let field = |name| std::fs::read_to_string(dmi.join(name)).unwrap_or_default();
    field("product_name")
        .to_ascii_lowercase()
        .contains("googlebook")
        || (field("sys_vendor").trim() == "Google"
            && matches!(field("board_name").trim(), "Lapis" | "Moonstone"))
}

/// Detect the hardware identity independently of build or preview mode.
pub(crate) fn googlebook() -> bool {
    static DETECTED: OnceLock<bool> = OnceLock::new();
    *DETECTED.get_or_init(|| googlebook_at(Path::new("/sys/class/dmi/id")))
}

/// Whether this Googlebook exposes a supported light bar.
pub fn available() -> bool {
    googlebook()
        && std::fs::read_to_string("/sys/class/chromeos/cros_ec/lightbar/num_segments")
            .is_ok_and(|value| value.trim() == "4")
}

/// What the light bar shows between optional overlays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Release control and display the firmware's white.
    #[default]
    Firmware,
    /// Keep the LEDs dark.
    Off,
    /// Show a single steady colour.
    Static,
    /// Fill the bar in proportion to the battery charge.
    Battery,
    /// Fill the bar in proportion to the playback level.
    Music,
}

impl Mode {
    /// Choices shown in Settings.
    pub const ALL: [Self; 5] = [
        Self::Firmware,
        Self::Off,
        Self::Static,
        Self::Battery,
        Self::Music,
    ];

    /// Display name for the mode.
    pub fn label(self) -> &'static str {
        crate::i18n::tr(match self {
            Self::Firmware => "shell-light-bar-firmware",
            Self::Off => "shell-light-bar-off",
            Self::Static => "shell-light-bar-static",
            Self::Battery => "shell-light-bar-battery",
            Self::Music => "shell-light-bar-music",
        })
    }
}

/// Preferences shared by Settings and the Shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    /// Base effect.
    pub mode: Mode,
    /// Effect colour as RGB bytes.
    pub color: [u8; 3],
    /// Brightness percentage.
    pub brightness: u8,
    /// Sweep the bar when external power is connected.
    pub charging: bool,
    /// Reserve the last segment when notifications are unread.
    pub notifications: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: Mode::Firmware,
            color: [255; 3],
            brightness: 100,
            charging: false,
            notifications: false,
        }
    }
}

/// An individual preference edit.
#[derive(Clone, Copy, Debug)]
pub enum Change {
    /// Select a base effect.
    Mode(Mode),
    /// Change the effect colour.
    Color([u8; 3]),
    /// Change the brightness to a percentage.
    Brightness(u8),
    /// Toggle the charging sweep.
    Charging(bool),
    /// Toggle the unread indicator.
    Notifications(bool),
}

/// One complete frame for a four-segment bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Frame {
    /// Global brightness in EC units.
    pub brightness: u8,
    /// Per-segment RGB values.
    pub segments: [[u8; 3]; 4],
}

/// Firmware white is also used to preview a released bar.
pub const WHITE: Frame = Frame {
    brightness: 255,
    segments: [[255; 3]; 4],
};

impl Preferences {
    pub(crate) fn from_json(value: Option<&serde_json::Value>) -> Self {
        let mut preferences: Self = value
            .and_then(|value| Self::deserialize(value).ok())
            .unwrap_or_default();
        preferences.brightness = preferences.brightness.min(100);
        preferences
    }

    pub(crate) fn apply(&mut self, change: Change) {
        match change {
            Change::Mode(mode) => self.mode = mode,
            Change::Color(color) => self.color = color,
            Change::Brightness(value) => self.brightness = value.min(100),
            Change::Charging(enabled) => self.charging = enabled,
            Change::Notifications(enabled) => self.notifications = enabled,
        }
    }

    /// Compute the LED frame. `None` hands the bar back to firmware.
    pub fn frame(
        self,
        battery: Option<u8>,
        plugged: bool,
        unread: bool,
        peak: u8,
        phase: u8,
    ) -> Option<Frame> {
        if self.mode == Mode::Off {
            return Some(Frame {
                brightness: 0,
                segments: [[0; 3]; 4],
            });
        }
        let charging = self.charging && plugged;
        let unread = self.notifications && unread;
        if self.mode == Mode::Firmware && !charging && !unread {
            return None;
        }
        let mut segments = if charging {
            let mut segments = [[0; 3]; 4];
            let phase = usize::from(phase % 4);
            segments[phase] = self.color;
            segments[(phase + 3) % 4] = self.color.map(|channel| channel / 4);
            segments
        } else {
            match self.mode {
                Mode::Firmware => WHITE.segments,
                Mode::Static => [self.color; 4],
                Mode::Battery => fill(self.color, battery.unwrap_or(0)),
                Mode::Music => fill(self.color, peak),
                Mode::Off => unreachable!(),
            }
        };
        if unread {
            segments[3] = [255, 112, 0];
        }
        Some(Frame {
            brightness: ((u16::from(self.brightness.min(100)) * 255 + 50) / 100) as u8,
            segments,
        })
    }
}

fn fill(color: [u8; 3], percent: u8) -> [[u8; 3]; 4] {
    std::array::from_fn(|segment| {
        let percent = (u16::from(percent) * 4)
            .saturating_sub(segment as u16 * 100)
            .min(100);
        color.map(|channel| ((u16::from(channel) * percent + 50) / 100) as u8)
    })
}

/// A light bar update sent to System1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Release the bar to firmware white.
    Restore,
    /// Keep the LEDs dark for this session without renewing a lease.
    Dark,
    /// Apply a frame and renew its lease.
    Frame(Frame),
}

/// The result of an admitted update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Applied, or retained for the session while the hardware is paused.
    Applied,
    /// The bar is temporarily unavailable while the lid is closed or sleep is pending.
    Paused,
    /// A concurrent call or a lifecycle transition displaced this update.
    Busy,
}

/// Send one bounded light bar update.
///
/// # Errors
///
/// Returns an error when the system backend refuses the update or cannot be reached.
pub async fn send(command: Command) -> Result<Outcome, String> {
    let request = match command {
        Command::Frame(frame) => serde_json::json!({"frame":frame}),
        Command::Dark => serde_json::json!("dark"),
        Command::Restore => serde_json::json!("restore"),
    };
    let reply = crate::bus::bounded(async {
        let connection = crate::bus::system()
            .await
            .ok_or_else(|| zbus::Error::Failure("No system bus".into()))?;
        let message = connection
            .call_method(
                Some("org.enzimos.System1"),
                "/org/enzimos/System1",
                Some("org.enzimos.System1"),
                "LightBar",
                &(request.to_string(),),
            )
            .await?;
        message.body().deserialize::<String>()
    })
    .await
    .ok_or_else(|| "Light bar request timed out".to_owned())?;
    let reply = match reply {
        Ok(reply) => reply,
        Err(zbus::Error::MethodError(_, Some(reason), _)) if reason == "service-busy" => {
            return Ok(Outcome::Busy);
        }
        Err(error) => return Err(error.to_string()),
    };
    let reply: serde_json::Value =
        serde_json::from_str(&reply).map_err(|error| error.to_string())?;
    match reply["status"].as_str() {
        Some("applied") => Ok(Outcome::Applied),
        Some("paused") => Ok(Outcome::Paused),
        Some("busy") => Ok(Outcome::Busy),
        _ => Err("Invalid light bar response".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_fills_fractional_segments_and_overlays_have_stable_priority() {
        let mut settings = Preferences {
            mode: Mode::Battery,
            charging: true,
            notifications: true,
            ..Preferences::default()
        };
        let draw = |settings: Preferences, plugged, unread| {
            settings
                .frame(Some(60), plugged, unread, 0, 3)
                .map(|frame| frame.segments)
        };
        assert_eq!(
            draw(settings, false, false),
            Some([[255; 3], [255; 3], [102; 3], [0; 3]])
        );
        assert_eq!(
            draw(settings, true, true),
            Some([[0; 3], [0; 3], [63; 3], [255, 112, 0]])
        );
        settings.mode = Mode::Off;
        assert_eq!(draw(settings, true, true), Some([[0; 3]; 4]));
        assert!(
            Preferences::default()
                .frame(Some(60), true, true, 0, 0)
                .is_none()
        );
    }
}
