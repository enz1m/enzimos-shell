//! What the desktop's clipboard history keeps, stored under `clipboard`.

use enzimos_shell::i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub enabled: bool,
    /// The latest copy beside the bar's clipboard icon.
    pub show_in_bar: bool,
    /// Minutes an entry stays unless it is pinned.
    pub minutes: u16,
    /// A middle click in a text field opens the latest copies at the pointer.
    pub middle_click: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            show_in_bar: true,
            minutes: 60,
            middle_click: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Enabled(bool),
    ShowInBar(bool),
    Minutes(u16),
    MiddleClick(bool),
    /// Every value at once, for settings kept elsewhere before.
    All(Preferences),
}

impl Preferences {
    pub const MINUTES: std::ops::RangeInclusive<u16> = 1..=1440;

    pub fn from_json(value: Option<&Value>) -> Result<Self, String> {
        let result: Self = match value {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| tr("shell-invalid-clipboard-preferences"))?,
            None => Self::default(),
        };
        if Self::MINUTES.contains(&result.minutes) {
            Ok(result)
        } else {
            Err(tr("shell-invalid-clipboard-preferences").into())
        }
    }
    pub fn apply(&mut self, change: Change) {
        match change {
            Change::Enabled(on) => self.enabled = on,
            Change::ShowInBar(on) => self.show_in_bar = on,
            Change::MiddleClick(on) => self.middle_click = on,
            Change::Minutes(minutes) => self.minutes = minutes,
            Change::All(all) => *self = all,
        }
        self.minutes = self
            .minutes
            .clamp(*Self::MINUTES.start(), *Self::MINUTES.end());
    }
    pub fn update_json(value: &mut Value, change: Change) -> Result<(), String> {
        let mut next = Self::from_json(value.get("clipboard"))?;
        next.apply(change);
        value["clipboard"] =
            serde_json::to_value(next).map_err(|_| tr("shell-invalid-clipboard-preferences"))?;
        Ok(())
    }
}
