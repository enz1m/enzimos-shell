//! Googlebook light bar preferences and four-segment effects.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

fn verified_board(sys: &Path) -> Option<String> {
    let dmi = sys.join("class/dmi/id");
    let field = |name| {
        fs::read_to_string(dmi.join(name))
            .ok()
            .map(|s| s.trim().to_owned())
    };
    let board = field("board_name")?;
    let prefix = format!("Google_{board}.");
    let firmware = |value: &str| {
        value.trim().strip_prefix(&prefix).is_some_and(|version| {
            version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    if sys.join("firmware/efi").try_exists().ok()?
        || !sys.join("bus/acpi/devices/GOOG0005:00").is_dir()
        || !matches!(board.as_str(), "Lapis" | "Moonstone" | "Ruby")
        || field("sys_vendor")? != "Google"
        || field("product_name")? != board
        || !firmware(&field("bios_version")?)
    {
        return None;
    }
    for entry in fs::read_dir(sys.join("bus/platform/devices")).ok()? {
        let device = entry.ok()?;
        let name = device.file_name();
        let name = name.to_str()?;
        if !name.starts_with("GOOG0016:") && !name.starts_with("GGL0001:") {
            continue;
        }
        for id in ["fwid", "frid", "hwid"] {
            let value = match fs::read_to_string(device.path().join(id)) {
                Ok(value) => value,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            if id == "hwid" {
                if value.trim().split(' ').next()? != board.to_ascii_uppercase() {
                    return None;
                }
            } else if !firmware(&value) {
                return None;
            }
        }
    }
    Some(board)
}

fn has_bar(ec: &Path) -> bool {
    fs::read_to_string(ec.join("num_segments")).is_ok_and(|value| value.trim() == "4")
        && ["userspace_control", "brightness", "led_rgb"]
            .iter()
            .all(|name| ec.join(name).is_file())
}

/// Detect the hardware identity independently of build or preview mode.
pub(crate) fn googlebook() -> bool {
    static DETECTED: OnceLock<bool> = OnceLock::new();
    *DETECTED.get_or_init(|| verified_board(Path::new("/sys")).is_some())
}

/// Whether this Googlebook exposes a supported light bar.
pub fn available() -> bool {
    googlebook() && has_bar(Path::new("/sys/class/chromeos/cros_ec/lightbar"))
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
    /// Set each segment independently.
    Custom,
    /// Fill the bar in proportion to the battery charge.
    Battery,
    /// Fill the bar in proportion to the playback level.
    Music,
}

impl Mode {
    /// Choices shown in Settings.
    pub const ALL: [Self; 6] = [
        Self::Firmware,
        Self::Off,
        Self::Static,
        Self::Custom,
        Self::Battery,
        Self::Music,
    ];

    /// Display name for the mode.
    pub fn label(self) -> &'static str {
        crate::i18n::tr(match self {
            Self::Firmware => "shell-light-bar-firmware",
            Self::Off => "shell-light-bar-off",
            Self::Custom => "shell-light-bar-segments",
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
    /// Independent colours, retained when switching effects.
    pub segments: [[u8; 3]; 4],
    /// An independent override for the external power sweep.
    pub sweep: Option<[u8; 3]>,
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
            segments: [[40, 110, 255], [0, 200, 220], [170, 60, 255], [255, 120, 0]],
            sweep: None,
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
    /// Edit one segment or apply a colour to all four.
    Segment(Option<usize>, [u8; 3]),
    /// Change the brightness to a percentage.
    Brightness(u8),
    /// Set the external power colour.
    Sweep([u8; 3]),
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
            Change::Sweep(color) => self.sweep = Some(color),
            Change::Color(color) => self.color = color,
            Change::Segment(None, color) => self.segments.fill(color),
            Change::Segment(Some(index), color) => {
                if let Some(segment) = self.segments.get_mut(index) {
                    *segment = color;
                }
            }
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
        music: (u8, [u8; 3]),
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
            let sweep = self.sweep.unwrap_or(self.color);
            segments[phase] = sweep;
            segments[(phase + 3) % 4] = sweep.map(|channel| channel / 4);
            segments
        } else {
            match self.mode {
                Mode::Firmware => WHITE.segments,
                Mode::Custom => self.segments,
                Mode::Static => [self.color; 4],
                Mode::Battery => fill(self.color, battery.unwrap_or(0)),
                Mode::Music => fill(music.1, music.0),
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
    /// Update the session-bound music stream.
    Music(Frame),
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
        Command::Music(frame) => serde_json::json!({"music":frame}),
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
                Some("dev.enzim.System1"),
                "/dev/enzim/System1",
                Some("dev.enzim.System1"),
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
    fn light_bar_requires_one_consistent_board() {
        let temp = tempfile::tempdir().unwrap();
        let sys = temp.path();
        let dmi = sys.join("class/dmi/id");
        let gsc = sys.join("bus/acpi/devices/GOOG0005:00");
        let acpi = sys.join("bus/platform/devices/GOOG0016:00");
        for path in [&dmi, &gsc, &acpi] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(dmi.join("sys_vendor"), "Google").unwrap();
        for model in ["Lapis", "Moonstone", "Ruby"] {
            fs::write(dmi.join("product_name"), model).unwrap();
            fs::write(dmi.join("board_name"), model).unwrap();
            fs::write(dmi.join("bios_version"), format!("Google_{model}.1")).unwrap();
            fs::write(acpi.join("hwid"), model.to_ascii_uppercase()).unwrap();
            assert_eq!(verified_board(sys).as_deref(), Some(model));
        }
        fs::write(acpi.join("fwid"), "Google_Lapis.1").unwrap();
        assert_eq!(verified_board(sys), None);
        fs::write(acpi.join("fwid"), "Google_Ruby.1").unwrap();
        fs::write(dmi.join("product_name"), "Vendor Googlebook").unwrap();
        assert_eq!(verified_board(sys), None);
        fs::write(dmi.join("product_name"), "Ruby").unwrap();
        fs::write(dmi.join("bios_version"), "Google_Moonstone.1").unwrap();
        assert_eq!(verified_board(sys), None);
        fs::write(dmi.join("bios_version"), "Google_Ruby.1").unwrap();
        fs::remove_dir(gsc).unwrap();
        assert_eq!(verified_board(sys), None);
    }

    #[test]
    fn queued_edits_only_replace_the_same_target() {
        use crate::settings::Change::LightBar;
        let edit = |target| LightBar(Change::Segment(target, [1, 2, 3]));
        assert!(edit(Some(0)).same_key(&edit(Some(0))));
        assert!(!edit(Some(0)).same_key(&edit(Some(1))));
        assert!(!edit(Some(0)).same_key(&edit(None)));
        assert!(!edit(None).same_key(&LightBar(Change::Brightness(80))));
        assert!(!edit(None).same_key(&LightBar(Change::Mode(Mode::Custom))));
    }

    #[test]
    fn individual_edits_survive_overlays_and_reload() {
        let mut prefs =
            Preferences::from_json(Some(&serde_json::json!({"mode":"static","color":[3,4,5]})));
        assert_eq!(
            prefs
                .frame(None, false, false, (0, [0; 3]), 0)
                .unwrap()
                .segments,
            [[3, 4, 5]; 4]
        );
        prefs.apply(Change::Mode(Mode::Custom));
        prefs.apply(Change::Segment(None, [1, 2, 3]));
        prefs.apply(Change::Segment(Some(3), [7, 8, 9]));
        prefs.apply(Change::Notifications(true));
        let saved = serde_json::to_value(prefs).unwrap();
        let prefs = Preferences::from_json(Some(&saved));
        let render = |unread| {
            prefs
                .frame(None, false, unread, (0, [0; 3]), 0)
                .unwrap()
                .segments
        };
        assert_eq!(render(true)[3], [255, 112, 0]);
        assert_eq!(render(false), [[1, 2, 3], [1, 2, 3], [1, 2, 3], [7, 8, 9]]);
    }
}
