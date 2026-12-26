//! Application icons kept in memory: where each one is, and its picture at the sizes in use.
//!
//! Views draw from here without touching the disk. Entries stay usable while a background
//! thread replaces them after the installed apps, the icon theme or the output scale change.

use crate::search::catalogue::{self, FileIdentity};
use enzui_widgets::icon::IconSource;
use iced::widget::image::Handle;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

/// The most memory the pictures may take.
const PICTURE_BYTES: usize = 24 * 1024 * 1024;
/// The sizes a window's icon is drawn at in the Overview and the window switcher.
const WINDOW_SIZES: [f32; 3] = [18.0, 34.0, 48.0];
const LOCATIONS: usize = 2048;
const NAMES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Wanted {
    App(String),
    Themed(String),
}

type Location = (Wanted, u32, u32);

struct Picture {
    file: Option<FileIdentity>,
    pixels: u32,
    /// Absent when the file cannot be drawn.
    handle: Option<Handle>,
    bytes: usize,
    used: AtomicU64,
}

#[derive(Default)]
struct Cache {
    names: HashMap<String, Option<String>>,
    locations: HashMap<Location, Option<PathBuf>>,
    /// By file, then by the bits of the logical size.
    pictures: HashMap<PathBuf, HashMap<u32, Picture>>,
    bytes: usize,
    scales: HashMap<String, f32>,
}

impl Cache {
    fn scale(&self) -> f32 {
        self.scales.values().copied().fold(1.0, f32::max)
    }

    fn insert(&mut self, path: PathBuf, size: u32, picture: Picture) {
        self.bytes += picture.bytes;
        if let Some(old) = self.pictures.entry(path).or_default().insert(size, picture) {
            self.bytes -= old.bytes;
        }
        while self.bytes > PICTURE_BYTES {
            let Some((path, size)) = self
                .pictures
                .iter()
                .flat_map(|(path, sizes)| {
                    sizes.iter().filter(|(_, picture)| picture.bytes > 0).map(
                        move |(size, picture)| (picture.used.load(Ordering::Relaxed), path, *size),
                    )
                })
                .min()
                .map(|(_, path, size)| (path.clone(), size))
            else {
                return;
            };
            self.remove(&path, size);
        }
    }

    fn remove(&mut self, path: &Path, size: u32) {
        if let Some(sizes) = self.pictures.get_mut(path) {
            if let Some(old) = sizes.remove(&size) {
                self.bytes -= old.bytes;
            }
            if sizes.is_empty() {
                self.pictures.remove(path);
            }
        }
    }
}

static CACHE: LazyLock<RwLock<Cache>> = LazyLock::new(RwLock::default);
static CLOCK: AtomicU64 = AtomicU64::new(0);
static QUEUED: LazyLock<Mutex<HashSet<(PathBuf, u32)>>> = LazyLock::new(Mutex::default);

fn read() -> RwLockReadGuard<'static, Cache> {
    CACHE.read().unwrap_or_else(PoisonError::into_inner)
}

fn write() -> RwLockWriteGuard<'static, Cache> {
    CACHE.write().unwrap_or_else(PoisonError::into_inner)
}

fn queued() -> std::sync::MutexGuard<'static, HashSet<(PathBuf, u32)>> {
    QUEUED.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Job {
    Picture(PathBuf, u32),
    Refresh,
}

fn send(job: Job) {
    static JOBS: LazyLock<Option<mpsc::Sender<Job>>> = LazyLock::new(|| {
        let (sender, jobs) = mpsc::channel();
        std::thread::Builder::new()
            .name("app-icons".into())
            .spawn(move || {
                let _ = rustix::process::setpriority_process(None, 10);
                for job in jobs {
                    match job {
                        Job::Picture(path, size) => {
                            load(&path, size);
                            queued().remove(&(path, size));
                        }
                        Job::Refresh => replace_all(),
                    }
                }
            })
            .ok()
            .map(|_| sender)
    });
    if let Some(jobs) = &*JOBS {
        let _ = jobs.send(job);
    }
}

/// Renders `base` at `size` with a small corner badge of `owner`'s icon at the bottom right.
pub fn web_app_badged<'a, M: 'a>(
    base: iced::Element<'a, M>,
    badge: Option<&Path>,
    size: f32,
    palette: &enzui_theme::Palette,
) -> iced::Element<'a, M> {
    use iced::{
        Alignment, Border, Color, Element, Shadow, Vector,
        widget::{container, stack},
    };

    let badge_outer = (size * 0.44).clamp(13.0, 22.0).round();
    let badge_icon = (badge_outer - 4.0).max(9.0);
    let badge_glyph: Element<'a, M> = match badge {
        Some(path) => icon(path, badge_icon).into_element(badge_icon),
        None => enzui_widgets::icon::enz_icon("globe")
            .size(badge_icon)
            .tint(palette.accent)
            .into_element(),
    };
    let bg = palette.surface;
    let border_color = palette.border;
    let shadow_color = Color {
        a: 0.30,
        ..palette.shadow
    };
    let badge = container(badge_glyph)
        .center(badge_outer)
        .style(move |_| container::Style {
            background: Some(bg.into()),
            border: Border {
                radius: (badge_outer / 2.0).into(),
                width: 1.0,
                color: border_color,
            },
            shadow: Shadow {
                color: shadow_color,
                blur_radius: 2.0,
                offset: Vector::new(0.0, 1.0),
            },
            ..Default::default()
        });
    let positioned_badge = container(badge)
        .width(size)
        .height(size)
        .align_x(Alignment::End)
        .align_y(Alignment::End);
    stack![container(base).center(size), positioned_badge]
        .width(size)
        .height(size)
        .into()
}

/// The icon file at `path`, to be drawn at `size` logical pixels.
///
/// Never waits: a picture that is not in memory yet is read in the background, and the file
/// itself is drawn until then.
pub fn icon(path: &Path, size: f32) -> IconSource {
    let known = read()
        .pictures
        .get(path)
        .and_then(|sizes| sizes.get(&size.to_bits()))
        .map(|picture| {
            picture
                .used
                .store(CLOCK.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
            picture.handle.clone()
        });
    match known {
        Some(Some(handle)) => handle.into(),
        Some(None) => crate::icon_theme::source(path),
        None => {
            warm([path], size);
            crate::icon_theme::source(path)
        }
    }
}

/// Reads pictures in the background, for icons that will be drawn at `size` soon.
pub fn warm<P: AsRef<Path>>(paths: impl IntoIterator<Item = P>, size: f32) {
    let size = size.to_bits();
    let missing: Vec<PathBuf> = {
        let cache = read();
        paths
            .into_iter()
            .map(|path| path.as_ref().to_owned())
            .filter(|path| {
                cache
                    .pictures
                    .get(path)
                    .is_none_or(|sizes| !sizes.contains_key(&size))
            })
            .collect()
    };
    for path in missing {
        if queued().insert((path.clone(), size)) {
            send(Job::Picture(path, size));
        }
    }
}

/// Reads pictures now. Blocks, so call it before the view that needs them is shown.
pub fn read_files<'a>(paths: impl IntoIterator<Item = &'a PathBuf>, size: f32) {
    for path in paths {
        load(path, size.to_bits());
    }
}

/// Finds and reads the icons of open windows by app ID. Blocks like [`read_files`].
pub fn read_windows<'a>(ids: impl IntoIterator<Item = &'a str>) {
    let ids: HashSet<_> = ids.into_iter().collect();
    for path in ids.into_iter().filter_map(|id| identity(id).1) {
        for size in WINDOW_SIZES {
            load(&path, size.to_bits());
        }
    }
}

/// Tells the cache how many physical pixels a logical one has on an output.
pub fn set_scale(output: &str, scale: f32) {
    if read().scales.get(output) == Some(&scale) {
        return;
    }
    let changed = {
        let mut cache = write();
        let before = cache.scale();
        cache.scales.insert(output.to_owned(), scale);
        cache.scale().to_bits() != before.to_bits() && !cache.pictures.is_empty()
    };
    if changed {
        send(Job::Refresh);
    }
}

/// Looks everything up again in the background, keeping the current icons until then.
pub(crate) fn refresh() {
    let empty = {
        let cache = read();
        cache.names.is_empty() && cache.locations.is_empty() && cache.pictures.is_empty()
    };
    if !empty {
        send(Job::Refresh);
    }
}

/// A running app's name and icon file, each absent when it has none.
pub(crate) fn identity(id: &str) -> (Option<String>, Option<PathBuf>) {
    let known = read().names.get(id).cloned();
    let name = known.unwrap_or_else(|| {
        let name = catalogue::name_for_app_id(id);
        let mut cache = write();
        if cache.names.len() >= NAMES {
            cache.names.clear();
        }
        cache.names.insert(id.to_owned(), name.clone());
        name
    });
    (name, for_app(id, 48, 48))
}

/// The icon file of a running app.
pub(crate) fn for_app(id: &str, size: u32, pixels: u32) -> Option<PathBuf> {
    locate((Wanted::App(id.to_owned()), size, pixels))
}

/// The file of a named icon in the current theme.
pub(crate) fn themed(name: &str, size: u32, pixels: u32) -> Option<PathBuf> {
    locate((Wanted::Themed(name.to_owned()), size, pixels))
}

fn locate(wanted: Location) -> Option<PathBuf> {
    if let Some(known) = read().locations.get(&wanted) {
        return known.clone();
    }
    let found = find(&wanted);
    let mut cache = write();
    if cache.locations.len() >= LOCATIONS {
        cache.locations.clear();
    }
    cache.locations.insert(wanted, found.clone());
    found
}

fn find((wanted, size, pixels): &Location) -> Option<PathBuf> {
    match wanted {
        Wanted::App(id) => catalogue::find_icon_for_app_id(id, *size, *pixels),
        Wanted::Themed(name) => crate::icon_theme::lookup_for_output(name, *size, *pixels),
    }
}

fn replace_all() {
    let (names, locations, pictures): (Vec<_>, Vec<_>, Vec<_>) = {
        let cache = read();
        (
            cache.names.keys().cloned().collect(),
            cache.locations.keys().cloned().collect(),
            cache
                .pictures
                .iter()
                .flat_map(|(path, sizes)| sizes.keys().map(|size| (path.clone(), *size)))
                .collect(),
        )
    };
    for id in names {
        let name = catalogue::name_for_app_id(&id);
        write().names.insert(id, name);
    }
    for wanted in locations {
        let found = find(&wanted);
        write().locations.insert(wanted, found);
    }
    for (path, size) in pictures {
        if path.exists() {
            load(&path, size);
        } else {
            write().remove(&path, size);
        }
    }
}

/// Reads one picture unless the cached one is current.
fn load(path: &Path, size: u32) {
    let file = FileIdentity::capture(path).ok();
    let pixels = {
        let cache = read();
        let pixels = (f32::from_bits(size) * cache.scale())
            .round()
            .clamp(1.0, 512.0) as u32;
        if cache
            .pictures
            .get(path)
            .and_then(|sizes| sizes.get(&size))
            .is_some_and(|picture| picture.pixels == pixels && picture.file == file)
        {
            return;
        }
        pixels
    };
    let image = draw(path, pixels);
    let picture = Picture {
        file,
        pixels,
        bytes: image.as_ref().map_or(0, |image| image.as_raw().len()),
        handle: image
            .map(|image| Handle::from_rgba(image.width(), image.height(), image.into_raw())),
        used: AtomicU64::new(CLOCK.fetch_add(1, Ordering::Relaxed)),
    };
    write().insert(path.to_owned(), size, picture);
}

/// The icon at the size it is shown, no larger than `pixels` on either side.
pub(crate) fn draw(path: &Path, pixels: u32) -> Option<raster::RgbaImage> {
    use resvg::{tiny_skia, usvg};
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        let tree =
            usvg::Tree::from_data(&std::fs::read(path).ok()?, &usvg::Options::default()).ok()?;
        let (width, height) = (tree.size().width(), tree.size().height());
        let scale = pixels as f32 / width.max(height);
        let side = |length: f32| ((length * scale).round() as u32).max(1);
        let mut canvas = tiny_skia::Pixmap::new(side(width), side(height))?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut canvas.as_mut(),
        );
        let (width, height) = (canvas.width(), canvas.height());
        let bytes = canvas
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let color = pixel.demultiply();
                [color.red(), color.green(), color.blue(), color.alpha()]
            })
            .collect();
        return raster::RgbaImage::from_raw(width, height, bytes);
    }
    let image = crate::profile_image::decode(&std::fs::canonicalize(path).ok()?).ok()?;
    if image.width().max(image.height()) <= pixels {
        return Some(image);
    }
    let image = raster::DynamicImage::ImageRgba32F(raster::ImageBuffer::from_fn(
        image.width(),
        image.height(),
        |x, y| {
            let [red, green, blue, alpha] = image.get_pixel(x, y).0.map(|v| f32::from(v) / 255.0);
            raster::Rgba([red * alpha, green * alpha, blue * alpha, alpha])
        },
    ))
    .resize(pixels, pixels, raster::imageops::FilterType::CatmullRom)
    .into_rgba32f();
    Some(raster::ImageBuffer::from_fn(
        image.width(),
        image.height(),
        |x, y| {
            let [red, green, blue, alpha] = image.get_pixel(x, y).0;
            let alpha = alpha.clamp(0.0, 1.0);
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let plain = |v: f32| if alpha > 0.0 { byte(v / alpha) } else { 0 };
            raster::Rgba([plain(red), plain(green), plain(blue), byte(alpha)])
        },
    ))
}
