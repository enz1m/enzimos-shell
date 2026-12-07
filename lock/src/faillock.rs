//! Recognizes pam_faillock's lockout notices, in any language PAM speaks.
//!
//! While an account is locked out, pam_faillock refuses even the right password and says so
//! before the password is checked. The notice text is the only signal a greeter has: the tally
//! files are readable by root alone. PAM translates it with the daemon's locale, so the
//! templates come from every installed Linux-PAM catalog.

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

/// Reads the (msgid, translations) pairs of a GNU gettext catalog. A plural entry's msgid is
/// its singular form; the plural forms follow as translations.
fn catalog(bytes: &[u8]) -> Vec<(String, Vec<String>)> {
    let word = |at: usize, big: bool| -> Option<usize> {
        let raw: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(raw)
        } else {
            u32::from_le_bytes(raw)
        } as usize)
    };
    let big = match word(0, false) {
        Some(0x9504_12de) => false,
        Some(0xde12_0495) => true,
        _ => return Vec::new(),
    };
    let (Some(count), Some(ids), Some(strs)) = (word(8, big), word(12, big), word(16, big)) else {
        return Vec::new();
    };
    let string = |table: usize, index: usize| -> Option<&[u8]> {
        let entry = table.checked_add(index.checked_mul(8)?)?;
        let length = word(entry, big)?;
        let offset = word(entry + 4, big)?;
        bytes.get(offset..offset.checked_add(length)?)
    };
    let mut entries = Vec::new();
    for index in 0..count.min(100_000) {
        let (Some(id), Some(text)) = (string(ids, index), string(strs, index)) else {
            break;
        };
        let id = id.split(|b| *b == 0).next().unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let forms = text
            .split(|b| *b == 0)
            .map(|form| String::from_utf8_lossy(form).into_owned())
            .collect();
        entries.push((String::from_utf8_lossy(id).into_owned(), forms));
    }
    entries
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
            enzui_shell::tr!("shell-too-many-attempts-try-again-in", "minutes" => minutes.max(1))
        }
        None => enzui_shell::i18n::tr("shell-too-many-attempts-try-again-later").into(),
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

    #[test]
    fn installed_catalogs_supply_translations() {
        if !std::path::Path::new("/usr/share/locale/de/LC_MESSAGES/Linux-PAM.mo").is_file() {
            return;
        }
        let mut notices = Notices::default();
        notices.note("Das Konto ist wegen 3 fehlgeschlagener Anmelde-Versuche gesperrt.");
        notices.note("(noch 7 Minuten zum Entsperren)");
        assert_eq!(notices.lockout(), Some(Lockout { minutes: Some(7) }));
    }

    #[test]
    fn translated_templates_match() {
        let german = "Das Konto ist wegen %u fehlgeschlagener Anmelde-Versuche gesperrt.";
        assert_eq!(
            number(
                german,
                "Das Konto ist wegen 3 fehlgeschlagener Anmelde-Versuche gesperrt."
            ),
            Some(3)
        );
        assert_eq!(
            number(
                "(noch %d Minuten zum Entsperren)",
                "(noch 9 Minuten zum Entsperren)"
            ),
            Some(9)
        );
        assert_eq!(
            number(
                "(noch %d Minuten zum Entsperren)",
                "(noch x Minuten zum Entsperren)"
            ),
            None
        );
    }

    #[test]
    fn a_catalog_lists_its_plural_forms() {
        fn mo(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
            let count = entries.len();
            let ids = 28;
            let strs = ids + count * 8;
            let mut data = 28 + count * 16;
            let mut header = Vec::new();
            let mut tables = (Vec::new(), Vec::new());
            let mut blob = Vec::new();
            for (id, text) in entries {
                tables.0.extend((id.len() as u32).to_le_bytes());
                tables.0.extend((data as u32).to_le_bytes());
                blob.extend(*id);
                blob.push(0);
                data += id.len() + 1;
                tables.1.extend((text.len() as u32).to_le_bytes());
                tables.1.extend((data as u32).to_le_bytes());
                blob.extend(*text);
                blob.push(0);
                data += text.len() + 1;
            }
            for value in [
                0x9504_12de_u32,
                0,
                count as u32,
                ids as u32,
                strs as u32,
                0,
                0,
            ] {
                header.extend(value.to_le_bytes());
            }
            [header, tables.0, tables.1, blob].concat()
        }
        let bytes = mo(&[
            (b"", b"Content-Type: text/plain; charset=UTF-8\n"),
            (
                b"(%d minute left to unlock)\0(%d minutes left to unlock)",
                b"(%d perc van h\xc3\xa1tra)\0(%d perc van h\xc3\xa1tra)",
            ),
        ]);
        let entries = catalog(&bytes);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, MINUTE);
        assert_eq!(entries[0].1, ["(%d perc van hátra)", "(%d perc van hátra)"]);
        assert!(catalog(b"not a catalog").is_empty());
        assert!(catalog(&bytes[..30]).is_empty());
    }
}
