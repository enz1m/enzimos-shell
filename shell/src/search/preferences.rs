use enzimos_shell::{chooser_places, i18n::tr};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Apps,
    Windows,
    Actions,
    Calculator,
    Files,
    /// Results from inside apps, through their search providers.
    InApps,
    Clipboard,
    Web,
}
impl Category {
    pub const ALL: [Self; 8] = [
        Self::Apps,
        Self::Windows,
        Self::Actions,
        Self::Calculator,
        Self::Files,
        Self::InApps,
        Self::Clipboard,
        Self::Web,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Apps => "apps",
            Self::Windows => "windows",
            Self::Actions => "actions",
            Self::Calculator => "calculator",
            Self::Files => "files",
            Self::InApps => "in_apps",
            Self::Clipboard => "clipboard",
            Self::Web => "web",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Apps => tr("shell-apps"),
            Self::Windows => tr("shell-windows"),
            Self::Actions => tr("shell-actions"),
            Self::Calculator => tr("shell-calculator"),
            Self::Files => tr("shell-files"),
            Self::InApps => tr("shell-in-apps"),
            Self::Clipboard => tr("shell-clipboard"),
            Self::Web => tr("shell-web"),
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|category| category.key() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub enabled: bool,
    pub animations: bool,
    pub background_fade: bool,
    pub compact: bool,
    pub rows: u8,
    pub categories: Vec<Category>,
    /// The folders file search looks in; none chosen means the usual ones.
    pub roots: Option<Vec<String>>,
    pub exclusions: Vec<String>,
    pub recent: bool,
    pub usage: BTreeMap<String, u32>,
    /// The apps opened last, the latest first.
    pub opened: Vec<String>,
    /// What the person last chose for the words they typed.
    pub picks: BTreeMap<String, Pick>,
    /// Apps pinned to the launcher's first rows, in order, and favorite
    /// settings and actions.
    pub favorites: Vec<String>,
    /// Folders pinned beside the apps, and the usual ones removed from there.
    pub places: Vec<String>,
    pub places_hidden: Vec<String>,
    pub aliases: BTreeMap<String, String>,
    pub clipboard_minutes: u16,
    pub clipboard_generation: u64,
    pub web_provider: WebProvider,
    /// Search providers (by desktop entry ID) the person switched on or off;
    /// the rest follow [`Preferences::provider_on`]'s default.
    pub provider_choices: BTreeMap<String, bool>,
    /// Tracks offered built-in sources so newly introduced sources default on only once.
    #[serde(default)]
    pub sources: u8,
}
const SOURCES: u8 = 2;
const MAX_PICKS: usize = 128;
const MAX_OPENED: usize = 8;
const PICK_CHARS: usize = 32;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub id: String,
    pub times: u32,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            animations: true,
            background_fade: true,
            compact: false,
            rows: 8,
            categories: vec![
                Category::Apps,
                Category::Windows,
                Category::Actions,
                Category::Calculator,
                Category::Files,
                Category::InApps,
                Category::Web,
            ],
            roots: None,
            exclusions: Vec::new(),
            recent: true,
            usage: BTreeMap::new(),
            opened: Vec::new(),
            picks: BTreeMap::new(),
            favorites: Vec::new(),
            places: Vec::new(),
            places_hidden: Vec::new(),
            aliases: BTreeMap::new(),
            clipboard_minutes: 30,
            clipboard_generation: 0,
            web_provider: WebProvider::default(),
            provider_choices: BTreeMap::new(),
            sources: SOURCES,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebProvider {
    #[default]
    DuckDuckGo,
    Google,
    Wikipedia,
}
impl WebProvider {
    pub const ALL: [Self; 3] = [Self::DuckDuckGo, Self::Google, Self::Wikipedia];
    pub fn label(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Google => tr("shell-google"),
            Self::Wikipedia => tr("shell-wikipedia"),
        }
    }
    pub fn prefix(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
            Self::Google => "https://www.google.com/search?q=",
            Self::Wikipedia => "https://en.wikipedia.org/w/index.php?search=",
        }
    }
}
#[derive(Clone, Debug)]
pub enum Change {
    Enabled(bool),
    Animations(bool),
    BackgroundFade(bool),
    Compact(bool),
    Rows(u8),
    Category(Category, bool),
    Roots(Vec<String>),
    Exclusions(Vec<String>),
    Root(String, bool),
    ExcludedRoot(String, bool),
    Recent(bool),
    ClearUsage,
    RecordUse(String),
    /// What was chosen for a query.
    RecordPick(String, String),
    Favorite(String, bool),
    /// The pinned apps in their new order.
    ArrangeApps(Vec<String>),
    /// A folder shown beside the apps or not.
    Place(String, bool),
    Alias(String, Option<String>),
    ClipboardMinutes(u16),
    ClearClipboard,
    WebProvider(WebProvider),
    /// A search provider (desktop entry ID) on or off.
    Provider(String, bool),
    Reset,
}
impl Change {
    pub fn same_key(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Category(a, _), Self::Category(b, _)) => a == b,
            (Self::Favorite(a, _), Self::Favorite(b, _))
            | (Self::Alias(a, _), Self::Alias(b, _))
            | (Self::Root(a, _), Self::Root(b, _))
            | (Self::ExcludedRoot(a, _), Self::ExcludedRoot(b, _))
            | (Self::Place(a, _), Self::Place(b, _))
            | (Self::Provider(a, _), Self::Provider(b, _)) => a == b,
            (Self::RecordUse(_), Self::RecordUse(_))
            | (Self::RecordPick(..), Self::RecordPick(..)) => false,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}
fn stable_key(value: &str) -> bool {
    value.len() <= 256
        && ["app:", "setting:", "action:"]
            .iter()
            .any(|prefix| value.starts_with(prefix))
        && !value.chars().any(char::is_control)
}
fn alias_key(value: &str) -> bool {
    (2..=16).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}
fn provider_key(value: &str) -> bool {
    value.len() <= 255
        && value.strip_suffix(".desktop").is_some_and(|stem| {
            !stem.is_empty()
                && stem
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        })
}
fn paths(values: &[String], most: usize) -> bool {
    values.len() <= most
        && values.iter().all(|value| {
            value.len() <= 2048
                && Path::new(value).is_absolute()
                && !value.chars().any(char::is_control)
                && value != "/"
        })
        && values
            .iter()
            .enumerate()
            .all(|(index, value)| !values[..index].contains(value))
}
impl Preferences {
    /// Uses the saved provider choice or its protocol-specific default.
    pub fn provider_on(&self, desktop_id: &str, default: bool) -> bool {
        self.provider_choices
            .get(desktop_id)
            .copied()
            .unwrap_or(default)
    }
    /// The folders file search looks in.
    pub fn search_folders(&self) -> Vec<String> {
        self.roots
            .clone()
            .unwrap_or_else(chooser_places::search_folders)
    }
    pub fn shows(&self, category: Category) -> bool {
        self.enabled && self.categories.contains(&category)
    }
    /// Offers enabled categories plus the active filter, even if that filter was disabled.
    pub fn offered_categories(&self, current: Option<Category>) -> Vec<Category> {
        Category::ALL
            .iter()
            .copied()
            .filter(|category| self.shows(*category) || current == Some(*category))
            .collect()
    }
    pub fn from_json(value: Option<&serde_json::Value>) -> Result<Self, String> {
        let Some(value) = value else {
            return Ok(Self::default());
        };
        let mut result: Self = serde_json::from_value(value.clone())
            .map_err(|_| tr("shell-invalid-quick-search-preferences"))?;
        // The older sources schema predates app-provided results.
        if result.sources < 1
            && !result.categories.contains(&Category::InApps)
            && result.categories.len() < Category::ALL.len()
        {
            result.categories.push(Category::InApps);
        }
        // Files were off until folders had been chosen.
        if result.sources < 2 {
            result.roots = result.roots.filter(|roots| !roots.is_empty());
            if !result.categories.contains(&Category::Files) {
                result.categories.push(Category::Files);
            }
        }
        result.sources = result.sources.max(SOURCES);
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<(), String> {
        if !(4..=12).contains(&self.rows)
            || !(1..=1440).contains(&self.clipboard_minutes)
            || self.categories.len() > Category::ALL.len()
            || self.provider_choices.len() > 64
            || self.provider_choices.keys().any(|key| !provider_key(key))
            || self
                .categories
                .iter()
                .enumerate()
                .any(|(i, c)| self.categories[..i].contains(c))
            || !paths(self.roots.as_deref().unwrap_or_default(), 8)
            || !paths(&self.exclusions, 8)
            || !paths(&self.places, super::places::MAX_PLACES)
            || !paths(&self.places_hidden, super::places::MAX_PLACES)
            || self.usage.len() > 128
            || self.opened.len() > MAX_OPENED
            || self.opened.iter().any(|key| !stable_key(key))
            || self.picks.len() > MAX_PICKS
            || self
                .picks
                .iter()
                .any(|(query, pick)| query.chars().count() > PICK_CHARS || !stable_key(&pick.id))
            || self.favorites.len() > 32
            || self.aliases.len() > 32
            || self.usage.keys().any(|key| !stable_key(key))
            || self.favorites.iter().any(|key| !stable_key(key))
            || self
                .favorites
                .iter()
                .enumerate()
                .any(|(i, key)| self.favorites[..i].contains(key))
            || self
                .aliases
                .iter()
                .any(|(key, value)| !alias_key(key) || !stable_key(value))
        {
            return Err(tr("shell-quick-search-preferences-exceed-their-limits").into());
        }
        Ok(())
    }
    pub fn preview(&mut self, change: &Change) -> Result<(), String> {
        let mut next = self.clone();
        match change {
            Change::Enabled(value) => next.enabled = *value,
            Change::Animations(value) => next.animations = *value,
            Change::BackgroundFade(value) => next.background_fade = *value,
            Change::Compact(value) => next.compact = *value,
            Change::Rows(value) => next.rows = *value,
            Change::Category(category, value) => {
                next.categories.retain(|entry| entry != category);
                if *value {
                    next.categories.push(*category);
                }
            }
            Change::Roots(value) => next.roots = Some(value.clone()),
            Change::Exclusions(value) => next.exclusions.clone_from(value),
            Change::Root(path, add) | Change::ExcludedRoot(path, add) => {
                let roots = if matches!(change, Change::Root(..)) {
                    next.roots
                        .get_or_insert_with(chooser_places::search_folders)
                } else {
                    &mut next.exclusions
                };
                roots.retain(|root| root != path);
                if *add {
                    roots.push(path.clone());
                }
            }
            Change::Recent(value) => {
                next.recent = *value;
                if !value {
                    next.usage.clear();
                    next.opened.clear();
                    next.picks.clear();
                }
            }
            Change::ClearUsage => {
                next.usage.clear();
                next.opened.clear();
                next.picks.clear();
            }
            Change::RecordUse(key) if next.recent && stable_key(key) => {
                if next.usage.contains_key(key) || next.usage.len() < 128 {
                    let count = next.usage.entry(key.clone()).or_default();
                    *count = count.saturating_add(1);
                }
                if key.starts_with("app:") {
                    next.opened.retain(|entry| entry != key);
                    next.opened.insert(0, key.clone());
                    next.opened.truncate(MAX_OPENED);
                }
            }
            Change::RecordPick(query, id)
                if next.recent && stable_key(id) && query.chars().count() <= PICK_CHARS =>
            {
                if next.picks.len() >= MAX_PICKS && !next.picks.contains_key(query) {
                    let rarest = next
                        .picks
                        .iter()
                        .min_by_key(|(_, pick)| pick.times)
                        .map(|(query, _)| query.clone());
                    if let Some(rarest) = rarest {
                        next.picks.remove(&rarest);
                    }
                }
                let pick = next.picks.entry(query.clone()).or_insert_with(|| Pick {
                    id: id.clone(),
                    times: 0,
                });
                if pick.id == *id {
                    pick.times = pick.times.saturating_add(1);
                } else {
                    *pick = Pick {
                        id: id.clone(),
                        times: 1,
                    };
                }
            }
            Change::RecordUse(_) | Change::RecordPick(..) => {}
            Change::Favorite(key, value) => {
                next.favorites.retain(|entry| entry != key);
                if *value {
                    next.favorites.push(key.clone());
                }
            }
            Change::ArrangeApps(apps) => {
                next.favorites
                    .retain(|entry| !entry.starts_with("app:") || !apps.contains(entry));
                let rest = std::mem::take(&mut next.favorites);
                next.favorites = apps.iter().cloned().chain(rest).collect();
            }
            Change::Place(path, shown) => {
                next.places.retain(|entry| entry != path);
                next.places_hidden.retain(|entry| entry != path);
                // Folders that are gone cannot be removed by hand, so they
                // give way when a list is full.
                if *shown {
                    if next.places.len() >= super::places::MAX_PLACES {
                        next.places.retain(|entry| Path::new(entry).is_dir());
                    }
                    next.places.push(path.clone());
                } else if chooser_places::is_offered(Path::new(path)) {
                    if next.places_hidden.len() >= super::places::MAX_PLACES {
                        next.places_hidden
                            .retain(|entry| chooser_places::is_offered(Path::new(entry)));
                    }
                    next.places_hidden.push(path.clone());
                }
            }
            Change::Alias(key, value) => {
                let key = key.trim().to_ascii_lowercase();
                if let Some(value) = value {
                    if !alias_key(&key) {
                        return Err(
                            tr("shell-use-2-16-letters-a-z-or-digits-for-a-quick-key").into()
                        );
                    }
                    if next
                        .aliases
                        .get(&key)
                        .is_some_and(|current| current != value)
                    {
                        return Err(tr("shell-quick-key-is-already-assigned-remove-its-old-assignment-in-settings-first").into());
                    }
                    next.aliases.insert(key, value.clone());
                } else {
                    next.aliases.remove(&key);
                }
            }
            Change::ClipboardMinutes(value) => next.clipboard_minutes = *value,
            Change::ClearClipboard => {
                next.clipboard_generation = next
                    .clipboard_generation
                    .checked_add(1)
                    .ok_or_else(|| tr("shell-clipboard-generations-exhausted"))?;
            }
            Change::WebProvider(value) => next.web_provider = *value,
            Change::Provider(key, on) => {
                if !provider_key(key) {
                    return Err(tr("shell-unknown-search-provider").into());
                }
                next.provider_choices.insert(key.clone(), *on);
            }
            Change::Reset => next = Self::default(),
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
    pub fn update_json(document: &mut serde_json::Value, change: &Change) -> Result<(), String> {
        if !document.is_object() {
            return Err(tr("shell-settings-must-be-an-object").into());
        }
        let mut value = Self::from_json(document.get("quick_search"))?;
        value.preview(change)?;
        let encoded = serde_json::to_value(value)
            .map_err(|_| tr("shell-cannot-encode-quick-search-preferences"))?;
        if !document["quick_search"].is_object() {
            document["quick_search"] = serde_json::json!({});
        }
        let object = document["quick_search"]
            .as_object_mut()
            .ok_or_else(|| tr("shell-invalid-quick-search-preferences"))?;
        for (key, value) in encoded
            .as_object()
            .ok_or_else(|| tr("shell-invalid-quick-search-preferences"))?
        {
            object.insert(key.clone(), value.clone());
        }
        Ok(())
    }
}
