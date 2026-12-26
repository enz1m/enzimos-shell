//! The desktop's own clipboard history, kept only in memory.

use super::content::{Content, Kind, Mime};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ITEMS: usize = 128;
const MAX_PINNED_BYTES: usize = 48 * 1024 * 1024;
const MAX_PINNED: usize = 48;
/// How much of a long text a search reads.
const SEARCHED: usize = 16 * 1024;

/// What an entry is, as the panel names and draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Text,
    Code,
    Color([u8; 3]),
    Link,
    Image,
    Files,
}

#[derive(Clone)]
pub struct Entry {
    pub id: u64,
    pub content: Arc<Content>,
    pub look: Look,
    pub pinned: bool,
    pub copied: Instant,
}
impl Entry {
    /// The copied text; empty for pictures and files.
    pub fn text(&self) -> &str {
        match self.content.mime {
            Mime::Text => std::str::from_utf8(&self.content.bytes).unwrap_or_default(),
            _ => "",
        }
    }
    fn matches(&self, words: &[String]) -> bool {
        let text = self.text();
        let mut searched = match self.content.kind {
            Kind::Files { .. } => self
                .content
                .paths()
                .iter()
                .filter_map(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" "),
            _ => text
                .get(..text.floor_char_boundary(SEARCHED))
                .unwrap_or_default()
                .to_owned(),
        };
        searched.push(' ');
        searched.push_str(&self.content.preview);
        let searched = searched.to_lowercase();
        words.iter().all(|word| searched.contains(word.as_str()))
    }
}

/// Entries by copy time, newest first.
#[derive(Default)]
pub struct Entries {
    list: Vec<Entry>,
    next: u64,
    /// The entry on the clipboard now.
    pub current: Option<u64>,
}
impl Entries {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.list.iter().find(|entry| entry.id == id)
    }
    /// The entry on the clipboard, while it is in the history.
    pub fn latest(&self) -> Option<&Entry> {
        self.get(self.current?)
    }
    /// Pinned entries first, each group newest first; `query` keeps the ones with every word.
    pub fn shown(&self, query: &str) -> Vec<Entry> {
        let words: Vec<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let mut shown: Vec<Entry> = self
            .list
            .iter()
            .filter(|entry| words.is_empty() || entry.matches(&words))
            .cloned()
            .collect();
        shown.sort_by_key(|entry| !entry.pinned);
        shown
    }
    /// Adds a copy; the same content again moves to the top and stays pinned.
    pub fn record(&mut self, content: Arc<Content>, now: Instant) {
        let known = self
            .list
            .iter()
            .position(|entry| entry.content.digest == content.digest)
            .map(|index| self.list.remove(index));
        let entry = match known {
            Some(entry) => Entry {
                copied: now,
                ..entry
            },
            None => {
                self.next += 1;
                Entry {
                    id: self.next,
                    look: look(&content),
                    content,
                    pinned: false,
                    copied: now,
                }
            }
        };
        self.current = Some(entry.id);
        self.list.insert(0, entry);
        self.trim();
    }
    /// Pins or unpins an entry; `false` when there is no room for another pin.
    pub fn pin(&mut self, id: u64, pinned: bool) -> bool {
        let (count, bytes) = self
            .list
            .iter()
            .filter(|entry| entry.pinned)
            .fold((0, 0), |(count, bytes), entry| {
                (count + 1, bytes + entry.content.size())
            });
        if let Some(entry) = self.list.iter_mut().find(|entry| entry.id == id) {
            if pinned
                && !entry.pinned
                && (count >= MAX_PINNED || bytes + entry.content.size() > MAX_PINNED_BYTES)
            {
                return false;
            }
            entry.pinned = pinned;
        }
        self.trim();
        true
    }
    pub fn remove(&mut self, id: u64) {
        self.list.retain(|entry| entry.id != id);
    }
    /// Forgets everything that is not pinned; whether any went.
    pub fn clear(&mut self) -> bool {
        let before = self.list.len();
        self.list.retain(|entry| entry.pinned);
        self.list.len() != before
    }
    /// Forgets entries older than `minutes`, except pinned ones; whether any went.
    pub fn expire(&mut self, minutes: u16, now: Instant) -> bool {
        let before = self.list.len();
        let age = Duration::from_secs(u64::from(minutes) * 60);
        self.list
            .retain(|entry| entry.pinned || now.duration_since(entry.copied) < age);
        self.list.len() != before
    }
    fn trim(&mut self) {
        let (mut items, mut bytes) = (0, 0);
        self.list.retain(|entry| {
            if entry.pinned {
                return true;
            }
            items += 1;
            bytes += entry.content.size();
            items <= MAX_ITEMS && bytes <= MAX_BYTES
        });
    }
}

fn look(content: &Content) -> Look {
    match content.kind {
        Kind::Link => Look::Link,
        Kind::Image => Look::Image,
        Kind::Files { .. } => Look::Files,
        Kind::Text => {
            let text = std::str::from_utf8(&content.bytes).unwrap_or_default();
            if let Some(color) = color(text.trim()) {
                Look::Color(color)
            } else if code(text) {
                Look::Code
            } else {
                Look::Text
            }
        }
    }
}
fn color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}
/// Several lines of which at least half are indented or end like a statement.
fn code(text: &str) -> bool {
    let (mut lines, mut marked) = (0, 0);
    for line in text.lines().filter(|l| !l.trim().is_empty()).take(60) {
        lines += 1;
        let end = line.trim_end();
        if line.starts_with("  ")
            || line.starts_with('\t')
            || end.ends_with(['{', '}', ';', ')', '[', ']', '>'])
        {
            marked += 1;
        }
    }
    lines >= 2 && marked * 2 >= lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Arc<Content> {
        Arc::new(Content::decode(Mime::Text, value.as_bytes().to_vec()).unwrap())
    }

    #[test]
    fn pinned_entries_outlast_age_size_and_clearing() {
        let start = Instant::now();
        let mut entries = Entries::default();
        entries.record(text("Meeting point"), start);
        let pinned = entries.shown("")[0].id;
        assert!(entries.pin(pinned, true));
        entries.record(text("Old note"), start);
        let later = start + Duration::from_secs(120);
        assert!(entries.expire(1, later));
        for index in 0..MAX_ITEMS + 5 {
            entries.record(text(&format!("Copy {index}")), later);
        }
        let shown = entries.shown("");
        assert_eq!(shown.len(), MAX_ITEMS + 1);
        assert_eq!(shown[0].id, pinned);
        assert_eq!(entries.shown("point MEETING").len(), 1);
        entries.clear();
        assert_eq!(entries.shown("").len(), 1);
        entries.pin(pinned, false);
        entries.clear();
        assert!(entries.is_empty());
    }
}
