use super::{Category, Entry, SECTIONS, Section, all_entries, category, find, moved_route};
use crate::i18n::{LABEL_LANGUAGES, current_label_index, english, tr_at};
use enzui_core::palette::normalize;
use std::sync::OnceLock;

pub const DESKTOP_GROUP_LIMIT: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchDestination {
    External(super::Shortcut),
    Page(Category),
    Section(&'static str),
}

pub fn find_section(route: &str) -> Option<Section> {
    let route = moved_route(route).unwrap_or(route);
    sections().find(|section| section.route == route)
}

/// The listed section a setting belongs to.
pub fn section_of(route: &str) -> Option<Section> {
    let entry = find(route)?;
    SECTIONS
        .iter()
        .copied()
        .find(|section| section.route == entry.route)
        .or_else(|| {
            SECTIONS.iter().copied().find(|section| {
                section.category == entry.category && section.label == entry.section_key
            })
        })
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
            Self::External(app) => format!("app/{}", app.id()),
            Self::Page(page) => page.page().to_owned(),
            Self::Section(route) => format!("section/{route}"),
        }
    }

    pub fn route(self) -> &'static str {
        match self {
            Self::External(app) => app.id(),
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

/// Moves the settings of Dictation next to the best match. Dictation has no app
/// of its own to be found by, so its settings stay in sight.
pub fn with_dictation_near(mut groups: Vec<SearchGroup>) -> Vec<SearchGroup> {
    let dictation = SearchDestination::Section("ai/voice-typing");
    if let Some(index) = groups
        .iter()
        .position(|group| group.destination == dictation)
        && index > 1
    {
        let mut group = groups.remove(index);
        group.rank = groups[0].rank;
        groups.insert(1, group);
    }
    groups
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
                alias: category
                    .former_title_key()
                    .map(|key| IndexedName::new(key, language)),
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

/// Builds the current language's index ahead of the first search.
pub fn prepare_search() {
    let _ = search_index();
}

/// The settings listed under a section.
pub fn section_entries(section: Section) -> impl Iterator<Item = Entry> {
    all_entries().filter(move |entry| {
        entry.category == section.category
            && (entry.route == section.route || entry.section_key == section.label)
    })
}

pub fn search_groups(
    query: &str,
    visible: impl Fn(Category, Option<Entry>) -> bool,
) -> Vec<SearchGroup> {
    let mut groups = matching_groups(query, &visible);
    if let Some(alias) = super::familiar(query)
        && let Some(group) = alias.group()
        && (matches!(group.destination, SearchDestination::External(_))
            || visible(group.category, find(group.destination.route())))
    {
        groups.retain(|other| other.destination != group.destination);
        groups.insert(0, group);
    }
    groups
}

fn matching_groups(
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
    fn dictation_settings_stay_near_the_top_for_a_microphone() {
        let groups = with_dictation_near(search_groups("microphone", |_, _| true));
        assert_eq!(
            groups[1].destination,
            SearchDestination::Section("ai/voice-typing")
        );
        assert!(groups[1].rank <= groups[2].rank);
    }
}
