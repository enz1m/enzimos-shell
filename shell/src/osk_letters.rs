//! Letter keys for the on-screen keyboards, read from the active XKB layout.

use crate::shortcut_map::KeyLabels;
use std::collections::HashMap;
use std::sync::OnceLock;

// XKB keycodes of the number row, left to right: grave, 1–0, minus, equal.
const NUMBER_ROW: [u32; 13] = [49, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21];
// The three letter rows, including the ISO keys beside Return and left Shift.
const LETTER_ROWS: [&[u32]; 3] = [
    &[24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35],
    &[38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 51],
    &[94, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61],
];
const DIGITS: &str = "1234567890";
const US: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];

/// The rows of character keys on the letters page: digits, then three rows
/// of letters. Letters that the layout puts on its number row, such as
/// German ß or French é, follow the digits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OskLetters {
    pub rows: [Vec<String>; 4],
}

impl Default for OskLetters {
    fn default() -> Self {
        let chars = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
        Self {
            rows: [chars(DIGITS), chars(US[0]), chars(US[1]), chars(US[2])],
        }
    }
}

impl OskLetters {
    /// The letter keys of one layout, or the US rows when the layout puts
    /// too few letters on the letter rows to type with (an unreadable keymap
    /// or a layout without letters).
    pub fn from_labels(labels: &KeyLabels) -> Self {
        let letter = |code: &u32| {
            let text = labels.text(*code)?;
            let mut chars = text.chars();
            let c = chars.next()?;
            (chars.next().is_none() && c.is_alphabetic()).then(|| text.to_owned())
        };
        let letters = LETTER_ROWS.map(|row| row.iter().filter_map(letter).collect::<Vec<_>>());
        if letters.iter().map(Vec::len).sum::<usize>() < 20 {
            return Self::default();
        }
        let mut digits: Vec<String> = DIGITS.chars().map(String::from).collect();
        for extra in NUMBER_ROW.iter().filter_map(letter) {
            if !letters.iter().flatten().any(|key| *key == extra) && !digits.contains(&extra) {
                digits.push(extra);
            }
        }
        let [top, home, bottom] = letters;
        Self {
            rows: [digits, top, home, bottom],
        }
    }

    /// The number of keys in the longest row.
    pub fn widest(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }
}

/// The capital of a single letter, or the letter itself when its capital is
/// more than one character (ß).
pub fn shifted(key: &str) -> String {
    let mut upper = key.chars().flat_map(char::to_uppercase);
    match (upper.next(), upper.next()) {
        (Some(c), None) => c.to_string(),
        _ => key.to_owned(),
    }
}

/// Translates XKB descriptions in the Shell's currently selected language.
pub fn layout_name_translator() -> impl for<'a> Fn(&'a str) -> &'a str {
    static CATALOGS: [OnceLock<HashMap<String, String>>; crate::i18n::LABEL_LANGUAGES] =
        [const { OnceLock::new() }; crate::i18n::LABEL_LANGUAGES];
    use std::path::Path;

    let index = crate::i18n::current_label_index();
    let translations = CATALOGS[index].get_or_init(|| {
        layout_translations(
            &[
                Path::new("/usr/share/locale-langpack"),
                Path::new("/usr/share/locale"),
            ],
            crate::i18n::label_locale(index),
        )
    });
    move |description| {
        translations
            .get(description)
            .map_or(description, String::as_str)
    }
}

fn layout_translations(roots: &[&std::path::Path], tag: &str) -> HashMap<String, String> {
    let (language, territory) = tag.split_once('-').unwrap_or((tag, ""));
    if language == "en" {
        return HashMap::new();
    }
    let mut translations = HashMap::new();
    let regional = (!territory.is_empty()).then(|| format!("{language}_{territory}"));
    for locale in std::iter::once(language).chain(regional.as_deref()) {
        for root in roots {
            for domain in ["xkeyboard-config.mo", "xkeyboard-config-2.mo"] {
                let path = root.join(locale).join("LC_MESSAGES").join(domain);
                let Ok(bytes) = std::fs::read(path) else {
                    continue;
                };
                for (id, forms) in crate::gettext::catalog(&bytes) {
                    if let Some(text) = forms.into_iter().next().filter(|text| !text.is_empty()) {
                        translations.insert(id, text);
                    }
                }
            }
        }
    }
    translations
}

/// Short badge labels for keymap descriptions, in keyboard group order.
pub fn badges_for_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    layout_badges(names.into_iter().map(layout_code_for_name))
}

fn layout_code_for_name(name: &str) -> &str {
    static CODES: OnceLock<HashMap<String, String>> = OnceLock::new();
    let codes = CODES.get_or_init(|| {
        [
            "/usr/share/X11/xkb/rules/base.lst",
            "/usr/share/xkeyboard-config-2/rules/base.lst",
        ]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .map(|text| layout_codes(&text))
        .unwrap_or_default()
    });
    codes.get(name).map_or_else(
        || {
            name.split(|c: char| !c.is_alphanumeric())
                .next()
                .unwrap_or(name)
        },
        String::as_str,
    )
}

/// Short badge labels for XKB layout codes in keyboard group order.
pub fn layout_badges<'a>(codes: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    const SUBSCRIPTS: [char; 10] = ['₀', '₁', '₂', '₃', '₄', '₅', '₆', '₇', '₈', '₉'];
    let mut counts = HashMap::new();
    codes
        .into_iter()
        .map(|code| {
            let mut code = code.chars().take(3).collect::<String>().to_uppercase();
            let count = counts.entry(code.clone()).or_insert(0_u32);
            *count += 1;
            if *count == 1 {
                return code;
            }
            code.extend(
                count
                    .to_string()
                    .chars()
                    .filter_map(|c| c.to_digit(10).map(|digit| SUBSCRIPTS[digit as usize])),
            );
            code
        })
        .collect()
}

// Maps each layout and variant description in an XKB rules list to its layout code.
fn layout_codes(text: &str) -> HashMap<String, String> {
    let mut codes = HashMap::new();
    let mut section = "";
    for line in text.lines() {
        if let Some(header) = line.strip_prefix('!') {
            section = header.trim();
            continue;
        }
        let Some((_, rest)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim();
        let (code, name) = match section {
            "layout" => (line.split_whitespace().next().unwrap_or_default(), rest),
            "variant" => match rest.split_once(": ") {
                Some((code, name)) => (code, name),
                None => continue,
            },
            _ => continue,
        };
        if crate::system_settings::valid_layout(code) {
            codes
                .entry(name.to_owned())
                .or_insert_with(|| code.to_owned());
        }
    }
    codes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters(layout: &str, variant: &str) -> Vec<String> {
        OskLetters::from_labels(&KeyLabels::configured(layout, variant, ""))
            .rows
            .iter()
            .map(|row| row.concat())
            .collect()
    }

    #[test]
    fn letter_rows_follow_the_layout() {
        assert_eq!(
            letters("us", ""),
            ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"]
        );
        assert_eq!(
            letters("de", ""),
            ["1234567890ß", "qwertzuiopü", "asdfghjklöä", "yxcvbnm"]
        );
        assert_eq!(
            letters("fr", ""),
            ["1234567890éèçà", "azertyuiop", "qsdfghjklmù", "wxcvbn"]
        );
        assert_eq!(letters("us", "dvorak")[1], "pyfgcrl");
        assert_eq!(letters("ru", "")[1], "йцукенгшщзхъ");
        assert_eq!(
            OskLetters::from_labels(&KeyLabels::default()),
            OskLetters::default()
        );
        assert_eq!(shifted("ü"), "Ü");
        assert_eq!(shifted("ß"), "ß");
    }

    #[test]
    fn compositor_keymaps_give_each_layout_its_letters() {
        let context = xkbcommon::xkb::Context::new(xkbcommon::xkb::CONTEXT_NO_FLAGS);
        let keymap = xkbcommon::xkb::Keymap::new_from_names(
            &context,
            "",
            "",
            "us,de",
            "",
            None,
            xkbcommon::xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let layouts = KeyLabels::from_keymap_text(
            &keymap.get_as_string(xkbcommon::xkb::KEYMAP_FORMAT_TEXT_V1),
        );
        let names: Vec<&str> = layouts.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["English (US)", "German"]);
        assert_eq!(
            OskLetters::from_labels(&layouts[1].1).rows[1].concat(),
            "qwertzuiopü"
        );
        assert!(KeyLabels::from_keymap_text("xkb_keymap {").is_empty());
    }

    #[test]
    fn layout_names_load_the_selected_xkb_catalog() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("de/LC_MESSAGES");
        std::fs::create_dir_all(&directory).unwrap();
        let mut bytes: Vec<u8> = [0x9504_12de_u32, 0, 1, 28, 36, 0, 0, 6, 44, 7, 51]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend_from_slice(b"German\0Deutsch\0");
        std::fs::write(directory.join("xkeyboard-config-2.mo"), bytes).unwrap();

        let german = layout_translations(&[root.path()], "de-DE");
        assert_eq!(german.get("German").map(String::as_str), Some("Deutsch"));
        assert!(!german.contains_key("English (US)"));
        assert!(layout_translations(&[root.path()], "fr").is_empty());
    }

    #[test]
    fn layout_badges_come_from_rules_descriptions() {
        let rules = "! model\n  pc105  Generic 105-key PC\n\n! layout\n  us              English (US)\n  de              German\n\n! variant\n  intl            us: English (US, intl., with dead keys)\n  nodeadkeys      de: German (no dead keys)\n";
        let codes = layout_codes(rules);
        assert_eq!(codes["English (US)"], "us");
        assert_eq!(codes["German (no dead keys)"], "de");
        assert_eq!(codes["English (US, intl., with dead keys)"], "us");
        assert!(!codes.contains_key("Generic 105-key PC"));
    }
}
