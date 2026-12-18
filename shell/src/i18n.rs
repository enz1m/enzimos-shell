use enzui_core::localization::{self, Arguments, Catalog, DateStyle, Locale, Localizer};
use std::{collections::BTreeMap, sync::OnceLock};

const ENGLISH: &str = include_str!("locales/en-US.ftl");
const WELCOME_ENGLISH: &str = include_str!("locales/welcome/en-US.ftl");

/// Process environment override shared by desktop applications.
pub const LOCALE_ENV: &str = "ENZUI_LOCALE";

/// Desktop translations by catalog tag: the Shell's catalog, then Welcome's.
/// British English holds only the messages that differ from American English.
pub(crate) const TRANSLATIONS: [(&str, &str, &str); 10] = [
    (
        "en-GB",
        include_str!("locales/en-GB.ftl"),
        include_str!("locales/welcome/en-GB.ftl"),
    ),
    (
        "de",
        include_str!("locales/de.ftl"),
        include_str!("locales/welcome/de.ftl"),
    ),
    (
        "es",
        include_str!("locales/es.ftl"),
        include_str!("locales/welcome/es.ftl"),
    ),
    (
        "fr",
        include_str!("locales/fr.ftl"),
        include_str!("locales/welcome/fr.ftl"),
    ),
    (
        "it",
        include_str!("locales/it.ftl"),
        include_str!("locales/welcome/it.ftl"),
    ),
    (
        "hu",
        include_str!("locales/hu.ftl"),
        include_str!("locales/welcome/hu.ftl"),
    ),
    (
        "nl",
        include_str!("locales/nl.ftl"),
        include_str!("locales/welcome/nl.ftl"),
    ),
    (
        "pl",
        include_str!("locales/pl.ftl"),
        include_str!("locales/welcome/pl.ftl"),
    ),
    (
        "pt-BR",
        include_str!("locales/pt-BR.ftl"),
        include_str!("locales/welcome/pt-BR.ftl"),
    ),
    (
        "sv",
        include_str!("locales/sv.ftl"),
        include_str!("locales/welcome/sv.ftl"),
    ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    Automatic,
    English,
    BritishEnglish,
    German,
    Spanish,
    French,
    Italian,
    Hungarian,
    Dutch,
    Polish,
    BrazilianPortuguese,
    Swedish,
}

impl Language {
    pub const ALL: [Self; 12] = [
        Self::Automatic,
        Self::English,
        Self::BritishEnglish,
        Self::German,
        Self::Spanish,
        Self::French,
        Self::Italian,
        Self::Hungarian,
        Self::Dutch,
        Self::Polish,
        Self::BrazilianPortuguese,
        Self::Swedish,
    ];

    /// Saved setting values, in [`Self::ALL`] order.
    pub const KEYS: [&'static str; 12] = [
        "auto", "en-US", "en-GB", "de", "es", "fr", "it", "hu", "nl", "pl", "pt-BR", "sv",
    ];

    pub fn key(self) -> &'static str {
        Self::KEYS[self as usize]
    }

    /// An empty override lets applications use the system locale.
    pub fn activation_locale(self) -> &'static str {
        match self {
            Self::Automatic => "",
            language => language.key(),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => tr("language-automatic"),
            Self::English => "English (United States)",
            Self::BritishEnglish => "English (United Kingdom)",
            Self::German => "Deutsch",
            Self::Spanish => "Español",
            Self::French => "Français",
            Self::Italian => "Italiano",
            Self::Hungarian => "Magyar",
            Self::Dutch => "Nederlands",
            Self::Polish => "Polski",
            Self::BrazilianPortuguese => "Português (Brasil)",
            Self::Swedish => "Svenska",
        }
    }

    fn preferred(self) -> Vec<Locale> {
        match self {
            Self::Automatic => {
                localization::preferred_locales_from_env(|key| std::env::var(key).ok())
            }
            language => vec![language.key().parse().expect("a supported locale")],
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

pub(crate) fn catalog() -> Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            Catalog::from_embedded(
                [("en-US", ENGLISH), ("en-US", WELCOME_ENGLISH)]
                    .into_iter()
                    .chain(
                        TRANSLATIONS
                            .into_iter()
                            .flat_map(|(tag, shell, welcome)| [(tag, shell), (tag, welcome)]),
                    ),
            )
            .expect("valid embedded language tags")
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
    localizer().select(language.preferred())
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
        let locale = LABEL_LOCALES[index].parse().expect("a supported locale");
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
            "shell-that-password-is-not-correct-try-again",
            "shell-the-sign-in-was-cancelled",
            "shell-nobody-answered-in-time",
        ] {
            assert_eq!(literal_at(index, key), tr_at(index, key));
        }
    }
}
