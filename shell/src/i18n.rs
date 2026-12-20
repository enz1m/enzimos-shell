use enzui_core::localization::{
    self, Arguments, Catalog, CatalogBuilder, DateStyle, Locale, Localizer,
};
use std::{collections::BTreeMap, sync::OnceLock};

const ENGLISH: &str = include_str!("locales/en-US.ftl");
const WELCOME_ENGLISH: &str = include_str!("locales/welcome/en-US.ftl");

/// Process environment override shared by desktop applications.
pub const LOCALE_ENV: &str = "ENZUI_LOCALE";

include!(concat!(env!("OUT_DIR"), "/embedded_locales.rs"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Language(u16);

impl Language {
    #[allow(
        non_upper_case_globals,
        reason = "Preserve the former enum variant spelling"
    )]
    pub const Automatic: Self = Self(0);

    pub const ALL: [Self; LANGUAGE_COUNT] = {
        let mut all = [Self(0); LANGUAGE_COUNT];
        let mut index = 0;
        while index < LANGUAGE_COUNT {
            all[index] = Self(index as u16);
            index += 1;
        }
        all
    };

    /// Saved setting values, in [`Self::ALL`] order.
    pub const KEYS: [&'static str; LANGUAGE_COUNT] = LANGUAGE_KEYS;

    pub fn key(self) -> &'static str {
        Self::KEYS[self.0 as usize]
    }

    /// An empty override lets applications use the system locale.
    pub fn activation_locale(self) -> &'static str {
        if self == Self::Automatic {
            ""
        } else {
            self.key()
        }
    }

    /// POSIX locale string passed to AccountsService (`""` for Automatic).
    pub fn posix_locale(self) -> &'static str {
        LANGUAGE_POSIX[self.0 as usize]
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.key() == key)
    }

    pub fn label(self) -> &'static str {
        if self == Self::Automatic {
            tr("language-automatic")
        } else {
            LANGUAGE_LABELS[self.0 as usize]
        }
    }

    fn preferred(self) -> Vec<Locale> {
        if self == Self::Automatic {
            localization::preferred_locales_from_env(|key| std::env::var(key).ok())
        } else {
            vec![self.key().parse().unwrap_or_default()]
        }
    }
}

/// Locale used for dates, times, numbers and the calendar's first weekday.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Formats {
    #[default]
    Automatic,
    UnitedStates,
    UnitedKingdom,
    Germany,
    Spain,
    France,
    Italy,
    Hungary,
    Netherlands,
    Poland,
    Brazil,
    Sweden,
}

impl Formats {
    pub const ALL: [Self; 12] = [
        Self::Automatic,
        Self::UnitedStates,
        Self::UnitedKingdom,
        Self::Germany,
        Self::Spain,
        Self::France,
        Self::Italy,
        Self::Hungary,
        Self::Netherlands,
        Self::Poland,
        Self::Brazil,
        Self::Sweden,
    ];

    pub fn key(self) -> &'static str {
        [
            "auto", "en-US", "en-GB", "de-DE", "es-ES", "fr-FR", "it-IT", "hu-HU", "nl-NL",
            "pl-PL", "pt-BR", "sv-SE",
        ][self as usize]
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|formats| formats.key() == key)
    }

    pub fn label(self) -> &'static str {
        tr([
            "shell-formats-automatic",
            "shell-formats-us",
            "shell-formats-uk",
            "shell-formats-de",
            "shell-formats-es",
            "shell-formats-fr",
            "shell-formats-it",
            "shell-formats-hu",
            "shell-formats-nl",
            "shell-formats-pl",
            "shell-formats-br",
            "shell-formats-se",
        ][self as usize])
    }

    fn locale(self, automatic: Locale) -> Locale {
        if self == Self::Automatic {
            automatic
        } else {
            self.key().parse().expect("a supported formats locale")
        }
    }
}

static FORMATS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn select_formats(formats: Formats) {
    FORMATS.store(formats as u8, std::sync::atomic::Ordering::Relaxed);
}

pub fn formats_locale() -> Locale {
    Formats::ALL[usize::from(FORMATS.load(std::sync::atomic::Ordering::Relaxed))]
        .locale(current().locale())
}

fn build_catalog(translations: &[(&str, &str, Option<&str>)]) -> Catalog {
    let mut builder = CatalogBuilder::new();
    builder
        .add_resource("en-US", ENGLISH)
        .expect("valid embedded English messages");
    builder
        .add_resource("en-US", WELCOME_ENGLISH)
        .expect("valid embedded English Welcome messages");
    for &(tag, shell, welcome) in translations {
        if let Err(error) = builder.add_resource(tag, shell) {
            eprintln!("warning: skipping invalid shell translation {tag:?}: {error}");
            continue;
        }
        if let Some(welcome) = welcome
            && let Err(error) = builder.add_resource(tag, welcome)
        {
            eprintln!("warning: skipping invalid welcome translation {tag:?}: {error}");
        }
    }
    builder.build()
}

pub(crate) fn catalog() -> Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            Catalog::from_embedded(
                [("en-US", ENGLISH), ("en-US", WELCOME_ENGLISH)]
                    .into_iter()
                    .chain(TRANSLATIONS.into_iter().flat_map(|(tag, shell, welcome)| {
                        std::iter::once((tag, shell)).chain(welcome.map(|w| (tag, w)))
                    })),
            )
            .unwrap_or_else(|error| {
                eprintln!("warning: falling back to resilient catalog loader: {error}");
                build_catalog(&TRANSLATIONS)
            })
        })
        .clone()
}

#[test]
fn embedded_languages_resolve_without_resource_errors() {
    for tag in LABEL_LOCALES {
        let localizer = Localizer::new(catalog(), vec![tag.parse().unwrap()], Locale::default());
        let message = localizer.resolve("shell-authentication-required", None);
        assert!(message.errors.is_empty(), "{tag}: {:?}", message.errors);
    }
}

pub fn localizer() -> &'static Localizer {
    static LOCALIZER: OnceLock<Localizer> = OnceLock::new();
    LOCALIZER.get_or_init(|| {
        Localizer::new(
            catalog(),
            Language::Automatic.preferred(),
            Locale::default(),
        )
    })
}

pub fn initialize() {
    if let Some(settings) =
        crate::settings::Store::from_environment().and_then(|store| store.load().ok())
    {
        select(settings.language);
        select_formats(settings.formats);
    }
}

pub(crate) fn application_environment() -> Option<(&'static str, &'static str)> {
    // The shell and compositor still carry the environment from sign-in.
    let settings = crate::settings::Store::from_environment()?.load().ok()?;
    Some((LOCALE_ENV, settings.language.activation_locale()))
}

pub fn select(language: Language) -> bool {
    let changed = localizer().select(language.preferred());
    let locale = localizer().locale().to_string();
    if let Ok(mut fonts) = iced::advanced::graphics::text::font_system().write() {
        fonts.set_locale(&locale);
    }
    changed
}

// Installed declarations must remain identical to the packaged metadata in every UI language.
pub fn canonical<R>(build: impl FnOnce() -> R) -> R {
    static ENGLISH_LOCALIZER: OnceLock<Localizer> = OnceLock::new();
    ENGLISH_LOCALIZER
        .get_or_init(|| Localizer::new(catalog(), vec![Locale::default()], Locale::default()))
        .scope(build)
}

pub fn current() -> Localizer {
    localization::scoped().unwrap_or_else(|| localizer().clone())
}

/// The catalog tags whose static labels [`tr`] caches: English, then [`TRANSLATIONS`].
const LABEL_LOCALES: [&str; TRANSLATIONS.len() + 1] = {
    let mut tags = ["en-US"; TRANSLATIONS.len() + 1];
    let mut index = 0;
    while index < TRANSLATIONS.len() {
        tags[index + 1] = TRANSLATIONS[index].0;
        index += 1;
    }
    tags
};

/// How many languages have their own static label cache.
pub const LABEL_LANGUAGES: usize = LABEL_LOCALES.len();

/// The [`LABEL_LOCALES`] entry that serves `locale`: its exact tag, else the first with its language.
pub(crate) fn label_index(locale: &str) -> usize {
    let language = locale.split('-').next().unwrap_or_default();
    LABEL_LOCALES
        .iter()
        .position(|tag| tag.eq_ignore_ascii_case(locale))
        .or_else(|| {
            LABEL_LOCALES
                .iter()
                .position(|tag| tag.split('-').next() == Some(language))
        })
        .unwrap_or(0)
}

pub(crate) fn label_locale(index: usize) -> &'static str {
    LABEL_LOCALES[index]
}

/// The [`LABEL_LOCALES`] index of the current language.
pub fn current_label_index() -> usize {
    let locale = current().locale().to_string();
    label_index(locale.split("-u-").next().unwrap_or_default())
}

// Metadata getters borrow labels; immutable catalog caches keep those borrows valid across language switches.
fn texts(index: usize) -> &'static BTreeMap<&'static str, String> {
    static TEXT: [OnceLock<BTreeMap<&'static str, String>>; LABEL_LOCALES.len()] =
        [const { OnceLock::new() }; LABEL_LOCALES.len()];
    TEXT[index].get_or_init(|| {
        let locale = LABEL_LOCALES[index].parse().unwrap_or_default();
        let localizer = Localizer::new(catalog(), vec![locale], Locale::default());
        ENGLISH
            .lines()
            .chain(WELCOME_ENGLISH.lines())
            .filter_map(|line| {
                line.split_once(" = ")
                    .filter(|(_, value)| !value.contains('$'))
                    .map(|(key, _)| key)
            })
            .map(|key| (key, localizer.text(key)))
            .collect()
    })
}

pub fn english(key: &str) -> &'static str {
    texts(0).get(key).map_or("…", String::as_str)
}

/// Localized variants of a static label that differ from its English text.
pub fn translated_labels(key: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let source = english(key);
    LABEL_LOCALES
        .into_iter()
        .enumerate()
        .skip(1)
        .filter_map(move |(index, locale)| {
            let label = texts(index).get(key)?.as_str();
            (label != source).then_some((locale, label))
        })
}

/// For helpers whose only localized output is an error diagnostic.
pub fn diagnostic(key: &'static str) -> &'static str {
    let language = crate::settings::Store::from_environment()
        .and_then(|store| store.load().ok())
        .map_or(Language::Automatic, |settings| settings.language);
    // Shared helper code can run inside the Shell too. Leave its localizer alone.
    let locale = Localizer::new(catalog(), language.preferred(), Locale::default()).locale();
    tr_at(label_index(&locale.to_string()), key)
}

pub fn tr(key: &'static str) -> &'static str {
    tr_at(current_label_index(), key)
}

pub(crate) fn tr_at(index: usize, key: &'static str) -> &'static str {
    texts(index).get(key).map_or(key, String::as_str)
}

pub fn message(key: &str, arguments: &Arguments<'_>) -> String {
    current().text_with(key, arguments)
}

pub fn date(date: chrono::NaiveDate, full: bool) -> String {
    use chrono::Datelike;
    enzui_core::civil_date::Date::new(date.year(), date.month(), date.day())
        .and_then(|date| {
            formats_locale()
                .format_date(
                    date,
                    if full {
                        DateStyle::Full
                    } else {
                        DateStyle::Medium
                    },
                )
                .ok()
        })
        .unwrap_or_else(|| date.to_string())
}

pub fn time(time: &impl chrono::Timelike, clock_24h: bool) -> String {
    let cycle = if clock_24h { "h23" } else { "h12" };
    let locale = formats_locale().to_string();
    let base = locale.split("-u-").next().unwrap_or("en-US");
    let locale = format!("{base}-u-hc-{cycle}")
        .parse::<Locale>()
        .unwrap_or_default();
    enzui_core::time_of_day::TimeOfDay::new(time.hour(), time.minute(), time.second())
        .and_then(|time| locale.format_time(time, false).ok())
        .unwrap_or_default()
}

pub fn local_timestamp<Tz: chrono::TimeZone>(
    timestamp: chrono::DateTime<Tz>,
    clock_24h: bool,
) -> String {
    let local = timestamp.with_timezone(&chrono::Local);
    format!(
        "{} · {}",
        date(local.date_naive(), false),
        time(&local, clock_24h)
    )
}

#[macro_export]
macro_rules! tr {
    ($key:expr $(, $name:literal => $value:expr)* $(,)?) => {{
        let mut arguments = enzui_core::localization::Arguments::new();
        $(arguments.set($name, $value);)*
        $crate::i18n::message($key, &arguments)
    }};
}

pub fn clock_date(date: chrono::NaiveDate, short: bool) -> String {
    struct CachedDate {
        day: chrono::NaiveDate,
        short: bool,
        locale: String,
        generation: u64,
        text: String,
    }
    thread_local! { static CACHED: std::cell::RefCell<Option<CachedDate>> = const { std::cell::RefCell::new(None) }; }
    let localizer = current();
    let locale = localizer.locale().to_string();
    let generation = localizer.generation();
    CACHED.with(|cached| {
        let mut cached = cached.borrow_mut();
        if let Some(value) = cached.as_ref().filter(|value| {
            value.day == date
                && value.short == short
                && value.locale == locale
                && value.generation == generation
        }) {
            return value.text.clone();
        }
        let text = format_clock_date(date, short);
        *cached = Some(CachedDate {
            day: date,
            short,
            locale,
            generation,
            text: text.clone(),
        });
        text
    })
}

fn format_clock_date(date: chrono::NaiveDate, short: bool) -> String {
    use chrono::Datelike;
    use enzui_core::{calendar_semantics::CalendarLabels, localization::LocaleCalendarLabels};
    let localizer = current();
    let Some(day) = enzui_core::civil_date::Date::new(date.year(), date.month(), date.day()) else {
        return date.to_string();
    };
    let Ok(labels) = LocaleCalendarLabels::new(&localizer) else {
        return date.to_string();
    };
    let mut arguments = Arguments::new();
    arguments.set(
        "weekday",
        if short {
            labels.weekday_short(day.weekday())
        } else {
            labels.weekday_name(day.weekday())
        },
    );
    arguments.set("day", day.day());
    let month = if short {
        labels.month_short(day.month())
    } else if localizer.locale().to_string().split('-').next() == Some("pl") {
        [
            "stycznia",
            "lutego",
            "marca",
            "kwietnia",
            "maja",
            "czerwca",
            "lipca",
            "sierpnia",
            "września",
            "października",
            "listopada",
            "grudnia",
        ][(day.month() - 1) as usize]
            .to_owned()
    } else {
        labels.month_name(day.month())
    };
    arguments.set("month", month);
    localizer.text_with("clock-date", &arguments)
}

pub fn label(value: &str) -> &str {
    if let Some(key) = label_key(value) {
        return tr(key);
    }
    value
}

pub(crate) fn label_at(index: usize, value: &str) -> &str {
    label_key(value).map_or(value, |key| tr_at(index, key))
}

fn label_key(value: &str) -> Option<&'static str> {
    static KEYS: OnceLock<BTreeMap<&'static str, &'static str>> = OnceLock::new();
    let keys = KEYS.get_or_init(|| {
        texts(0)
            .iter()
            .map(|(key, text)| (text.as_str(), *key))
            .collect()
    });
    keys.get(value).copied()
}

pub fn desktop_text<'a>(fields: &BTreeMap<&str, &'a str>, key: &str) -> Option<&'a str> {
    let locale = current().locale().to_string();
    let base = locale.split("-u-").next().unwrap_or(&locale);
    let desktop_locale = base.replace('-', "_");
    let language = base.split('-').next().unwrap_or("en");
    let catalog_locale = LABEL_LOCALES[label_index(base)].replace('-', "_");
    fields
        .get(format!("{key}[{desktop_locale}]").as_str())
        .or_else(|| fields.get(format!("{key}[{language}]").as_str()))
        .or_else(|| fields.get(format!("{key}[{catalog_locale}]").as_str()))
        .or_else(|| fields.get(key))
        .copied()
}

pub fn count(key: &str, count: impl Into<localization::Value<'static>>) -> String {
    let mut arguments = Arguments::new();
    arguments.set("count", count);
    current().text_with(key, &arguments)
}

pub fn number(text: String) -> String {
    text.parse::<localization::Decimal>()
        .ok()
        .and_then(|decimal| formats_locale().format_decimal(&decimal).ok())
        .unwrap_or(text)
}

pub fn argument(value: &impl std::fmt::Display) -> String {
    value.to_string()
}

// These service replies are single literal labels. Avoid retaining the UI
// catalog in the registered processes after a cancellation or a retry.
fn literal_at(index: usize, key: &'static str) -> &'static str {
    let source = if index == 0 {
        ENGLISH
    } else {
        TRANSLATIONS[index - 1].1
    };
    source
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(" = ")?;
            (name == key && !value.contains('{')).then_some(value)
        })
        .unwrap_or_else(|| tr_at(index, key))
}

pub(crate) fn service_label(key: &'static str) -> &'static str {
    literal_at(current_label_index(), key)
}

#[test]
fn service_labels_match_fluent() {
    for index in 0..LABEL_LANGUAGES {
        for key in [
            "shell-authentication-was-cancelled",
            "shell-the-sign-in-was-cancelled",
            "shell-nobody-answered-in-time",
        ] {
            assert_eq!(literal_at(index, key), tr_at(index, key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_locale_falls_back_to_english_for_missing_shell_and_welcome_keys() {
        let mut builder = CatalogBuilder::new();
        builder.add_resource("en-US", ENGLISH).unwrap();
        builder.add_resource("en-US", WELCOME_ENGLISH).unwrap();
        builder
            .add_resource("qaa", "language-automatic = Auto-QAA\n")
            .unwrap();
        let loc = Localizer::new(
            builder.build(),
            vec!["qaa".parse().unwrap()],
            Locale::default(),
        );
        assert_eq!(loc.text("language-automatic"), "Auto-QAA");
        // Missing Shell key falls back to en-US.
        assert_eq!(loc.text("shell-formats-automatic"), english("shell-formats-automatic"));
        // Missing Welcome file/key falls back to en-US.
        let welcome_key = WELCOME_ENGLISH
            .lines()
            .find_map(|line| line.split_once(" = ").map(|(k, _)| k))
            .expect("at least one welcome key");
        assert_eq!(loc.text(welcome_key), english(welcome_key));
    }

    #[test]
    fn malformed_or_invalid_translation_is_skipped_with_english_fallback() {
        let cat = build_catalog(&[
            ("de.backup", "language-automatic = BrokenTag\n", None),
            ("qaa", "language-automatic = { }\n", Some("bad = { }\n")),
            ("qab", "language-automatic = Valid-QAB\n", Some("bad = { }\n")),
        ]);
        // Valid translation works; its malformed welcome file fell back to English.
        let qab = Localizer::new(cat.clone(), vec!["qab".parse().unwrap()], Locale::default());
        assert_eq!(qab.text("language-automatic"), "Valid-QAB");
        let welcome_key = WELCOME_ENGLISH
            .lines()
            .find_map(|line| line.split_once(" = ").map(|(k, _)| k))
            .expect("at least one welcome key");
        assert_eq!(qab.text(welcome_key), english(welcome_key));

        // Malformed translation falls back to English without panicking.
        let qaa = Localizer::new(cat, vec!["qaa".parse().unwrap()], Locale::default());
        assert_eq!(qaa.text("language-automatic"), english("language-automatic"));
    }

    #[test]
    fn language_registry_covers_all_discovered_translations() {
        assert_eq!(Language::ALL.len(), TRANSLATIONS.len() + 2);
        assert_eq!(Language::from_key("auto"), Some(Language::Automatic));
        assert_eq!(Language::from_key("en-US").map(Language::label), Some("English (United States)"));
        for (tag, _, _) in TRANSLATIONS {
            let lang = Language::from_key(tag).expect("discovered locale must be in Language::ALL");
            assert_eq!(lang.key(), tag);
            assert!(!lang.label().is_empty());
            assert!(!lang.posix_locale().is_empty());
        }
    }
}
