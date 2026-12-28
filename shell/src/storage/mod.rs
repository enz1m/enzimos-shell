mod scan;
mod view;

use super::{Message, SettingsApp};
use enzimos_shell::i18n::tr;
use iced::Task;
use scan::{Node, Report};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

pub(super) type DriveSpace = std::collections::HashMap<String, (u64, u64)>;
type Way = Vec<usize>;
#[derive(Clone, Debug)]
pub(super) enum Step {
    Loaded(Arc<(Report, Option<Report>)>),
    Select(bool),
    Tick,
    Start,
    Stop,
    Show,
    Back,
    Drive(String),
    Enter(Way),
    Hover(Option<Way>),
    Menu(Option<Way>),
    Files(Way),
    Apps,
    Opened(bool),
}
fn go(step: Step) -> Message {
    Message::Storage(step)
}

struct Job {
    stop: Arc<AtomicBool>,
    updates: mpsc::Receiver<(Report, String)>,
    previous: Report,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct State {
    on_home: bool,
    other: Option<Report>,
    job: Option<Job>,
    pending: bool,
    worker: Option<std::thread::JoinHandle<()>>,
    report: Report,
    page: bool,
    pub(super) drive: Option<String>,
    way: Way,
    hover: Option<Way>,
    menu: Option<Way>,
    place: String,
    note: String,
}
impl State {
    pub(super) fn running(&self) -> bool {
        self.pending || self.job.is_some()
    }
    pub(super) fn inside(&self) -> bool {
        self.page || self.drive.is_some()
    }
    pub(super) fn title(&self) -> &'static str {
        if self.page {
            tr("shell-storage-title")
        } else {
            tr("shell-storage-parts")
        }
    }
    pub(super) fn leave(&mut self) {
        self.select(false);
        self.page = false;
    }
    fn select(&mut self, home: bool) {
        self.restore();
        if self.on_home != home
            && let Some(other) = &mut self.other
        {
            std::mem::swap(other, &mut self.report);
            self.on_home = home;
        }
        self.note.clear();
        self.drive = None;
    }
    fn clear(&mut self) {
        self.hover = None;
        self.menu = None;
    }
    fn node(&self, way: &[usize]) -> &Node {
        way.iter()
            .try_fold(&self.report.root, |parent, &i| parent.kids.get(i))
            .unwrap_or(&self.report.root)
    }
    fn size(&self, way: &[usize]) -> f32 {
        self.node(way).size as f32
    }
    fn restore(&mut self) {
        self.pending = false;
        if let Some(mut job) = self.job.take() {
            self.report = std::mem::take(&mut job.previous);
        }
        self.page = self.other.is_some() || self.report.time != 0;
        self.clear();
        self.way.clear();
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}
fn cache(disk: &str) -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/state"))
        .join("enzimos-shell")
        .join(if disk == "/" {
            "storage.json"
        } else {
            "storage-home.json"
        })
}
fn load(disk: &str) -> Report {
    let mut report: Report = std::fs::File::open(cache(disk))
        .ok()
        .and_then(|f| serde_json::from_reader::<_, Report>(f.take(8 << 20)).ok())
        .filter(|r| r.valid(&home()))
        .unwrap_or_default();
    report.live = scan::capacity(disk);
    if report.time == 0 {
        (report.total, report.used, _) = report.live;
    }
    report
}
fn save(disk: &str, report: &Report) -> std::io::Result<()> {
    let path = cache(disk);
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut tmp, &serde_json::to_vec(report)?)?;
    tmp.persist(path)?;
    Ok(())
}
fn labels(report: &mut Report) {
    for (node, key) in report.root.kids.iter_mut().zip([
        "shell-home",
        "shell-apps",
        "shell-system",
        "shell-live-points-section",
        "shell-disks-fs-other",
        "shell-storage-accounts",
    ]) {
        node.name = tr(key).into();
    }
}
impl SettingsApp {
    pub(super) fn storage_load(&mut self) -> Task<Message> {
        if self.storage.inside() {
            return Task::none();
        }
        Task::perform(
            async {
                let report = tokio::task::spawn_blocking(|| {
                    (load("/"), scan::separate_home().then(|| load("/home")))
                })
                .await
                .unwrap_or_default();
                go(Step::Loaded(Arc::new(report)))
            },
            std::convert::identity,
        )
    }
    pub(super) fn storage_update(&mut self, step: Step) -> Task<Message> {
        let reset = matches!(
            step,
            Step::Start
                | Step::Select(_)
                | Step::Show
                | Step::Enter(_)
                | Step::Back
                | Step::Drive(_)
        );
        let s = &mut self.storage;
        match step {
            Step::Loaded(reports) if !s.inside() => {
                let (system, home) = Arc::unwrap_or_clone(reports);
                let update = |old: &mut Report, mut new: Report| {
                    if old.time > new.time {
                        old.live = new.live;
                    } else {
                        labels(&mut new);
                        *old = new;
                    }
                };
                if system.live.0 == 0 {
                    s.note = tr("shell-storage-error").into();
                }
                update(&mut s.report, system);
                if let Some(home) = home {
                    update(s.other.get_or_insert_default(), home);
                } else {
                    s.other = None;
                }
            }
            Step::Select(home) if s.page && s.on_home != home => s.select(home),
            Step::Start if s.report.live.0 != 0 && !s.running() => {
                let disk = if s.on_home { "/home" } else { "/" };
                s.way.clear();
                s.clear();
                if s.worker.as_ref().is_some_and(|h| !h.is_finished()) {
                    s.pending = true;
                    s.page = true;
                    return top();
                }
                let (tx, updates) = mpsc::sync_channel(1);
                let stop = Arc::new(AtomicBool::new(false));
                let flag = Arc::clone(&stop);
                let (send_usage, usage) = mpsc::channel();
                let previous = std::mem::take(&mut s.report);
                s.report.live = previous.live;
                (s.report.total, s.report.used, _) = previous.live;
                s.job = Some(Job {
                    stop,
                    updates,
                    previous,
                });
                s.page = true;
                s.note.clear();
                s.place.clear();

                s.worker = Some(std::thread::spawn(move || {
                    if let Some(report) = scan::run(
                        disk,
                        home(),
                        &flag,
                        || {
                            usage
                                .recv_timeout(std::time::Duration::from_secs(2))
                                .unwrap_or_default()
                        },
                        &mut |r, p| {
                            let _ = tx.try_send((r, p));
                        },
                    ) {
                        let _ = tx.send((report, String::new()));
                    }
                }));
                return Task::batch([
                    top(),
                    Task::perform(
                        async move {
                            let history = tokio::time::timeout(
                                std::time::Duration::from_secs(2),
                                enzimos_shell::history_client::usage(),
                            )
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .map(|v| {
                                (
                                    v.history_bytes.unwrap_or_default(),
                                    v.system_bytes.unwrap_or_default().saturating_add(
                                        v.restore_points.and_then(|r| r.bytes).unwrap_or_default(),
                                    ),
                                )
                            })
                            .unwrap_or_default();

                            let _ = send_usage.send(history);
                        },
                        |()| go(Step::Tick),
                    ),
                ]);
            }
            Step::Tick
                if s.pending
                    && s.worker
                        .as_ref()
                        .is_none_or(std::thread::JoinHandle::is_finished) =>
            {
                s.pending = false;
                return self.storage_update(Step::Start);
            }
            Step::Tick => {
                if let Some(job) = &s.job {
                    match job.updates.try_recv() {
                        Ok((mut r, place)) => {
                            if r.time != 0 {
                                s.job = None;
                                let result = r.clone();
                                let disk = if s.on_home { "/home" } else { "/" };
                                std::thread::spawn(move || {
                                    if let Err(error) = save(disk, &result) {
                                        eprintln!("storage cache {error}");
                                    }
                                });
                            }
                            labels(&mut r);
                            s.report = r;
                            s.place = place;
                            s.hover = None;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            s.restore();
                            s.note = tr("shell-storage-error").into();
                        }
                        _ => {}
                    }
                }
            }
            Step::Stop => s.restore(),
            Step::Show => s.page = true,
            Step::Back => {
                if s.way.pop().is_none() {
                    s.leave();
                    return Task::batch([top(), self.storage_load()]);
                }
                s.clear();
            }
            Step::Drive(path) => s.drive = Some(path),
            Step::Hover(way) => s.hover = way,
            Step::Menu(way) => s.menu = way,
            Step::Enter(way) if !s.running() && !s.node(&way).kids.is_empty() => {
                s.way = way;
                s.clear();
            }
            Step::Opened(false) => s.note = tr("shell-storage-error").into(),
            Step::Files(_) | Step::Apps => {
                s.menu = None;
                let (program, arg) = if let Step::Files(way) = step {
                    if way.first() != Some(&0) {
                        return Task::none();
                    }
                    let Some(path) = s.node(&way).path.clone().filter(|p| p.is_absolute()) else {
                        return Task::none();
                    };
                    ("xdg-open", path)
                } else {
                    ("enzim-store", PathBuf::from("library"))
                };
                return Task::perform(
                    async move {
                        if arg.is_absolute()
                            && (!tokio::fs::canonicalize(&arg).await.is_ok_and(|p| p == arg)
                                || !tokio::fs::symlink_metadata(&arg)
                                    .await
                                    .is_ok_and(|m| m.is_dir()))
                        {
                            return false;
                        }
                        tokio::process::Command::new(program)
                            .arg(arg)
                            .status()
                            .await
                            .is_ok_and(|v| v.success())
                    },
                    |ok| go(Step::Opened(ok)),
                );
            }
            _ => {}
        }
        if reset {
            return top();
        }
        Task::none()
    }
}
fn top() -> Task<Message> {
    iced::widget::operation::snap_to(
        "settings-scroll",
        iced::widget::scrollable::RelativeOffset::START,
        iced::widget::operation::Animation::Instant,
    )
}
