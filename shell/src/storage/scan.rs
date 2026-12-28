use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Statx, StatxFlags};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub(super) struct Node {
    pub name: String,
    pub size: u64,
    pub kids: Vec<Node>,
    pub hue: Option<usize>,
    pub path: Option<PathBuf>,
    pub more: u32,
}

impl Report {
    pub(super) fn valid(&self, home: &Path) -> bool {
        fn valid_node(n: &Node, depth: usize, parent: Option<&Path>) -> bool {
            depth <= 4
                && n.kids.len() <= 10
                && n.name.len() <= 255
                && n.hue.is_none_or(|h| h < 7)
                && (depth < 2
                    || n.path.as_ref().is_some_and(|p| {
                        p.is_absolute()
                            && p.as_os_str().len() < 1024
                            && parent.is_none_or(|dir| p.parent() == Some(dir))
                            && p.file_name() == Some(n.name.as_ref())
                            && p.components().all(|c| {
                                matches!(
                                    c,
                                    std::path::Component::Normal(_) | std::path::Component::RootDir
                                )
                            })
                    }))
                && n.kids
                    .iter()
                    .try_fold(0u64, |sum, k| sum.checked_add(k.size))
                    .is_some_and(|v| v <= n.size)
                && n.kids
                    .iter()
                    .all(|k| valid_node(k, depth + 1, n.path.as_deref()))
        }
        self.time > 0
            && self.time <= chrono::Local::now().timestamp()
            && self.total > 0
            && self.used <= self.total
            && self.root.size == self.used
            && self.root.kids.len() == 6
            && self.root.path.is_none()
            && self.root.kids[1..].iter().all(|n| n.path.is_none())
            && self.root.kids[0].path.as_deref() == Some(home)
            && self.root.kids[3..].iter().all(|n| n.kids.is_empty())
            && valid_node(&self.root, 0, None)
            && self.root.kids.iter().map(|n| n.size).sum::<u64>() == self.used
    }
}
impl Node {
    fn add(&mut self, way: &[usize], bytes: u64) {
        self.size = self.size.saturating_add(bytes);
        if let Some((&first, rest)) = way.split_first() {
            self.kids[first].add(rest, bytes);
        }
    }
    fn fit(&mut self, size: u64) {
        if self.size > size {
            for child in &mut self.kids {
                child.fit(
                    (u128::from(child.size) * u128::from(size) / u128::from(self.size)) as u64,
                );
            }
            self.size = size;
        }
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Report {
    pub(super) root: Node,
    pub total: u64,
    pub used: u64,
    #[serde(skip)]
    pub live: (u64, u64, u64),
    pub time: i64,
    pub skipped: u64,
    pub shared: u64,
}

pub(super) fn capacity(disk: &str) -> (u64, u64, u64) {
    fs::statvfs(disk)
        .map(|s| {
            (
                s.f_blocks * s.f_frsize,
                (s.f_blocks - s.f_bfree) * s.f_frsize,
                s.f_bavail * s.f_frsize,
            )
        })
        .unwrap_or_default()
}

fn info(dir: &std::os::fd::OwnedFd, name: &std::ffi::CStr) -> rustix::io::Result<Statx> {
    fs::statx(
        dir,
        name,
        AtFlags::SYMLINK_NOFOLLOW
            | AtFlags::NO_AUTOMOUNT
            | AtFlags::EMPTY_PATH
            | AtFlags::STATX_DONT_SYNC,
        StatxFlags::BASIC_STATS | StatxFlags::MNT_ID,
    )
}

fn btrfs_data_used(disk: &str) -> Option<u64> {
    let table = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    let root = table
        .lines()
        .rfind(|line| line.split_whitespace().nth(4) == Some(disk))?;
    let source = root.split_once(" - btrfs ")?.1.split_whitespace().next()?;
    let device = Path::new(source).file_name()?;
    for fs in std::fs::read_dir("/sys/fs/btrfs").ok()?.flatten() {
        if fs.path().join("devices").join(device).exists() {
            return std::fs::read_to_string(fs.path().join("allocation/data/bytes_used"))
                .ok()?
                .trim()
                .parse()
                .ok();
        }
    }
    None
}

fn mounts(disk: &str) -> std::collections::HashMap<PathBuf, u64> {
    let table = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut ids = std::collections::HashMap::new();
    if let Some(root) = table
        .lines()
        .rfind(|line| line.split_whitespace().nth(4) == Some(disk))
    {
        let source = root
            .split_once(" - ")
            .map(|(_, fs)| fs.split_whitespace().take(2).collect::<Vec<_>>())
            .unwrap_or_default();
        if disk == "/home" {
            let Some(system) = table
                .lines()
                .rfind(|l| l.split_whitespace().nth(4) == Some("/"))
            else {
                return ids;
            };
            if root.split_whitespace().nth(2) == system.split_whitespace().nth(2)
                || (source.first() == Some(&"btrfs")
                    && system.split_once(" - ").is_some_and(|(_, fs)| {
                        fs.split_whitespace().take(2).eq(source.iter().copied())
                    }))
                || (source.first() != Some(&"btrfs") && root.split_whitespace().nth(3) != Some("/"))
            {
                return ids;
            }
        }
        if !matches!(
            source.first(),
            Some(
                &("btrfs"
                    | "ext4"
                    | "ext3"
                    | "ext2"
                    | "xfs"
                    | "f2fs"
                    | "zfs"
                    | "bcachefs"
                    | "overlay")
            )
        ) {
            return ids;
        }
        for line in table.lines() {
            let mut fields = line.split_whitespace();
            let id = fields.next().and_then(|v| v.parse().ok());
            let subvol = fields.nth(2);
            let mount = fields.next();
            if let Some(id) = id
                && (line == root
                    || (disk == "/"
                        && source.first() == Some(&"btrfs")
                        && matches!(
                            (mount, subvol),
                            (Some("/home"), Some("/enzimos-home"))
                                | (Some("/swap"), Some("/enzimos-swap"))
                                | (
                                    Some("/var/lib/flatpak"),
                                    Some("/enzimos-control/flatpak-system")
                                )
                                | (Some("/var/log"), Some("/enzimos-var-log"))
                                | (Some("/var/cache"), Some("/enzimos-var-cache"))
                                | (Some("/var/tmp"), Some("/enzimos-var-tmp"))
                                | (Some("/var/lib/containers"), Some("/enzimos-containers"))
                                | (Some("/var/lib/docker"), Some("/enzimos-docker"))
                                | (Some("/var/lib/machines"), Some("/enzimos-machines"))
                                | (Some("/var/lib/libvirt/images"), Some("/enzimos-vm-images"))
                        )
                        && line.split_once(" - ").is_some_and(|(_, fs)| {
                            fs.split_whitespace().take(2).eq(source.iter().copied())
                        })))
            {
                ids.insert(PathBuf::from(mount.unwrap_or("/")), id);
            }
        }
    }
    ids
}

pub(super) fn separate_home() -> bool {
    mounts("/home").contains_key(Path::new("/home"))
}

struct Walk<'a> {
    report: Report,
    home: PathBuf,
    links: HashSet<(u32, u32, u64)>,
    allowed: std::collections::HashMap<PathBuf, u64>,
    stop: &'a AtomicBool,
    publish: &'a mut dyn FnMut(Report, String),
    last: Instant,
}

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

impl Walk<'_> {
    fn walk(&mut self, dir: std::os::fd::OwnedFd, path: &Path, way: &mut Vec<usize>, depth: usize) {
        let Ok(entries) = Dir::read_from(&dir) else {
            self.report.skipped += 1;
            return;
        };
        for entry in entries {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            if self.last.elapsed() >= Duration::from_millis(150) {
                self.last = Instant::now();
                (self.publish)(
                    self.report.clone(),
                    if way.first() == Some(&5) {
                        String::new()
                    } else {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    },
                );
            }
            let Ok(entry) = entry else {
                self.report.skipped += 1;
                continue;
            };
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            let flags = OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW;
            let (file, mount) =
                match fs::openat2(&dir, name, flags, Mode::empty(), fs::ResolveFlags::NO_XDEV) {
                    Ok(fd) => (fd, None),
                    Err(rustix::io::Errno::XDEV) => {
                        let point = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
                        let Some(&id) = self.allowed.get(&point) else {
                            continue;
                        };
                        let Ok(fd) = fs::openat(&dir, name, flags, Mode::empty()) else {
                            continue;
                        };

                        (fd, Some(id))
                    }
                    Err(_) => {
                        self.report.skipped += 1;
                        continue;
                    }
                };
            let Ok(meta) = info(&file, c"") else {
                self.report.skipped += 1;
                continue;
            };
            if mount.is_some_and(|id| id != meta.stx_mnt_id) {
                if way.first() == Some(&0) {
                    self.report.skipped += 1;
                }
                continue;
            }
            let bytes = meta.stx_blocks.saturating_mul(512);
            if FileType::from_raw_mode(meta.stx_mode.into()) != FileType::Directory {
                if meta.stx_nlink > 1 {
                    if self.links.len() >= 500_000 {
                        self.report.skipped += 1;
                        continue;
                    }
                    if !self
                        .links
                        .insert((meta.stx_dev_major, meta.stx_dev_minor, meta.stx_ino))
                    {
                        continue;
                    }
                }
                self.report.root.add(way, bytes);
                continue;
            }
            let child = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
            if depth >= 96 {
                self.report.skipped += 1;
                continue;
            }
            let Ok(fd) = fs::openat(&file, c".", DIR, Mode::empty()) else {
                self.report.skipped += 1;
                continue;
            };
            if !info(&fd, c"")
                .is_ok_and(|s| s.stx_mnt_id == meta.stx_mnt_id && s.stx_ino == meta.stx_ino)
            {
                self.report.skipped += 1;
                continue;
            }
            let category = if child == self.home {
                Some(0)
            } else if path == Path::new("/home") && !self.home.starts_with(&child) {
                Some(5)
            } else if child == Path::new("/var/lib/flatpak")
                || child == self.home.join(".local/share/flatpak")
                || child == self.home.join(".var/app")
            {
                Some(1)
            } else {
                None
            };
            if let Some(index) = category {
                let mut target = vec![index];
                self.report.root.add(&target, bytes);
                self.walk(fd, &child, &mut target, depth + 1);
                continue;
            }
            let keep = way.first() != Some(&5)
                && way.len() < 4
                && child.as_os_str().len() < 1024
                && child.to_str().is_some();
            if keep {
                let mut parent = &mut self.report.root;
                for &k in way.iter() {
                    parent = &mut parent.kids[k];
                }
                way.push(parent.kids.len());
                let label = name.to_string_lossy().to_string();
                let hue = (way[0] == 0 && way.len() == 2).then_some(match label.as_str() {
                    "Documents" => 0,
                    "Videos" => 1,
                    "Pictures" => 2,
                    "Downloads" => 3,
                    "Music" => 6,
                    _ => 4,
                });
                parent.kids.push(Node {
                    name: label,
                    hue,
                    path: Some(child.clone()),
                    ..Default::default()
                });
            }
            self.report.root.add(way, bytes);
            self.walk(fd, &child, way, depth + 1);
            if keep {
                way.pop();
                let mut parent = &mut self.report.root;
                for &k in way.iter() {
                    parent = &mut parent.kids[k];
                }
                parent.kids.sort_by_key(|n| std::cmp::Reverse(n.size));
                if parent.kids.len() > 10 {
                    parent.kids.pop();
                    parent.more += 1;
                }
            }
        }
    }
}

pub(super) fn run(
    disk: &str,
    home: PathBuf,
    stop: &AtomicBool,
    usage: impl FnOnce() -> (u64, u64),
    publish: &mut dyn FnMut(Report, String),
) -> Option<Report> {
    let _ = rustix::process::setpriority_process(None, 15);
    let _ = std::process::Command::new("ionice")
        .args(["-c3", "-p"])
        .arg(rustix::thread::gettid().as_raw_nonzero().to_string())
        .status();
    if stop.load(Ordering::Relaxed)
        || !home.is_absolute()
        || home.parent().is_none()
        || rustix::process::geteuid().is_root()
    {
        return None;
    }
    let allowed = mounts(disk);
    let path = Path::new(disk);
    let id = *allowed.get(path)?;
    let dir = fs::open(path, DIR, Mode::empty()).ok()?;
    if id != info(&dir, c"").ok()?.stx_mnt_id {
        return None;
    }
    let live @ (total, used, _) = capacity(disk);
    let mut root = Node::default();
    for hue in [Some(0), Some(5), None, None, None, Some(4)] {
        root.kids.push(Node {
            hue,
            ..Default::default()
        });
    }
    let mut scan = Walk {
        report: Report {
            root,
            total,
            used,
            live,
            ..Default::default()
        },
        home,
        links: HashSet::new(),
        allowed,
        stop,
        publish,
        last: Instant::now(),
    };
    scan.walk(dir, path, &mut vec![2], 0);
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    let mut out = scan.report;
    out.live = capacity(disk);
    (out.total, out.used, _) = out.live;
    if out.total == 0 {
        return None;
    }
    out.root.kids[0].path = Some(scan.home);

    let data = btrfs_data_used(disk).unwrap_or(out.used).min(out.used);
    let (home_history, system_history) = usage();
    let history = if disk == "/home" {
        home_history
    } else if out.root.kids[0].size == 0 {
        system_history
    } else {
        system_history.saturating_add(home_history)
    }
    .min(data);
    let known = data - history;
    out.shared = out.root.size.saturating_sub(known);
    if out.shared > 0 {
        // Compression and shared extents make block totals overlap. Preserve
        // measured personal files and swap before estimating apps and system.
        let kids = &mut out.root.kids;
        let swap = kids[2]
            .kids
            .iter()
            .position(|k| k.path.as_deref() == Some(Path::new("/swap")))
            .map(|i| kids[2].kids.remove(i));
        let reserved = swap.as_ref().map_or(0, |n| n.size);
        kids[2].size -= reserved;
        let fixed = kids[0].size + kids[5].size + reserved;
        let budget = known.saturating_sub(fixed);
        let installed = kids[1].size + kids[2].size;
        let apps =
            (u128::from(kids[1].size) * u128::from(budget) / u128::from(installed.max(1))) as u64;
        kids[1].fit(apps);
        kids[2].fit(budget - apps);
        if let Some(swap) = swap {
            kids[2].kids.push(swap);
            kids[2].size += reserved;
        }
        out.root.size = fixed + budget;
        out.root.fit(known);
    }
    out.root.kids[3].size = history;
    out.root.kids[4].size = out.used - out.root.kids.iter().map(|n| n.size).sum::<u64>();
    out.root.size = out.used;
    out.time = chrono::Local::now().timestamp();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn measure(path: &Path) -> Report {
        let dir = fs::open(path, DIR, Mode::empty()).unwrap();
        let mut walk = Walk {
            report: Report::default(),
            home: path.into(),
            links: HashSet::new(),
            allowed: std::collections::HashMap::from([(
                path.to_owned(),
                info(&dir, c"").unwrap().stx_mnt_id,
            )]),
            stop: &AtomicBool::new(false),
            publish: &mut |_, _| {},
            last: Instant::now(),
        };
        walk.walk(dir, path, &mut vec![], 0);
        walk.report
    }

    #[test]
    fn counts_allocated_blocks_once_for_two_names() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("Dropbox archive");
        std::fs::create_dir(&local).unwrap();
        let file = local.join("a");
        std::fs::write(&file, b"storage").unwrap();
        std::fs::hard_link(&file, local.join("b")).unwrap();
        assert_eq!(
            measure(dir.path()).root.size,
            (file.metadata().unwrap().blocks() + local.metadata().unwrap().blocks()) * 512
        );
    }

    #[test]
    fn reports_an_unreadable_directory_and_keeps_going() {
        if rustix::process::geteuid().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let visible = dir.path().join("visible");
        std::fs::write(&visible, b"storage").unwrap();
        let report = measure(dir.path());
        assert_eq!(report.skipped, 1);
        assert_eq!(report.root.size, visible.metadata().unwrap().blocks() * 512);
    }
}
