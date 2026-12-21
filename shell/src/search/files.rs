//! File names in the folders Search looks through, read into memory once per
//! request. Nothing watches the folders.

use super::{Category, Item, Target, catalogue::display_text};
use enzimos_shell::i18n::tr;
use enzui_core::palette;
use enzui_widgets::file_icon::FileIconQuery;
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const MAX_FILES: usize = 50_000;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_DEPTH: u8 = 8;
const MAX_FOLDERS: usize = 8192;
// Folders tools fill with thousands of files nobody looks for by name.
const SKIPPED: [&str; 2] = ["node_modules", "__pycache__"];

#[derive(Clone, Debug)]
struct Entry {
    name: Box<str>,
    /// The name as it is compared, when that differs.
    folded: Option<Box<str>>,
    folder: u32,
    directory: bool,
}
impl Entry {
    fn folded(&self) -> &str {
        self.folded.as_deref().unwrap_or(&self.name)
    }
}
/// A kind of file the list can be kept to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Pictures,
}
impl Kind {
    fn holds(self, folded: &str) -> bool {
        let extension = folded
            .rsplit_once('.')
            .map_or("", |(_, extension)| extension);
        match self {
            Self::Pdf => extension == "pdf",
            Self::Pictures => [
                "jpg", "jpeg", "png", "webp", "heic", "heif", "avif", "gif", "svg", "tif", "tiff",
                "bmp", "jxl",
            ]
            .contains(&extension),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Only files changed at this time, in seconds, or later.
    pub since: Option<i64>,
    pub kind: Option<Kind>,
}

/// An index and when each of its files was last changed.
#[derive(Clone, Debug)]
pub struct Dated {
    pub index: std::sync::Arc<Index>,
    times: Vec<i64>,
}
impl Dated {
    pub fn read(index: std::sync::Arc<Index>, cancel: &AtomicBool) -> Self {
        let times = index
            .entries
            .iter()
            .map(|entry| {
                if cancel.load(Ordering::Acquire) {
                    return i64::MIN;
                }
                let folder = &index.folders[entry.folder as usize];
                fs::symlink_metadata(folder.join(&*entry.name))
                    .map_or(i64::MIN, |metadata| metadata.mtime())
            })
            .collect();
        Self { index, times }
    }
    /// The files `query` and `filter` leave, and how many there are. Without a
    /// query it is the files changed last.
    pub fn list(&self, query: &str, filter: Filter, limit: usize) -> (usize, Vec<Item>) {
        let index = &*self.index;
        let kept = |at: usize, entry: &Entry| {
            filter.since.is_none_or(|since| self.times[at] >= since)
                && filter
                    .kind
                    .is_none_or(|kind| !entry.directory && kind.holds(entry.folded()))
        };
        let home = crate::chooser_places::home();
        let item = |at: usize| {
            let mut item = index.item(&index.entries[at], &home);
            item.changed = Some(self.times[at]).filter(|time| *time != i64::MIN);
            item
        };
        if query.trim().is_empty() {
            let mut found: Vec<usize> = (0..index.entries.len())
                .filter(|at| !index.entries[*at].directory && kept(*at, &index.entries[*at]))
                .collect();
            let total = found.len();
            let newest = |at: &usize| (std::cmp::Reverse(self.times[*at]), *at);
            if total > limit {
                found.select_nth_unstable_by_key(limit, newest);
                found.truncate(limit);
            }
            found.sort_unstable_by_key(newest);
            return (total, found.into_iter().map(item).collect());
        }
        let (total, found) = index.matching(query, limit, kept);
        (total, found.into_iter().map(|(_, at)| item(at)).collect())
    }
}
#[derive(Clone, Debug, Default)]
pub struct Index {
    folders: Vec<PathBuf>,
    /// How deep each folder is below the one that was searched.
    depths: Vec<u8>,
    entries: Vec<Entry>,
    pub scanned: usize,
    pub truncated: bool,
    pub errors: usize,
}

fn open_folder(path: &Path) -> rustix::io::Result<fs::File> {
    openat2(
        CWD,
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS,
    )
    .map(fs::File::from)
}

pub fn build(roots: &[String], exclusions: &[String], cancel: &AtomicBool) -> Index {
    let mut result = Index::default();
    let exclusions: Vec<PathBuf> = exclusions.iter().take(8).map(PathBuf::from).collect();
    let excluded = |path: &Path| exclusions.iter().any(|folder| path.starts_with(folder));
    let mut pending: VecDeque<(PathBuf, u8, Option<u64>)> = roots
        .iter()
        .take(8)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path != Path::new("/") && !excluded(path))
        .map(|path| (path, 0, None))
        .collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = std::collections::HashSet::new();
    let mut bytes = 0;
    while let Some((directory, depth, device)) = pending.pop_front() {
        if cancel.load(Ordering::Acquire) {
            return Index::default();
        }
        let opened = open_folder(&directory).ok().and_then(|file| {
            let metadata = file.metadata().ok()?;
            Some((file, metadata.dev(), metadata.ino()))
        });
        let Some((parent, on, inode)) = opened else {
            result.errors += 1;
            continue;
        };
        if device.is_some_and(|device| device != on) || !seen.insert((on, inode)) {
            continue;
        }
        let Ok(entries) = fs::read_dir(format!("/proc/self/fd/{}", parent.as_raw_fd())) else {
            result.errors += 1;
            continue;
        };
        let folder = u32::try_from(result.folders.len()).unwrap_or(u32::MAX);
        for entry in entries {
            if Instant::now() >= deadline || result.scanned >= MAX_FILES || bytes >= MAX_BYTES {
                result.truncated = true;
                break;
            }
            result.scanned += 1;
            let Ok(entry) = entry else {
                result.errors += 1;
                continue;
            };
            let name = entry.file_name();
            let (Some(name), Ok(kind)) = (name.to_str(), entry.file_type()) else {
                continue;
            };
            if name.starts_with('.') || !(kind.is_file() || kind.is_dir()) {
                continue;
            }
            let path = directory.join(name);
            if excluded(&path) || path.as_os_str().len() > 2048 {
                continue;
            }
            if kind.is_dir() {
                if SKIPPED.contains(&name) {
                    continue;
                }
                if depth < MAX_DEPTH && pending.len() + result.folders.len() < MAX_FOLDERS {
                    pending.push_back((path, depth + 1, Some(on)));
                } else {
                    result.truncated = true;
                }
            } else if name.ends_with(".desktop") {
                continue;
            }
            let folded = palette::normalize(name);
            bytes += name.len() * 2 + size_of::<Entry>();
            result.entries.push(Entry {
                folded: (folded != name).then(|| folded.into()),
                name: name.into(),
                folder,
                directory: kind.is_dir(),
            });
        }
        bytes += directory.as_os_str().len();
        result.folders.push(directory);
        result.depths.push(depth);
        if result.truncated && result.scanned >= MAX_FILES {
            break;
        }
    }
    result.entries.shrink_to_fit();
    result
}

/// The folder as people read it: "Documents, Money".
fn within(folder: &Path, home: &Path) -> String {
    let shown = folder
        .strip_prefix(home)
        .ok()
        .filter(|rest| !rest.as_os_str().is_empty())
        .unwrap_or(folder);
    let parts: Vec<_> = shown
        .components()
        .filter(|part| matches!(part, std::path::Component::Normal(_)))
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    display_text(&parts.join(", "), 512)
}

impl Index {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// The files and folders whose names answer `query`, best first, each with
    /// its score on the scale of [`super::rank`].
    pub fn find(&self, query: &str, limit: usize) -> Vec<(u8, Item)> {
        let home = crate::chooser_places::home();
        self.matching(query, limit, |_, _| true)
            .1
            .into_iter()
            .map(|(score, at)| (score, self.item(&self.entries[at], &home)))
            .collect()
    }
    /// How many entries answer `query`, and the best of them.
    pub fn list(&self, query: &str, limit: usize) -> (usize, Vec<Item>) {
        let home = crate::chooser_places::home();
        let (total, found) = self.matching(query, limit, |_, _| true);
        let item = |(_, at): (u8, usize)| self.item(&self.entries[at], &home);
        (total, found.into_iter().map(item).collect())
    }
    /// How many entries that `keep` accepts answer `query`, and the best of
    /// them with their scores.
    fn matching(
        &self,
        query: &str,
        limit: usize,
        keep: impl Fn(usize, &Entry) -> bool,
    ) -> (usize, Vec<(u8, usize)>) {
        let query = palette::normalize(query.trim());
        let words = palette::tokens(&query);
        if query.chars().count() < 2 {
            return (0, Vec::new());
        }
        let short = words.iter().all(|word| word.chars().count() < 3);
        let mut found: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| {
                let name = entry.folded();
                if !palette::matches_tokens(name, &words) || !keep(at, entry) {
                    return None;
                }
                let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
                let score = if name == query || stem == query {
                    1
                } else if name.starts_with(&query) {
                    2
                } else if words.iter().all(|word| super::starts_word(name, word)) {
                    3
                } else if short {
                    return None;
                } else {
                    4
                };
                let depth = self.depths[entry.folder as usize];
                Some((score, depth, name.len(), name, entry.folder, at))
            })
            .collect();
        let total = found.len();
        if total > limit {
            found.select_nth_unstable(limit);
            found.truncate(limit);
        }
        found.sort_unstable();
        (
            total,
            found
                .into_iter()
                .map(|(score, .., at)| (score, at))
                .collect(),
        )
    }
    fn item(&self, entry: &Entry, home: &Path) -> Item {
        let folder = &self.folders[entry.folder as usize];
        let path = folder.join(&*entry.name);
        let (icon, image) = if entry.directory {
            ("folder", crate::icon_theme::lookup("folder", 48))
        } else {
            let query = FileIconQuery::file_name(entry.name.to_string());
            let image = query
                .theme_names()
                .iter()
                .find_map(|name| crate::icon_theme::lookup(name, 48));
            (query.glyph(), image)
        };
        Item::new(
            format!("file:{:x}", Sha256::digest(path.as_os_str().as_bytes())),
            Category::Files,
            display_text(&entry.name, 256),
            within(folder, home),
            tr("shell-open"),
            icon,
            Some(Target::File {
                path,
                identity: None,
                directory: entry.directory,
            }),
        )
        .with_image(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn indexing_is_bounded_and_does_not_follow_hidden_symlink_or_excluded_paths() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("visible.txt"), "disposable").unwrap();
        fs::write(root.path().join(".secret"), "not indexed").unwrap();
        fs::create_dir(root.path().join("excluded")).unwrap();
        fs::write(root.path().join("excluded/private.txt"), "not indexed").unwrap();
        std::os::unix::fs::symlink("/", root.path().join("link")).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(build(&[], &[], &cancel).is_empty());
        let roots = [root.path().to_string_lossy().into()];
        let indexed = build(
            &roots,
            &[root.path().join("excluded").to_string_lossy().into()],
            &cancel,
        );
        assert_eq!(indexed.len(), 1);
        assert_eq!(indexed.find("visi", 5)[0].1.title, "visible.txt");
        let dated = Dated::read(std::sync::Arc::new(indexed), &cancel);
        let since = |since| Filter {
            since: Some(since),
            kind: None,
        };
        assert_eq!(dated.list("", since(0), 5).0, 1);
        assert_eq!(dated.list("visi", since(i64::MAX), 5).0, 0);
        cancel.store(true, Ordering::Release);
        assert!(build(&roots, &[], &cancel).is_empty());
    }
}
