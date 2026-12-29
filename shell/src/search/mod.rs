use enzimos_shell::tr;
use enzimos_shell::{i18n::tr, settings_catalog::SearchRank};
pub const MAX_APP_RESULTS: usize = 2048;

pub mod calculator;
pub mod catalogue;
pub mod compositor;
pub mod files;
pub mod places;
pub mod preferences;
pub mod providers;

use enzui_core::palette::{self, MatchQuality};
pub use preferences::Category;
use preferences::Preferences;
use std::{path::PathBuf, sync::Arc};

pub const MAX_QUERY_CHARS: usize = 256;
/// The longest text handed to an app.
pub const MAX_TEXT_BYTES: usize = 8192;
pub const MAX_RESULTS: usize = 40;
const PARTITION_THRESHOLD: usize = 4096;
pub const WEB_SEARCH: &str = "web-search";
/// Scores from here on are loose matches, which come after everything else.
pub const LOOSE: u8 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppTarget {
    Prepared(String),
    Desktop {
        path: PathBuf,
        identity: catalogue::FileIdentity,
    },
}

impl AppTarget {
    pub fn desktop_id(&self) -> String {
        match self {
            Self::Prepared(id) if id == "enzimos-settings" => "dev.enzim.Settings".into(),
            Self::Prepared(id) => crate::catalog::desktop_id(id).unwrap_or(id).into(),
            Self::Desktop { path, .. } => {
                let stem = path.file_stem().unwrap_or_default();
                stem.to_string_lossy().into_owned()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowTarget {
    pub address: String,
    pub stable_id: String,
    pub pid: u32,
    pub start: u64,
    pub sidebar: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopAction {
    Overview,
    Launcher,
    Clipboard,
    Light(bool),
    Tiling(bool),
    Dnd(bool),
    NotificationCenter,
    ControlCenter,
    Dictation,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    App(AppTarget),
    Window(WindowTarget),
    Settings(&'static str),
    SettingsSection(&'static str),
    Desktop(DesktopAction),
    Copy(String),
    File {
        path: PathBuf,
        /// The file as it was when it was offered, if that was read.
        identity: Option<catalogue::FileIdentity>,
        directory: bool,
    },
    /// A folder opened in Files.
    Folder(PathBuf),
    Web(String),
    /// A question for the Assistant.
    Ask(String),
    /// One of an app's own results, opened by that app.
    Provider {
        provider: Box<providers::Declaration>,
        id: String,
        query: String,
        /// What was written for it, for an app that takes text.
        text: Option<String>,
    },
    /// The app's own search for the query.
    ProviderSearch {
        provider: Box<providers::Declaration>,
        query: String,
    },
}
/// An action an app's desktop entry offers, such as opening a new window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryAction {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    path: PathBuf,
    identity: catalogue::FileIdentity,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub category: Category,
    pub title: String,
    pub subtitle: String,
    pub verb: &'static str,
    pub icon: String,
    /// The application's own icon file from the icon theme, drawn instead of
    /// `icon` when present.
    pub image: Option<std::path::PathBuf>,
    pub(crate) theme_icon: Option<String>,
    pub(crate) file_target: Option<AppTarget>,
    pub(crate) legacy_dock_pin: Option<String>,
    pub target: Option<Target>,
    /// The app a result comes from, heading its group.
    pub source: Option<Arc<str>>,
    /// The desktop entry's actions, in the entry's order.
    pub actions: Vec<EntryAction>,
    /// Whether this item is a native app, Flatpak app, or Browser web app.
    pub app_kind: crate::web_apps::AppKind,
    /// When a file was last changed, in seconds, if that was read.
    pub changed: Option<i64>,
    normalized: Arc<String>,
    normalized_title: Arc<String>,
    settings_rank: Option<SearchRank>,
}
impl Item {
    pub fn new(
        id: impl Into<String>,
        category: Category,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        verb: &'static str,
        icon: impl Into<String>,
        target: Option<Target>,
    ) -> Self {
        let title = title.into();
        let subtitle = subtitle.into();
        Self {
            id: id.into(),
            category,
            normalized: Arc::new(palette::normalize(&format!("{title} {subtitle}"))),
            normalized_title: Arc::new(palette::normalize(&title)),
            settings_rank: None,
            title,
            subtitle,
            verb,
            icon: icon.into(),
            image: None,
            theme_icon: None,
            file_target: None,
            legacy_dock_pin: None,
            target,
            source: None,
            actions: Vec::new(),
            app_kind: crate::web_apps::AppKind::Native,
            changed: None,
        }
    }
    pub fn dock_pin_id(&self, contains: impl Fn(&str) -> bool) -> &str {
        self.legacy_dock_pin
            .as_deref()
            .filter(|id| contains(id) && !contains(&self.id))
            .unwrap_or(&self.id)
    }

    /// Whether this takes the query elsewhere instead of answering it.
    pub fn is_elsewhere(&self) -> bool {
        matches!(self.target, Some(Target::Ask(_))) || self.id == WEB_SEARCH
    }
    /// Whether this result can launch an installed application.
    pub fn is_installed_app(&self) -> bool {
        matches!(self.target, Some(Target::App(_)))
    }
    #[must_use]
    pub fn with_source(mut self, source: Arc<str>) -> Self {
        self.source = Some(source);
        self
    }
    #[must_use]
    pub fn with_image(mut self, image: Option<std::path::PathBuf>) -> Self {
        self.image = image;
        self
    }
    /// The same item under another title; what it is found by (its
    /// keywords and the old title among them) is kept.
    #[must_use]
    pub fn retitled(mut self, title: String) -> Self {
        self.normalized = Arc::new(format!(
            "{} {}",
            palette::normalize(&title),
            self.normalized
        ));
        self.normalized_title = Arc::new(palette::normalize(&title));
        self.title = title;
        self
    }
    #[must_use]
    pub fn search_terms(mut self, text: &str) -> Self {
        let limited: String = text.chars().take(1024 * 1024).collect();
        self.normalized = Arc::new(palette::normalize(&format!(
            "{} {}",
            self.normalized, limited
        )));
        self
    }
    #[must_use]
    pub fn with_settings_rank(mut self, rank: SearchRank) -> Self {
        self.settings_rank = Some(rank);
        self
    }
    pub fn action_hint(&self) -> String {
        if self.target.is_some() {
            format!("{} {}", self.verb, self.title)
        } else {
            self.subtitle.clone()
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub generation: u64,
    pub id: String,
}
/// Something that can be done with a result. The first one opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Open,
    ShowInFiles,
    Inside,
    /// The desktop entry's action with this id.
    Entry(String),
}
/// What the typed words are for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Purpose {
    /// Looking for anything; the best match is shown as a card.
    #[default]
    Find,
    /// Looking inside one app, whose answers are all rows.
    Within,
    /// Text for the app, which may be longer than a search.
    Text,
}
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub query: String,
    pub purpose: Purpose,
    pub category: Option<Category>,
    pub results: Vec<Item>,
    pub selected: Option<String>,
    /// What Enter does with the selected result, when it does not open it.
    pub act: Option<Act>,
    pub explicit_selection: bool,
    pub generation: u64,
    pub error: Option<String>,
}
impl Model {
    pub fn set_query(&mut self, query: String) -> bool {
        let (chars, bytes) = match self.purpose {
            Purpose::Text => (MAX_TEXT_BYTES, MAX_TEXT_BYTES),
            _ => (MAX_QUERY_CHARS, 1024),
        };
        if query.chars().count() > chars || query.len() > bytes || query.contains('\0') {
            self.error = Some(tr("shell-search-is-limited-to256-characters").into());
            self.results.clear();
            self.selected = None;
            self.act = None;
            self.invalidate();
            return false;
        }
        if self.query == query {
            return false;
        }
        self.query = query;
        self.error = None;
        self.explicit_selection = false;
        self.selected = None;
        self.act = None;
        self.invalidate();
        true
    }
    pub fn set_category(&mut self, category: Option<Category>) {
        self.category = category;
        self.explicit_selection = false;
        self.selected = None;
        self.act = None;
        self.invalidate();
    }
    pub fn invalidate(&mut self) {
        if let Some(next) = self.generation.checked_add(1) {
            self.generation = next;
        } else {
            self.results.clear();
            self.selected = None;
            self.error = Some(tr("shell-search-session-identities-exhausted").into());
        }
    }
    /// Shows `results`. What is selected stays selected while the query is the
    /// same, so an answer that comes late never changes what Enter opens.
    pub fn replace(&mut self, results: Vec<Item>) {
        let kept = self
            .selected
            .take()
            .filter(|id| results.iter().any(|item| &item.id == id));
        if kept.is_none() {
            self.act = None;
        }
        self.selected = kept.or_else(|| {
            (!self.explicit_selection)
                .then(|| results.first().map(|item| item.id.clone()))
                .flatten()
        });
        if self.results != results {
            self.results = results;
            self.invalidate();
        }
    }
    pub fn selected_index(&self) -> Option<usize> {
        self.results
            .iter()
            .position(|item| Some(&item.id) == self.selected.as_ref())
    }
    pub fn selected_item(&self) -> Option<&Item> {
        self.selected_index()
            .and_then(|index| self.results.get(index))
    }
    pub fn move_selection(&mut self, delta: isize) {
        if self.results.is_empty() {
            return;
        }
        let index = self.selected_index().map_or(0, |index| {
            index
                .saturating_add_signed(delta)
                .min(self.results.len() - 1)
        });
        let next = Some(self.results[index].id.clone());
        if self.selected != next {
            self.selected = next;
            self.act = None;
        }
        self.explicit_selection = true;
        self.invalidate();
    }
    pub fn ticket(&self, item: &Item) -> Ticket {
        Ticket {
            generation: self.generation,
            id: item.id.clone(),
        }
    }
    pub fn activate(&mut self, ticket: &Ticket) -> Result<Target, String> {
        if ticket.generation != self.generation {
            return Err(tr("shell-results-changed-choose-the-action-again").into());
        }
        let item = self
            .results
            .iter()
            .find(|item| item.id == ticket.id)
            .ok_or_else(|| tr("shell-this-result-is-no-longer-available"))?;
        let result = item.target.clone().ok_or_else(|| {
            if item.subtitle.is_empty() {
                tr("shell-this-action-is-unavailable").into()
            } else {
                item.subtitle.clone()
            }
        });
        self.selected = Some(ticket.id.clone());
        self.explicit_selection = true;
        self.invalidate();
        result
    }
    /// Whether the first result is shown as a card with its actions.
    pub fn has_card(&self) -> bool {
        self.purpose == Purpose::Find
            && !self.query.trim().is_empty()
            && self
                .results
                .first()
                .is_some_and(|item| !item.is_elsewhere())
    }
    /// The heading above a result: the app's name for results from inside an
    /// app, the category otherwise.
    pub fn heading(&self, index: usize) -> Option<&str> {
        let item = self.results.get(index)?;
        let group = |other: &Item| {
            (
                other.category,
                other.settings_rank.is_some(),
                other.source.clone(),
            )
        };
        let card = self.has_card();
        let opens = match index.checked_sub(1) {
            None => !card && self.results.iter().any(|other| group(other) != group(item)),
            Some(0) if card => true,
            Some(before) => group(&self.results[before]) != group(item),
        };
        opens.then(|| {
            item.source
                .as_deref()
                .unwrap_or_else(|| match item.settings_rank {
                    Some(_) => tr("shell-settings"),
                    None => item.category.label(),
                })
        })
    }
}
/// [`subsequence_chars`] over ASCII text and token bytes.
fn subsequence_ascii(text: &[u8], token: &[u8]) -> bool {
    if token.len() < 2 || text.len() < token.len() {
        return false;
    }
    let mut ti = 0;
    let mut prev_alnum = false;
    for &b in text {
        let alnum = b.is_ascii_alphanumeric();
        if alnum && !prev_alnum && b == token[ti] {
            ti += 1;
            if ti == token.len() {
                return true;
            }
        }
        prev_alnum = alnum;
    }
    let run = token.len() + (token.len() / 2).max(2);
    let first = token[0];
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].iter().position(|&b| b == first) {
        let start = search_from + rel;
        search_from = start + 1;
        let limit = start.saturating_add(run).min(text.len());
        let mut at = start;
        let mut matched = true;
        for &wanted in &token[1..] {
            if at + 1 >= limit {
                matched = false;
                break;
            }
            if let Some(step) = text[at + 1..limit].iter().position(|&b| b == wanted) {
                at += step + 1;
            } else {
                matched = false;
                break;
            }
        }
        if matched {
            return true;
        }
    }
    false
}

/// The loose match under the exact ones: `token` as the initials of the
/// title's words ("lw" for LibreOffice Writer), or as its letters in order
/// within a short run ("firfox" for Firefox). Letters scattered across the
/// whole title do not count: "fire" is not LibreOffice Impress.
fn subsequence_chars(text: &[char], token: &[char]) -> bool {
    if token.len() < 2 || text.len() < token.len() {
        return false;
    }
    let mut initials = text
        .iter()
        .enumerate()
        .filter(|(index, ch)| {
            ch.is_alphanumeric() && (*index == 0 || !text[index - 1].is_alphanumeric())
        })
        .map(|(_, ch)| *ch);
    if token
        .iter()
        .all(|wanted| initials.by_ref().any(|initial| initial == *wanted))
    {
        return true;
    }
    let run = token.len() + (token.len() / 2).max(2);
    (0..text.len())
        .filter(|start| text[*start] == token[0])
        .any(|start| {
            let limit = start.saturating_add(run).min(text.len());
            let mut at = start;
            token[1..].iter().all(|wanted| {
                at + 1 < limit
                    && text[at + 1..limit]
                        .iter()
                        .position(|ch| ch == wanted)
                        .is_some_and(|step| {
                            at += step + 1;
                            true
                        })
            })
        })
}

fn one_edit_apart(query: &str, word: &str) -> bool {
    if query.len().abs_diff(word.len()) > 4 {
        return false;
    }
    let mut left = query.chars();
    let mut right = word.chars();
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => {
                let left = left.as_str();
                let right = right.as_str();
                return left == right
                    || left.strip_prefix(b) == Some(right)
                    || right.strip_prefix(a) == Some(left)
                    || left
                        .strip_prefix(b)
                        .zip(right.strip_prefix(a))
                        .is_some_and(|(left, right)| left == right);
            }
            (Some(_), None) => return left.as_str().is_empty(),
            (None, Some(_)) => return right.as_str().is_empty(),
            (None, None) => return false,
        }
    }
}

struct PreparedToken<'a> {
    raw: &'a str,
    chars: Vec<char>,
}

impl<'a> PreparedToken<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            raw,
            chars: raw.chars().collect(),
        }
    }

    fn matches(&self, text: &str, text_chars: &mut Vec<char>) -> bool {
        if text.is_ascii() && self.raw.is_ascii() {
            return subsequence_ascii(text.as_bytes(), self.raw.as_bytes());
        }
        text_chars.clear();
        text_chars.extend(text.chars());
        subsequence_chars(text_chars, &self.chars)
    }
}
/// Apps offered first until the person has used some, in this order.
const EVERYDAY_APPS: [&str; 13] = [
    "dev.enzim.Browser",
    "dev.enzim.Files",
    "dev.enzim.Mail",
    "dev.enzim.Messages",
    "dev.enzim.Calendar",
    "dev.enzim.Photos",
    "dev.enzim.Music",
    "dev.enzim.Text",
    "dev.enzim.Maps",
    "dev.enzim.Store",
    "dev.enzim.Settings",
    "dev.enzim.Terminal",
    "dev.enzim.Calculator",
];
/// Installed apps, favorites and the most used first.
pub fn browse_installed_apps<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    preferences: &Preferences,
    limit: usize,
) -> Vec<Item> {
    rank_bounded(
        items
            .into_iter()
            .filter(|item| item.category == Category::Apps && item.target.is_some()),
        "",
        Some(Category::Apps),
        preferences,
        limit,
    )
    .into_iter()
    .map(|(_, item)| item)
    .collect()
}
/// The items that answer `query`, best first, with their scores.
pub fn rank<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    query: &str,
    category: Option<Category>,
    preferences: &Preferences,
) -> Vec<(u8, Item)> {
    rank_bounded(items, query, category, preferences, MAX_RESULTS)
}
fn starts_word(text: &str, token: &str) -> bool {
    !token.is_empty()
        && text.match_indices(token).any(|(at, _)| {
            text.split_at(at)
                .0
                .chars()
                .next_back()
                .is_none_or(|before| !before.is_alphanumeric())
        })
}
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

/// Whether `query` is the first letters of the name's words, counting capitals
/// inside a word: "vsc" for Visual Studio Code, "low" for LibreOffice Writer.
fn is_initials(title: &str, query: &str) -> bool {
    if query.chars().count() < 2 || !query.chars().all(char::is_alphanumeric) {
        return false;
    }
    let normalized = palette::normalize(title);
    let mut of_words = words(&normalized).filter_map(|word| word.chars().next());
    if query.chars().all(|wanted| of_words.next() == Some(wanted)) {
        return true;
    }
    let mut humps = String::new();
    let mut before = ' ';
    for c in title.chars() {
        if c.is_alphanumeric()
            && (!before.is_alphanumeric() || c.is_uppercase() && !before.is_uppercase())
        {
            humps.push(c);
        }
        before = c;
    }
    palette::normalize(&humps).starts_with(query)
}

/// Whether `token` is a word of the name, or its beginning, but for one slip.
fn nearly_starts_word(title: &str, token: &str) -> bool {
    let length = token.chars().count();
    length >= 4
        && words(title).any(|word| {
            word.chars().next() == token.chars().next()
                && [length - 1, length, length + 1].into_iter().any(|end| {
                    let start = word
                        .char_indices()
                        .nth(end)
                        .map_or(word, |(at, _)| word.split_at(at).0);
                    one_edit_apart(token, start)
                })
        })
}

/// How well an app answers the query, best first.
fn app_score(
    item: &Item,
    query: &str,
    tokens: &[PreparedToken<'_>],
    picked: u32,
    text: &mut Vec<char>,
) -> Option<u8> {
    let title = item.normalized_title.as_str();
    let all = |matches: &dyn Fn(&str) -> bool| tokens.iter().all(|token| matches(token.raw));
    let score = if title == query {
        1
    } else if title.starts_with(query) {
        2
    } else if all(&|token| starts_word(title, token)) {
        3
    } else if is_initials(&item.title, query) {
        4
    } else if all(&|token| title.contains(token)) {
        5
    } else if all(&|token| starts_word(title, token) || nearly_starts_word(title, token)) {
        6
    } else if all(&|token| starts_word(&item.normalized, token)) {
        7
    } else if tokens.iter().all(|token| token.chars.len() >= 2)
        && tokens.iter().all(|token| token.matches(title, text))
    {
        LOOSE
    } else if all(&|token| item.normalized.contains(token)) {
        LOOSE + 1
    } else {
        return None;
    };
    Some(if picked > 1 { 0 } else { score })
}

/// Whether every typed word starts a word of `text`.
fn starts_words(text: &str, words: &[String]) -> bool {
    words.iter().all(|typed| starts_word(text, typed))
}

fn rank_bounded<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    query: &str,
    category: Option<Category>,
    preferences: &Preferences,
    limit: usize,
) -> Vec<(u8, Item)> {
    let query = palette::normalize(query.trim());
    let words = palette::tokens(&query);
    let prepared_tokens: Vec<PreparedToken<'_>> = words
        .iter()
        .map(|w| PreparedToken::new(w.as_str()))
        .collect();
    let can_subsequence =
        !prepared_tokens.is_empty() && prepared_tokens.iter().all(|token| token.chars.len() >= 2);
    let mut text_chars = Vec::new();
    let familiar =
        crate::settings_catalog::familiar(&query).and_then(|alias| match alias.destination {
            crate::settings_catalog::SearchDestination::External(app) => Some(app.id()),
            _ => None,
        });
    let alias = preferences.aliases.get(&query);
    let pick = preferences
        .picks
        .get(&query)
        .filter(|_| preferences.recent && !query.is_empty());
    let mut scored = Vec::new();
    for (ordinal, item) in items.into_iter().enumerate() {
        if !preferences.shows(item.category)
            || category.is_some_and(|category| category != item.category)
        {
            continue;
        }
        let picked = pick
            .filter(|pick| pick.id == item.id)
            .map_or(0, |pick| pick.times);
        let score = if alias == Some(&item.id) {
            0
        } else if let Some(id) = familiar
            && let Some(Target::App(target)) = &item.target
            && target.desktop_id() == id
        {
            1
        } else if item.is_installed_app() && !query.is_empty() {
            match app_score(item, &query, &prepared_tokens, picked, &mut text_chars) {
                Some(score) => score,
                None => continue,
            }
        } else if let Some(rank) = item.settings_rank {
            match rank {
                _ if picked > 1 => 0,
                SearchRank::SectionName | SearchRank::ControlLabel | SearchRank::Context
                    if !starts_words(&item.normalized, &words) =>
                {
                    LOOSE
                }
                SearchRank::ExactPage => 1,
                SearchRank::PagePrefix => 2,
                SearchRank::SectionName => 3,
                SearchRank::ControlLabel => 4,
                SearchRank::Context => 5,
            }
        } else if picked > 1 {
            0
        } else if item.normalized_title.as_str() == query {
            1
        } else if palette::matches_tokens(&item.normalized, &words) {
            match palette::quality(&item.normalized_title, &query) {
                Some(MatchQuality::Prefix) => 2,
                Some(MatchQuality::Word) => 3,
                _ => 4,
            }
        } else if can_subsequence
            && prepared_tokens
                .iter()
                .all(|token| token.matches(&item.normalized_title, &mut text_chars))
        {
            LOOSE
        } else {
            continue;
        };
        let favorite = preferences.favorites.contains(&item.id);
        let usage = if preferences.recent {
            preferences
                .usage
                .get(&item.id)
                .copied()
                .unwrap_or(0)
                .min(1000)
        } else {
            0
        };
        scored.push((
            (
                score >= LOOSE,
                !query.is_empty() && !item.is_installed_app(),
                score,
                picked == 0,
                item.target.is_none(),
                !favorite,
                std::cmp::Reverse(usage),
                if query.is_empty() {
                    Category::ALL
                        .iter()
                        .position(|category| *category == item.category)
                        .unwrap_or(7)
                } else {
                    0
                },
                item.theme_icon
                    .as_deref()
                    .and_then(|icon| EVERYDAY_APPS.iter().position(|app| *app == icon))
                    .unwrap_or(EVERYDAY_APPS.len()),
                (
                    if item.settings_rank.is_some() {
                        ordinal
                    } else {
                        0
                    },
                    item.normalized_title.as_str(),
                    item.id.as_str(),
                    ordinal,
                ),
            ),
            item,
        ));
    }
    if scored.len() > limit && scored.len() > PARTITION_THRESHOLD {
        scored.select_nth_unstable_by(limit, |a, b| a.0.cmp(&b.0));
        scored.truncate(limit);
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0));
    scored
        .into_iter()
        .take(limit)
        .map(|(key, item)| (key.2, item.clone()))
        .collect()
}

/// Rows shown for a kind of result while everything is searched.
fn room(category: Category) -> usize {
    match category {
        Category::Apps => 6,
        Category::Files => 5,
        _ => 3,
    }
}

/// Puts scored results in the order they are shown: apps, then the other kinds
/// by their best match, and at the end what only matches loosely.
pub fn arrange(ranked: Vec<(u8, Item)>, limited: bool) -> Vec<Item> {
    struct Group {
        loose: bool,
        best: u8,
        category: Category,
        settings: bool,
        items: Vec<Item>,
    }
    let mut groups: Vec<Group> = Vec::new();
    for (score, item) in ranked {
        let loose = score >= LOOSE;
        let best = match score {
            0 => 0,
            _ if item.category == Category::Apps && !loose => 1,
            score => score + 1,
        };
        let settings = item.settings_rank.is_some();
        let known = groups.iter_mut().find(|group| {
            group.loose == loose && group.category == item.category && group.settings == settings
        });
        if let Some(group) = known {
            group.best = group.best.min(best);
            group.items.push(item);
        } else {
            groups.push(Group {
                loose,
                best,
                category: item.category,
                settings,
                items: vec![item],
            });
        }
    }
    // Loose matches only help when there is nothing else.
    let strong: usize = groups
        .iter()
        .filter(|group| !group.loose)
        .map(|group| group.items.len())
        .sum();
    groups.retain(|group| !limited || !group.loose || strong == 0);
    groups.sort_by_key(|group| {
        (
            group.loose,
            group.best,
            Category::ALL
                .iter()
                .position(|known| *known == group.category),
        )
    });
    groups
        .into_iter()
        .flat_map(|group| {
            let most = if limited {
                room(group.category)
            } else {
                MAX_RESULTS
            };
            group.items.into_iter().take(most)
        })
        .take(MAX_RESULTS)
        .collect()
}

pub fn alias_target<'a>(
    query: &str,
    category: Option<Category>,
    preferences: &'a Preferences,
) -> Option<&'a String> {
    let id = preferences.aliases.get(&palette::normalize(query.trim()))?;
    let source = if id.starts_with("app:") {
        Category::Apps
    } else {
        Category::Actions
    };
    category
        .is_none_or(|category| category == source)
        .then_some(id)
}
pub fn utility_results(
    query: &str,
    category: Option<Category>,
    preferences: &Preferences,
) -> Vec<Item> {
    let mut results = Vec::new();
    let query = query.trim();
    if alias_target(query, category, preferences).is_some() {
        return results;
    }
    if preferences.shows(Category::Calculator)
        && category.is_none_or(|value| value == Category::Calculator)
        && !query.is_empty()
        && let Some(answer) = calculator::evaluate(query)
    {
        results.push(match answer {
            Ok(answer) => Item::new(
                "calculation",
                Category::Calculator,
                answer.value.clone(),
                answer.detail,
                tr("shell-copy"),
                "calculator",
                Some(Target::Copy(answer.value)),
            ),
            Err(error) => Item::new(
                "calculation-error",
                Category::Calculator,
                tr("shell-check-expression"),
                error,
                "",
                "calculator",
                None,
            ),
        });
    }
    if preferences.shows(Category::Web)
        && category.is_none_or(|value| value == Category::Web)
        && !query.is_empty()
    {
        if query.contains("://") && web_url(query).is_none() {
            results.push(Item::new(
                "web-invalid",
                Category::Web,
                tr("shell-address-cannot-be-opened"),
                tr("shell-use-an-http-s-address-without-credentials-or-control-characters"),
                "",
                "globe",
                None,
            ));
            return results;
        }
        let (id, title, subtitle, url) = if let Some(url) = web_url(query) {
            (
                "web-address",
                query.to_owned(),
                tr("shell-open-this-http-s-address-in-the-default-browser").to_owned(),
                url,
            )
        } else {
            let search = query.trim_start_matches('?').trim();
            let escaped: String = search
                .bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect();
            (
                WEB_SEARCH,
                tr!("shell-search-with-for", "arg0" => preferences.web_provider.label().to_owned(), "arg1" => search.to_owned()),
                String::new(),
                format!("{}{escaped}", preferences.web_provider.prefix()),
            )
        };
        results.push(Item::new(
            id,
            Category::Web,
            title,
            subtitle,
            tr("shell-open"),
            "globe",
            Some(Target::Web(url)),
        ));
    }
    results
}
pub fn web_url(value: &str) -> Option<String> {
    if value.len() > 2048 || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let host = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))?
        .split(['/', '?', '#'])
        .next()?;
    (!host.is_empty() && !host.contains('@') && !host.starts_with('-') && !host.contains('\\'))
        .then(|| value.to_owned())
}
pub type Inventory = Arc<Vec<Item>>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subsequence_paths_match_reference() {
        fn reference(text: &str, token: &str) -> bool {
            let token: Vec<char> = token.chars().collect();
            if token.len() < 2 {
                return false;
            }
            let text: Vec<char> = text.chars().collect();
            let mut initials = text
                .iter()
                .enumerate()
                .filter(|(index, ch)| {
                    ch.is_alphanumeric() && (*index == 0 || !text[index - 1].is_alphanumeric())
                })
                .map(|(_, ch)| *ch);
            if token
                .iter()
                .all(|wanted| initials.by_ref().any(|initial| initial == *wanted))
            {
                return true;
            }
            let run = token.len() + (token.len() / 2).max(2);
            (0..text.len())
                .filter(|start| text[*start] == token[0])
                .any(|start| {
                    let mut at = start;
                    token[1..].iter().all(|wanted| {
                        text[at + 1..]
                            .iter()
                            .position(|ch| ch == wanted)
                            .is_some_and(|step| {
                                at += step + 1;
                                at - start < run
                            })
                    })
                })
        }
        const ASCII: [char; 6] = ['a', 'b', 'f', ' ', '-', '1'];
        const MIXED: [char; 9] = ['a', 'b', 'f', ' ', '-', '1', 'é', 'ж', '中'];
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as usize
        };
        let mut text_chars = Vec::new();
        for round in 0..200_000 {
            let alphabet: &[char] = if round % 2 == 0 { &ASCII } else { &MIXED };
            let text: String = (0..next(14))
                .map(|_| alphabet[next(alphabet.len())])
                .collect();
            let token_alphabet: &[char] = if round % 3 == 0 { &MIXED } else { &ASCII };
            let token: String = (0..next(6))
                .map(|_| token_alphabet[next(token_alphabet.len())])
                .collect();
            assert_eq!(
                PreparedToken::new(&token).matches(&text, &mut text_chars),
                reference(&text, &token),
                "{text:?} {token:?}"
            );
        }
    }

    #[test]
    fn apps_come_first_and_by_how_their_name_matches() {
        let app = |name: &str, terms: &str| {
            Item::new(
                format!("app:{name}"),
                Category::Apps,
                name,
                "",
                "Open",
                "",
                Some(Target::App(AppTarget::Prepared(name.into()))),
            )
            .search_terms(terms)
        };
        let items = [
            app("LibreOffice Writer", "document"),
            app("Total Finder", ""),
            app("Files", "folder manager"),
            app("Firefox", "browser internet"),
            app("Visual Studio Code", "editor"),
            Item::new(
                "window:1",
                Category::Windows,
                "Firefox",
                "",
                "",
                "",
                Some(Target::Window(WindowTarget {
                    address: String::new(),
                    stable_id: String::new(),
                    pid: 1,
                    start: 1,
                    sidebar: None,
                })),
            ),
        ];
        let mut preferences = Preferences::default();
        let found = |query: &str, preferences: &Preferences| -> Vec<String> {
            arrange(rank(&items, query, None, preferences), true)
                .into_iter()
                .map(|item| item.id)
                .collect()
        };
        let first = |query: &str, preferences: &Preferences| found(query, preferences).remove(0);
        assert_eq!(
            found("fi", &preferences)[..4],
            [
                "app:Files",
                "app:Firefox",
                "app:Total Finder",
                "app:LibreOffice Writer"
            ]
        );
        for (query, name) in [
            ("firefox", "app:Firefox"),
            ("vsc", "app:Visual Studio Code"),
            ("low", "app:LibreOffice Writer"),
            ("wri", "app:LibreOffice Writer"),
            ("fierf", "app:Firefox"),
            ("internet", "app:Firefox"),
        ] {
            assert_eq!(first(query, &preferences), name, "{query}");
        }
        preferences.usage.insert("app:Firefox".into(), 3);
        assert_eq!(first("fi", &preferences), "app:Firefox");
        for _ in 0..2 {
            let pick = preferences::Change::RecordPick("fi".into(), "app:Total Finder".into());
            preferences.preview(&pick).unwrap();
        }
        assert_eq!(first("fi", &preferences), "app:Total Finder");
    }
}
