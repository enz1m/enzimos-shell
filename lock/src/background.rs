//! The lock/login backdrop: an embedded default scene, with personal image,
//! solid-colour and live wallpaper choices respected.

use enzimos_shell::desktop_preferences::{Wallpaper, WallpaperKind};
use raster::{RgbaImage, imageops};
use std::path::Path;

/// Premultiplication is not needed: every backdrop is opaque.
pub(crate) struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
impl Picture {
    fn from(image: RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        }
    }
    pub(crate) fn solid(width: u32, height: u32, color: [u8; 3]) -> Self {
        let pixel = [color[0], color[1], color[2], 255];
        Self {
            width,
            height,
            rgba: pixel.repeat((width * height) as usize),
        }
    }
}

pub(crate) struct Backdrop {
    pub sharp: Picture,
    /// A small, blurred copy; drawn scaled up behind the password prompt.
    pub soft: Picture,
    /// Live scenes draw their own clock, so the lock screen does not add one.
    pub has_clock: bool,
    pub light: bool,
    pub tone: std::sync::Arc<crate::legibility::Tone>,
}

fn hex(color: &str) -> [u8; 3] {
    let value = u32::from_str_radix(color.trim_start_matches('#'), 16).unwrap_or(0x172b40);
    [(value >> 16) as u8, (value >> 8) as u8, value as u8]
}

fn cover(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    if image.width() == width && image.height() == height {
        return image.clone();
    }
    let aspect = f64::from(width.max(1)) / f64::from(height.max(1));
    let source_aspect = f64::from(image.width()) / f64::from(image.height().max(1));
    let (crop_w, crop_h) = if source_aspect > aspect {
        (
            (f64::from(image.height()) * aspect).round().max(1.0) as u32,
            image.height(),
        )
    } else {
        (
            image.width(),
            (f64::from(image.width()) / aspect).round().max(1.0) as u32,
        )
    };
    let cropped = imageops::crop_imm(
        image,
        (image.width() - crop_w) / 2,
        (image.height() - crop_h) / 2,
        crop_w,
        crop_h,
    );
    imageops::resize(
        &cropped.to_image(),
        width,
        height,
        imageops::FilterType::Triangle,
    )
}

pub(crate) fn soften(image: &RgbaImage) -> Picture {
    let small = imageops::resize(
        image,
        (image.width() / 16).max(8),
        (image.height() / 16).max(8),
        imageops::FilterType::Triangle,
    );
    let mut soft = imageops::fast_blur(&small, 2.5);
    // Blurring averages colours towards grey; give the picture its warmth back.
    for pixel in soft.pixels_mut() {
        let [r, g, b, _] = pixel.0.map(f32::from);
        let grey = 0.299 * r + 0.587 * g + 0.114 * b;
        for channel in &mut pixel.0[..3] {
            *channel = (grey + (f32::from(*channel) - grey) * 1.3).clamp(0.0, 255.0) as u8;
        }
    }
    Picture::from(soft)
}

fn flatten(image: &mut RgbaImage, color: [u8; 3]) {
    for pixel in image.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        if alpha == 255 {
            continue;
        }
        for (channel, background) in pixel.0[..3].iter_mut().zip(color) {
            *channel = ((u32::from(*channel) * alpha + u32::from(background) * (255 - alpha) + 127)
                / 255) as u8;
        }
        pixel[3] = 255;
    }
}

fn image_file(path: &Path, width: u32, height: u32) -> Option<RgbaImage> {
    let image = enzimos_shell::profile_image::decode(path).ok()?;
    Some(cover(&image, width, height))
}

// Builds the backdrop for one output size, falling back to the wallpaper
// colour whenever a file cannot be read.
pub(crate) fn load(wallpaper: &Wallpaper, width: u32, height: u32) -> Backdrop {
    // The desktop's first-run picture in the variant for this output's shape,
    // then the desktop's fallback picture, then the one built in.
    let default = || {
        std::env::var_os("ENZUI_DESKTOP_ROOT")
            .and_then(|root| {
                let root = Path::new(&root);
                let picture = enzimos_shell::desktop_preferences::bundled_for_shape(
                    &root.join(enzimos_shell::desktop_preferences::FIRST_RUN_WALLPAPER),
                    width,
                    height,
                );
                image_file(&picture, width, height)
                    .or_else(|| image_file(&root.join("assets/wallpaper.png"), width, height))
            })
            .or_else(|| {
                raster::load_from_memory(include_bytes!("../../assets/wallpaper.png"))
                    .ok()
                    .map(|image| cover(&image.to_rgba8(), width, height))
            })
    };
    let image = match wallpaper.kind {
        WallpaperKind::Color => None,
        WallpaperKind::Image => wallpaper.image.as_deref().and_then(|p| {
            use enzimos_shell::desktop_preferences::{
                bundled_for_shape, desktop_picture, fit_desktop_picture,
            };
            let path = Path::new(p);
            if wallpaper.different_desktops
                && wallpaper.fit == enzimos_shell::desktop_preferences::WallpaperFit::Fill
                && let Some(file) = desktop_picture(path, 0, width, height)
                && let Ok(image) = raster::open(file)
            {
                return Some(fit_desktop_picture(&image.into_rgba8(), width, height));
            }
            image_file(&bundled_for_shape(path, width, height), width, height)
        }),
        WallpaperKind::Default | WallpaperKind::Live => default(),
    };
    match image {
        Some(mut image) => {
            flatten(&mut image, hex(&wallpaper.color));
            still(image)
        }
        None => {
            let color = hex(&wallpaper.color);
            Backdrop {
                sharp: Picture::solid(width, height, color),
                soft: Picture::solid(8, 8, color),
                has_clock: false,
                tone: crate::legibility::Tone::uniform(color),
                light: (0.299 * f32::from(color[0])
                    + 0.587 * f32::from(color[1])
                    + 0.114 * f32::from(color[2]))
                    / 255.0
                    > 0.65,
            }
        }
    }
}

/// The installed picture of this name.
pub(crate) fn bundled(name: &str) -> Option<String> {
    let path = Path::new(&std::env::var_os("ENZUI_DESKTOP_ROOT")?)
        .join(enzimos_shell::desktop_preferences::BUNDLED_PICTURES)
        .join(format!("{name}.webp"));
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

/// A picture an account shares with the login screen.
pub(crate) fn published(png: &[u8], width: u32, height: u32) -> Option<Backdrop> {
    let image = raster::load_from_memory_with_format(png, raster::ImageFormat::Png).ok()?;
    let mut image = cover(&image.to_rgba8(), width, height);
    flatten(&mut image, [0; 3]);
    Some(still(image))
}

fn still(image: RgbaImage) -> Backdrop {
    Backdrop {
        light: luma(&image) > 0.65,
        tone: crate::legibility::Tone::measure(image.width(), image.height(), image.as_raw()),
        soft: soften(&image),
        sharp: Picture::from(image),
        has_clock: false,
    }
}

/// The lock screen's own picture when it has one that still exists,
/// otherwise the desktop wallpaper as the desktop shows it.
pub(crate) fn selected(
    wallpaper: &Wallpaper,
    clock: &enzimos_shell::session_preferences::LockClock,
    light: bool,
) -> Wallpaper {
    let mut selected = wallpaper.clone();
    if let Some(path) = &clock.background {
        selected.kind = WallpaperKind::Image;
        selected.image = Some(path.clone());
        if selected.resolved().kind == WallpaperKind::Image {
            return selected;
        }
        selected = wallpaper.clone();
    }
    selected.resolved().themed(light)
}

pub(crate) fn luma(image: &RgbaImage) -> f32 {
    let mut sum = 0.0;
    for y in 0..3 {
        for x in 0..4 {
            let p = image.get_pixel(
                ((2 * x + 1) * image.width() / 8).min(image.width() - 1),
                ((2 * y + 1) * image.height() / 6).min(image.height() - 1),
            );
            sum += (0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]))
                / 255.0;
        }
    }
    sum / 12.0
}
