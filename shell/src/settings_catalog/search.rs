use super::{Category, Entry, SECTIONS, Section, all_entries, category, find};
use crate::i18n::{LABEL_LANGUAGES, current_label_index, english, tr_at};
use enzui_core::palette::normalize;
use std::sync::OnceLock;

pub const DESKTOP_GROUP_LIMIT: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchDestination {
    Page(Category),
    Section(&'static str),
}

pub fn find_section(route: &str) -> Option<Section> {
    sections().find(|section| section.route == route)
}

impl SearchDestination {
    pub fn section(id: &str) -> Option<Section> {
        find_section(id.strip_prefix("section/")?)
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::section(id)
            .map(|section| Self::Section(section.route))
            .or_else(|| category(id).map(Self::Page))
    }

    pub fn id(self) -> String {
        match self {
            Self::Page(page) => page.page().to_owned(),
            Self::Section(route) => format!("section/{route}"),
        }
    }

    pub fn route(self) -> &'static str {
        match self {
            Self::Page(page) => page.page(),
            Self::Section(route) => route,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SearchRank {
    ExactPage,
    PagePrefix,
    SectionName,
    ControlLabel,
    Context,
}

pub struct SearchGroup {
    pub destination: SearchDestination,
    pub category: Category,
    pub title: &'static str,
    pub controls: Vec<Entry>,
    pub rank: SearchRank,
}

fn sections() -> impl Iterator<Item = Section> {
    SECTIONS.iter().copied().chain([
        Section {
            category: Category::Search,
            label: "shell-apps-in-search",
            route: "quick-search/providers",
        },
        Section {
            category: Category::DateTime,
            label: "shell-world-clocks",
            route: "datetime/world_clocks",
        },
        Section {
            category: Category::Users,
            label: "shell-fingerprint",
            route: "users/fingerprint",
        },
        Section {
            category: Category::Users,
            label: "shell-face-unlock",
            route: "users/face-unlock",
        },
        Section {
            category: Category::Users,
            label: "shell-profile",
            route: "users/profile",
        },
        Section {
            category: Category::Users,
            label: "shell-add-user",
            route: "users/new",
        },
    ])
}

fn compact(text: &str) -> String {
    normalize(text)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

struct IndexedName {
    localized_norm: String,
    localized_compact: String,
    english: Option<(String, String)>,
}

impl IndexedName {
    fn new(key: &'static str, language: usize) -> Self {
        let localized = tr_at(language, key);
        let english_text = english(key);
        let localized_norm = normalize(localized);
        let localized_compact = compact(localized);
        let english =
            (english_text != localized).then(|| (normalize(english_text), compact(english_text)));
        Self {
            localized_norm,
            localized_compact,
            english,
        }
    }

    fn score(&self, compact_query: &str, words: &[&str]) -> u8 {
        let score_pair = |norm: &str, compact_name: &str| {
            if compact_name == compact_query {
                0
            } else if compact_name.starts_with(compact_query) {
                1
            } else if words.iter().all(|word| norm.contains(word)) {
                2
            } else {
                3
            }
        };
        let mut best = score_pair(&self.localized_norm, &self.localized_compact);
        if best > 0
            && let Some((english_norm, english_compact)) = &self.english
        {
            best = best.min(score_pair(english_norm, english_compact));
        }
        best
    }
}

struct IndexedSection {
    section: Section,
    title: &'static str,
    title_norm: String,
    name: IndexedName,
    anchor: Option<Entry>,
}

pub(super) struct IndexedEntry {
    pub(super) entry: Entry,
    section_idx: Option<usize>,
    pub(super) title: &'static str,
    pub(super) title_norm: String,
    english_title_norm: Option<String>,
    pub(super) search_text: String,
}

impl IndexedEntry {
    fn new(entry: Entry, page: &IndexedPage, language: usize) -> Self {
        let sections = &page.sections;
        let key = match entry.section_key {
            "shell-keyboard-shortcuts" => "shell-shortcuts",
            _ => entry.section_key,
        };
        let section_idx = sections.iter().position(|indexed| {
            indexed.section.category == entry.category()
                && (indexed.section.label == key || indexed.section.route == entry.route)
        });
        let title = entry.title_at(language);
        let english_title = entry.english_title();
        let title_norm = normalize(title);
        let english_title_norm = (english_title != title).then(|| normalize(english_title));
        let search_text = normalize(&format!(
            "{} {} {} {} {}",
            entry.english_search_text(),
            title,
            page.title,
            tr_at(language, entry.section_key),
            tr_at(language, entry.keywords_key)
        ));
        Self {
            entry,
            section_idx,
            title,
            title_norm,
            english_title_norm,
            search_text,
        }
    }

    fn control_score(&self, phrase: &str, words: &[&str]) -> (u8, bool) {
        let score_title = |title: &str| {
            if title == phrase {
                0
            } else if title.starts_with(phrase) {
                1
            } else if words.iter().all(|word| title.contains(word)) {
                2
            } else {
                3
            }
        };
        let mut quality = score_title(&self.title_norm);
        if quality > 0
            && let Some(english_title) = &self.english_title_norm
        {
            quality = quality.min(score_title(english_title));
        }
        (quality, self.entry.shortcut.is_some())
    }
}

struct IndexedPage {
    category: Category,
    title: &'static str,
    title_norm: String,
    name: IndexedName,
    alias: Option<IndexedName>,
    sections: Vec<IndexedSection>,
    entries: Vec<usize>,
}

pub(super) struct SearchIndex {
    pages: Vec<IndexedPage>,
    pub(super) entries: Vec<IndexedEntry>,
}

impl SearchIndex {
    fn build(language: usize) -> Self {
        let mut pages = Vec::with_capacity(Category::ALL.len());
        for category in Category::ALL {
            let title = tr_at(language, category.title_key());
            let page_sections: Vec<IndexedSection> = sections()
                .filter(|section| section.category == category)
                .map(|section| {
                    let section_title = tr_at(language, section.label);
                    IndexedSection {
                        section,
                        title: section_title,
                        title_norm: normalize(section_title),
                        name: IndexedName::new(section.label, language),
                        anchor: find(section.route),
                    }
                })
                .collect();
            pages.push(IndexedPage {
                category,
                title,
                title_norm: normalize(title),
                name: IndexedName::new(category.title_key(), language),
                alias: (category == Category::Backups)
                    .then(|| IndexedName::new("shell-history-backups-search-alias", language)),
                sections: page_sections,
                entries: Vec::new(),
            });
        }
        let mut entries = Vec::new();
        for entry in all_entries() {
            let page_idx = Category::ALL
                .iter()
                .position(|&category| category == entry.category())
                .expect("every catalog entry belongs to a category");
            let indexed = IndexedEntry::new(entry, &pages[page_idx], language);
            let entry_idx = entries.len();
            entries.push(indexed);
            pages[page_idx].entries.push(entry_idx);
        }
        Self { pages, entries }
    }
}

pub(super) fn search_index() -> &'static SearchIndex {
    static INDEXES: [OnceLock<SearchIndex>; LABEL_LANGUAGES] =
        [const { OnceLock::new() }; LABEL_LANGUAGES];
    let language = current_label_index();
    INDEXES[language].get_or_init(|| SearchIndex::build(language))
}

pub fn search_groups(
    query: &str,
    visible: impl Fn(Category, Option<Entry>) -> bool,
) -> Vec<SearchGroup> {
    let phrase = normalize(query.trim());
    let compact_query = compact(&phrase);
    if compact_query.is_empty() {
        return Vec::new();
    }

    let index = search_index();
    let words: Vec<_> = phrase.split_whitespace().collect();

    struct PendingGroup<'a> {
        name_score: u8,
        title_norm: &'a str,
        destination: SearchDestination,
        category: Category,
        title: &'static str,
        controls: Vec<(Entry, (u8, bool))>,
        rank: SearchRank,
    }

    let mut groups: Vec<PendingGroup<'_>> = Vec::new();
    let mut section_scores: Vec<Option<u8>> = Vec::new();

    for page in &index.pages {
        if !visible(page.category, None) {
            continue;
        }
        let mut page_score = page.name.score(&compact_query, &words);
        if let Some(alias) = &page.alias {
            page_score = page_score.min(alias.score(&compact_query, &words));
        }
        let page_rank = match page_score {
            0 => SearchRank::ExactPage,
            1 => SearchRank::PagePrefix,
            _ => SearchRank::Context,
        };
        let page_named = page_rank != SearchRank::Context;
        let mut page_group = PendingGroup {
            name_score: page_score,
            title_norm: &page.title_norm,
            destination: SearchDestination::Page(page.category),
            category: page.category,
            title: page.title,
            controls: Vec::new(),
            rank: page_rank,
        };
        let mut section_groups: Vec<PendingGroup<'_>> = Vec::new();
        if !page_named {
            section_scores.clear();
            section_scores.resize(page.sections.len(), None);
        }
        for &entry_idx in &page.entries {
            let indexed = &index.entries[entry_idx];
            let entry = indexed.entry;
            if !visible(page.category, Some(entry)) {
                continue;
            }
            if page_named {
                page_group
                    .controls
                    .push((entry, indexed.control_score(&phrase, &words)));
                continue;
            }
            let resolved_section = indexed.section_idx.and_then(|idx| {
                let section = &page.sections[idx];
                let anchor = section.anchor?;
                if !visible(page.category, Some(anchor)) {
                    return None;
                }
                let score = *section_scores[idx]
                    .get_or_insert_with(|| section.name.score(&compact_query, &words));
                Some((section, score))
            });
            let section_score = resolved_section.map_or(3, |(_, score)| score);
            if section_score == 3 && !words.iter().all(|word| indexed.search_text.contains(word)) {
                continue;
            }
            let score = indexed.control_score(&phrase, &words);
            if let Some((section, _)) = resolved_section {
                let destination = SearchDestination::Section(section.section.route);
                if let Some(group) = section_groups
                    .iter_mut()
                    .find(|group| group.destination == destination)
                {
                    group.controls.push((entry, score));
                } else {
                    section_groups.push(PendingGroup {
                        name_score: section_score,
                        title_norm: &section.title_norm,
                        destination,
                        category: page.category,
                        title: section.title,
                        controls: vec![(entry, score)],
                        rank: if section_score < 3 {
                            SearchRank::SectionName
                        } else {
                            SearchRank::Context
                        },
                    });
                }
            } else {
                page_group.controls.push((entry, score));
            }
        }
        if page_named || !page_group.controls.is_empty() {
            groups.push(page_group);
        }
        groups.extend(section_groups);
    }

    for group in &mut groups {
        group.controls.sort_by_key(|(_, score)| *score);
        if group.rank == SearchRank::Context
            && group.controls.first().is_some_and(|(_, score)| score.0 < 3)
        {
            group.rank = SearchRank::ControlLabel;
        }
    }
    groups.sort_by(|left, right| {
        let left_key = (
            left.rank,
            left.name_score,
            left.controls
                .first()
                .map_or((4, false), |(_, score)| *score),
            left.title_norm,
        );
        let right_key = (
            right.rank,
            right.name_score,
            right
                .controls
                .first()
                .map_or((4, false), |(_, score)| *score),
            right.title_norm,
        );
        left_key.cmp(&right_key)
    });
    groups
        .into_iter()
        .map(|group| SearchGroup {
            destination: group.destination,
            category: group.category,
            title: group.title,
            controls: group.controls.into_iter().map(|(entry, _)| entry).collect(),
            rank: group.rank,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_link_reopens_its_destination() {
        for page in Category::ALL {
            let destination = SearchDestination::Page(page);
            assert_eq!(
                SearchDestination::from_id(&destination.id()),
                Some(destination)
            );
        }
    }

    #[test]
    fn alternate_settings_names_resolve_to_their_destinations() {
        crate::i18n::canonical(|| {
            for query in ["History and Backups", "History & Backups"] {
                let groups = search_groups(query, |_, _| true);
                assert_eq!(
                    groups.first().map(|group| (group.destination, group.rank)),
                    Some((
                        SearchDestination::Page(Category::Backups),
                        SearchRank::ExactPage
                    )),
                    "{query}"
                );
            }
            for query in ["Color filters", "Color filter"] {
                let groups = search_groups(query, |_, _| true);
                assert!(
                    groups
                        .iter()
                        .any(|group| group.category == Category::Accessibility
                            && group
                                .controls
                                .iter()
                                .any(|entry| entry.route == "accessibility/color_filter")),
                    "{query}"
                );
            }
        });
    }

    #[test]
    fn disk_unlock_is_found_in_privacy_and_security() {
        crate::i18n::canonical(|| {
            for query in ["disk unlock", "tpm", "recovery key"] {
                let groups = search_groups(query, |_, _| true);
                assert!(
                    groups
                        .iter()
                        .any(|group| group.category == Category::PrivacySecurity
                            && group
                                .controls
                                .iter()
                                .any(|entry| entry.route == "privacy-security/disk-unlock")),
                    "{query}"
                );
            }
        });
    }

    #[test]
    fn indexed_search_follows_runtime_language_and_route_visibility() {
        use enzui_core::localization::{Locale, Localizer};

        let localizer = Localizer::new(
            crate::i18n::catalog(),
            vec![Locale::default()],
            Locale::default(),
        );
        let display = SearchDestination::Page(Category::Display);
        for (locale, query, title) in [
            ("en-US", "display", "Display"),
            ("fr", "ECRAN", "Écran"),
            ("en-US", "display", "Display"),
        ] {
            localizer.select(vec![locale.parse().expect("catalog locale")]);
            localizer.scope(|| {
                let groups = search_groups(query, |_, _| true);
                assert_eq!(
                    groups
                        .first()
                        .map(|group| (group.destination, group.title, group.rank)),
                    Some((display, title, SearchRank::ExactPage)),
                );
                let allowed = |category: Category, _: Option<Entry>| category != Category::Display;
                assert!(
                    search_groups(query, allowed)
                        .iter()
                        .all(|group| group.category != Category::Display)
                );
                assert_eq!(
                    search_groups(query, |_, _| true)
                        .first()
                        .map(|group| group.destination),
                    Some(display),
                );
            });
        }
    }

    #[test]
    fn primary_display_and_bar_on_all_displays_are_searchable_in_every_locale() {
        use enzui_core::localization::{Locale, Localizer};

        let localizer = Localizer::new(
            crate::i18n::catalog(),
            vec![Locale::default()],
            Locale::default(),
        );
        for language in crate::i18n::Language::ALL.into_iter().skip(1) {
            let locale: Locale = language.key().parse().expect("catalog locale");
            localizer.select(vec![locale]);
            localizer.scope(|| {
                for (key, route) in [
                    ("shell-primary-display", "display/primary"),
                    ("shell-bar-on-all-displays", "display/bar-all-displays"),
                ] {
                    let query = crate::i18n::tr(key);
                    let groups = search_groups(query, |_, _| true);
                    assert!(
                        groups.iter().any(|group| group.category == Category::Display
                            && group.controls.iter().any(|entry| entry.route == route)),
                        "{}: query {query:?} did not find {route}",
                        language.key()
                    );
                }
            });
        }
    }

    #[test]
    fn brightness_search_leads_to_display_brightness_in_every_locale() {
        use enzui_core::localization::{Locale, Localizer};

        let localizer = Localizer::new(
            crate::i18n::catalog(),
            vec![Locale::default()],
            Locale::default(),
        );
        for language in crate::i18n::Language::ALL.into_iter().skip(1) {
            let locale: Locale = language.key().parse().expect("catalog locale");
            localizer.select(vec![locale]);
            localizer.scope(|| {
                let query = crate::i18n::tr("shell-brightness");
                let groups = search_groups(query, |category, _| category != Category::Googlebook);
                let first = groups.first().expect("brightness search returns results");
                assert_eq!(
                    first.category,
                    Category::Display,
                    "{}: query {query:?} led to {:?} instead of Display",
                    language.key(),
                    first.category
                );
                assert_eq!(
                    first.controls.first().map(|entry| entry.route),
                    Some("display/brightness"),
                    "{}: query {query:?} did not prioritize display/brightness",
                    language.key()
                );
            });
        }
    }
}
