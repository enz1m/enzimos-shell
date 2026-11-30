use crate::i18n::tr;
use std::process::Stdio;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sound {
    #[default]
    Message,
    Bell,
    Chime,
}

impl Sound {
    pub const ALL: [Self; 3] = [Self::Message, Self::Bell, Self::Chime];

    pub fn key(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Bell => "bell",
            Self::Chime => "chime",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Message => tr("shell-alert-sound-message"),
            Self::Bell => tr("shell-alert-sound-bell"),
            Self::Chime => tr("shell-alert-sound-chime"),
        }
    }

    fn file(self) -> &'static str {
        match self {
            Self::Message => "message.oga",
            Self::Bell => "bell.oga",
            Self::Chime => "complete.oga",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub sound: Sound,
    pub volume: u8,
    pub muted: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            sound: Sound::default(),
            volume: 60,
            muted: true,
        }
    }
}

impl Preferences {
    pub fn play(self) {
        if self.muted || self.volume == 0 {
            return;
        }
        tokio::spawn(async move {
            static PLAYER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
            let Ok(_player) = PLAYER.try_lock() else {
                return;
            };
            let file = format!("/usr/share/sounds/freedesktop/stereo/{}", self.sound.file());
            let volume = format!("{:.2}", f32::from(self.volume.min(100)) / 100.0);
            let mut player = tokio::process::Command::new("/usr/bin/pw-play");
            player
                .args(["--volume", &volume, &file])
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = tokio::time::timeout(Duration::from_secs(3), player.status()).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifications::preferences::{Change, Preferences as Notifications};
    use serde_json::json;

    #[test]
    fn alert_settings_are_independent_and_bounded() {
        let mut json = json!({"notifications":{"dnd":true,"width":420}});
        let alerts = Notifications::from_json(json.get("notifications"))
            .unwrap()
            .policy
            .alerts;
        assert!(alerts.muted);
        for change in [
            Change::AlertSound(Sound::Chime),
            Change::AlertVolume(255),
            Change::AlertMute(false),
        ] {
            Notifications::update_json(&mut json, &change).unwrap();
        }
        let preferences = Notifications::from_json(json.get("notifications")).unwrap();
        assert_eq!(
            preferences.policy.alerts,
            Preferences {
                sound: Sound::Chime,
                volume: 100,
                muted: false
            }
        );
        assert!(preferences.policy.dnd);
        assert_eq!(preferences.width, 420);
    }
}
