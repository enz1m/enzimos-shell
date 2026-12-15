//! Recognizes pam_faillock's lockout notices, in any language PAM speaks.
//!
//! While an account is locked out, pam_faillock refuses even the right password and says so
//! before the password is checked. The notice text is the only signal a greeter has: the tally
//! files are readable by root alone. PAM translates it with the daemon's locale, so the
//! templates come from every installed Linux-PAM catalog.

use enzimos_shell::gettext::catalog;
use std::sync::OnceLock;

/// A temporary lockout and, when PAM said so, the minutes until it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lockout {
    pub(crate) minutes: Option<u32>,
}

const LOCKED: &str = "The account is locked due to %u failed logins.";
const MINUTE: &str = "(%d minute left to unlock)";
const MINUTES: &str = "(%d minutes left to unlock)";

struct Templates {
    locked: Vec<String>,
    left: Vec<String>,
}

fn templates() -> &'static Templates {
    static TEMPLATES: OnceLock<Templates> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        let mut templates = Templates {
            locked: vec![LOCKED.into()],
            left: vec![MINUTE.into(), MINUTES.into()],
        };
        let Ok(languages) = std::fs::read_dir("/usr/share/locale") else {
            return templates;
        };
        for language in languages.flatten() {
            let path = language.path().join("LC_MESSAGES/Linux-PAM.mo");
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            for (id, translations) in catalog(&bytes) {
                let target = match id.as_str() {
                    LOCKED => &mut templates.locked,
                    MINUTE | MINUTES => &mut templates.left,
                    _ => continue,
                };
                target.extend(translations.into_iter().filter(|t| !t.is_empty()));
            }
        }
        templates
    })
}

// The number a template's single printf conversion stands for, if the text has its shape.
fn number(template: &str, text: &str) -> Option<u32> {
    let (prefix, suffix) = ["%u", "%d"]
        .iter()
        .find_map(|conversion| template.split_once(conversion))?;
    let middle = text
        .trim()
        .strip_prefix(prefix.trim_start())?
        .strip_suffix(suffix.trim_end())?;
    middle.trim().parse().ok()
}

/// Notes the PAM notices of one sign-in attempt.
#[derive(Debug, Default)]
pub(crate) struct Notices {
    locked: bool,
    minutes: Option<u32>,
}

impl Notices {
    pub(crate) fn note(&mut self, text: &str) {
        let templates = templates();
        // PAM can put both lines in one message.
        for line in text.lines() {
            if templates.locked.iter().any(|t| number(t, line).is_some()) {
                self.locked = true;
            } else if let Some(minutes) = templates.left.iter().find_map(|t| number(t, line)) {
                self.minutes = Some(minutes);
            }
        }
    }
    /// The lockout these notices announced, if any.
    pub(crate) fn lockout(&self) -> Option<Lockout> {
        self.locked.then_some(Lockout {
            minutes: self.minutes,
        })
    }
}

/// The status line for a lockout.
pub(crate) fn message(lockout: Lockout) -> String {
    match lockout.minutes {
        Some(minutes) => {
            enzimos_shell::tr!("shell-too-many-attempts-try-again-in", "minutes" => minutes.max(1))
        }
        None => enzimos_shell::i18n::tr("shell-too-many-attempts-try-again-later").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faillock_notices_announce_a_lockout() {
        let mut notices = Notices::default();
        notices.note("Password: ");
        assert_eq!(notices.lockout(), None);
        notices.note("The account is locked due to 3 failed logins.");
        assert_eq!(notices.lockout(), Some(Lockout { minutes: None }));
        notices.note("(10 minutes left to unlock)");
        assert_eq!(notices.lockout(), Some(Lockout { minutes: Some(10) }));

        let mut one = Notices::default();
        one.note("The account is locked due to 5 failed logins.\n(1 minute left to unlock)");
        assert_eq!(one.lockout(), Some(Lockout { minutes: Some(1) }));

        // Minutes alone, or other errors, do not mean a lockout.
        let mut other = Notices::default();
        other.note("(4 minutes left to unlock)");
        other.note("System is going down.");
        other.note("The account is locked due to many failed logins.");
        assert_eq!(other.lockout(), None);
    }

}
