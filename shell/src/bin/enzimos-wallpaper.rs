//! Renders image or colour wallpaper surfaces for the desktop.
use enzimos_shell::desktop_preferences::{bundled_counterpart, bundled_for_shape, bundled_light};
use enzimos_shell::{
    delegate_surface_scale,
    i18n::diagnostic as tr,
    surface_scale::{ScaleHandler, ScaleProtocols, SurfaceScale},
};
use std::env;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use wayland_protocols::wp::alpha_modifier::v1::client::{
    wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1, wp_alpha_modifier_v1::WpAlphaModifierV1,
};

use raster::{RgbaImage, imageops};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_region, wl_shm, wl_surface},
};

#[allow(
    dead_code,
    non_camel_case_types,
    non_upper_case_globals,
    unused_imports,
    clippy::all,
    clippy::pedantic,
    reason = "Wayland scanner generates protocol bindings with upstream naming and signatures."
)]
mod material_protocol {
    use wayland_client;
    use wayland_client::protocol::*;
    pub(super) mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../protocols/enzui-material-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("../protocols/enzui-material-v1.xml");
}
use enzimos_shell::desktop_preferences::{desktop_picture, fit_desktop_picture};
use material_protocol::{
    enzui_wallpaper_manager_v1::EnzuiWallpaperManagerV1,
    enzui_wallpaper_set_v1::{EnzuiWallpaperSetV1, Event as PictureEvent},
};

const FADE: Duration = Duration::from_millis(280);

#[derive(Clone)]
struct Preferences {
    color: [u8; 3],
    image: Option<PathBuf>,
    fit: String,
    animate: bool,
    held: bool,
    different: bool,
}

impl Preferences {
    fn parse(args: &mut impl Iterator<Item = String>) -> Result<Self, String> {
        let color = args
            .next()
            .ok_or_else(|| tr("shell-missing-wallpaper-color"))?;
        let fit = args
            .next()
            .ok_or_else(|| tr("shell-missing-wallpaper-image-fit"))?;
        let image = args
            .next()
            .ok_or_else(|| tr("shell-missing-wallpaper-image-path"))?;
        let animate = args
            .next()
            .ok_or_else(|| tr("shell-missing-wallpaper-fade-mode"))?;
        if !["fill", "fit", "center", "stretch", "tile"].contains(&fit.as_str()) {
            return Err(tr("shell-invalid-wallpaper-arguments").into());
        }
        let bytes = color.as_bytes();
        if bytes.len() != 6 || !bytes.iter().all(u8::is_ascii_hexdigit) {
            return Err(tr("shell-invalid-wallpaper-color").into());
        }
        let mut parsed = [0; 3];
        for (channel, pair) in parsed.iter_mut().zip(bytes.as_chunks::<2>().0.iter()) {
            let pair =
                std::str::from_utf8(pair).map_err(|_| tr("shell-invalid-wallpaper-color"))?;
            *channel =
                u8::from_str_radix(pair, 16).map_err(|_| tr("shell-invalid-wallpaper-color"))?;
        }
        let color = parsed;
        let image = (image != "-").then(|| PathBuf::from(image));
        if image.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(tr("shell-wallpaper-image-must-be-absolute").into());
        }
        let different = animate.ends_with("-desktops");
        let (animate, held) = match animate.strip_suffix("-desktops").unwrap_or(&animate) {
            "fade" => (true, false),
            "immediate" => (false, false),
            "held" => (false, true),
            _ => return Err(tr("shell-invalid-wallpaper-fade-mode").into()),
        };
        Ok(Self {
            color,
            image,
            fit,
            animate,
            held,
            different,
        })
    }
}

// Keep only the two bundled variants per output. File-backed cache pages can
// be reclaimed while the desktop is idle. Never cache an imported picture.
struct PictureCache {
    file: PathBuf,
    key: [u8; 8],
}

impl PictureCache {
    fn new(settings: &Preferences, width: u32, height: u32, slot: usize) -> Option<Self> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let image = settings.image.as_ref()?;
        bundled_counterpart(image)?;
        let path = if settings.fit == "fill" {
            bundled_for_shape(image, width, height)
        } else {
            image.clone()
        };
        let meta = path.metadata().ok()?;
        let mut hash = DefaultHasher::new();
        (
            path,
            meta.len(),
            meta.modified().ok()?,
            width,
            height,
            settings.color,
            &settings.fit,
        )
            .hash(&mut hash);
        let root = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::home_dir().map(|p| p.join(".cache")))?;
        let mode = if bundled_light(image) {
            "light"
        } else {
            "dark"
        };
        Some(Self {
            file: root.join(format!("enzimos-shell/wallpaper-{slot}-{mode}.rgb")),
            key: hash.finish().to_ne_bytes(),
        })
    }

    fn open(&self, count: usize) -> Option<std::fs::File> {
        let mut file = std::fs::File::open(&self.file).ok()?;
        let mut key = [0; 8];
        file.read_exact(&mut key).ok()?;
        (key == self.key && file.metadata().ok()?.len() == 8 + count as u64 * 3).then_some(file)
    }

    fn save(&self, pixels: &[[u8; 3]]) -> std::io::Result<()> {
        let dir = self.file.parent().expect("Wallpaper cache directory");
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&self.key)?;
        tmp.write_all(pixels.as_flattened())?;
        tmp.persist(&self.file)?;
        Ok(())
    }
}

fn pixels(
    settings: &Preferences,
    width: u32,
    height: u32,
    slot: usize,
) -> Result<Vec<[u8; 3]>, String> {
    let count = width
        .checked_mul(height)
        .filter(|size| *size <= 16 * 1024 * 1024)
        .ok_or_else(|| tr("shell-wallpaper-output-is-too-large"))? as usize;
    let Some(path) = &settings.image else {
        return Ok(vec![settings.color; count]);
    };
    let cache = PictureCache::new(settings, width, height, slot);
    if let Some(mut file) = cache.as_ref().and_then(|c| c.open(count)) {
        let mut result = vec![[0; 3]; count];
        if file.read_exact(result.as_flattened_mut()).is_ok() {
            return Ok(result);
        }
    }
    let path = if settings.fit == "fill" {
        bundled_for_shape(path, width, height)
    } else {
        path.clone()
    };
    let image =
        raster::open(&path).map_err(|_| tr("shell-wallpaper-image-could-not-be-decoded"))?;
    if image.width() == 0
        || image.height() == 0
        || image.width() > 4096
        || image.height() > 4096
        || image.width() * image.height() > 16 * 1024 * 1024
    {
        return Err(tr("shell-wallpaper-image-dimensions-exceed-their-bounds").into());
    }
    let image = image.to_rgba8();
    let canvas = match settings.fit.as_str() {
        "fill" => raster::DynamicImage::ImageRgba8(image)
            .resize_to_fill(width, height, imageops::FilterType::Triangle)
            .to_rgba8(),
        "stretch" => imageops::resize(&image, width, height, imageops::FilterType::Triangle),
        "fit" => {
            let mut canvas = RgbaImage::from_pixel(
                width,
                height,
                raster::Rgba([settings.color[0], settings.color[1], settings.color[2], 255]),
            );
            let sized = raster::DynamicImage::ImageRgba8(image)
                .resize(width, height, imageops::FilterType::Triangle)
                .to_rgba8();
            let x = (i64::from(width) - i64::from(sized.width())) / 2;
            let y = (i64::from(height) - i64::from(sized.height())) / 2;
            imageops::overlay(&mut canvas, &sized, x, y);
            canvas
        }
        "center" => {
            let mut canvas = RgbaImage::from_pixel(
                width,
                height,
                raster::Rgba([settings.color[0], settings.color[1], settings.color[2], 255]),
            );
            imageops::overlay(
                &mut canvas,
                &image,
                (i64::from(width) - i64::from(image.width())) / 2,
                (i64::from(height) - i64::from(image.height())) / 2,
            );
            canvas
        }
        "tile" => {
            let mut canvas = RgbaImage::from_pixel(
                width,
                height,
                raster::Rgba([settings.color[0], settings.color[1], settings.color[2], 255]),
            );
            for y in (0..height).step_by(image.height() as usize) {
                for x in (0..width).step_by(image.width() as usize) {
                    imageops::overlay(&mut canvas, &image, i64::from(x), i64::from(y));
                }
            }
            canvas
        }
        _ => unreachable!(),
    };
    let mut result = Vec::with_capacity(count);
    for pixel in canvas.pixels() {
        let a = u32::from(pixel[3]);
        if a == 255 {
            result.push([pixel[0], pixel[1], pixel[2]]);
        } else {
            result.push([
                ((u32::from(pixel[0]) * a + u32::from(settings.color[0]) * (255 - a) + 127) / 255)
                    as u8,
                ((u32::from(pixel[1]) * a + u32::from(settings.color[1]) * (255 - a) + 127) / 255)
                    as u8,
                ((u32::from(pixel[2]) * a + u32::from(settings.color[2]) * (255 - a) + 127) / 255)
                    as u8,
            ]);
        }
    }
    if let Some(cache) = cache {
        let _ = cache.save(&result);
    }
    Ok(result)
}

fn packed_pixel(rgb: [u8; 3], opacity: u8) -> [u8; 4] {
    if opacity == 255 {
        return [rgb[2], rgb[1], rgb[0], 255];
    }
    let [r, g, b] =
        rgb.map(|component| ((u16::from(component) * u16::from(opacity) + 127) / 255) as u8);
    [b, g, r, opacity]
}

#[allow(
    unsafe_code,
    reason = "reclaim glibc brk heap pages after one-shot wallpaper decode"
)]
fn reclaim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: `malloc_trim(0)` is a thread-safe glibc hint that returns free
    // top-of-heap pages to the OS without invalidating any live allocations.
    unsafe {
        let _ = libc::malloc_trim(0);
    }
}

struct Screen {
    output: wl_output::WlOutput,
    layer: LayerSurface,
    scale: SurfaceScale,
    alpha: Option<WpAlphaModifierSurfaceV1>,
    pixels: Vec<[u8; 3]>,
    pool: Option<SlotPool>,
    fade_pool: Option<SlotPool>,
    size: (u32, u32),
    started: Option<Instant>,
    pending_frame: Option<bool>,
    dirty: bool,
    completed: bool,
    pictures: Option<EnzuiWallpaperSetV1>,
    original: Option<PathBuf>,
    position: u32,
}

struct Wallpaper {
    registry: RegistryState,
    output: OutputState,
    compositor: CompositorState,
    scale_protocols: Option<ScaleProtocols>,
    layer_shell: LayerShell,
    manager: Option<EnzuiWallpaperManagerV1>,
    positions: std::collections::HashMap<String, u32>,
    alpha_manager: Option<WpAlphaModifierV1>,
    shm: Shm,
    settings: Preferences,
    overrides: std::collections::HashMap<String, Preferences>,
    screens: Vec<Screen>,
    announced: bool,
}

impl Wallpaper {
    fn add(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let info = self.output.info(&output);
        // Remote-session app outputs are streamed, never part of the desktop.
        if info
            .as_ref()
            .and_then(|i| i.name.as_deref())
            .is_some_and(|name| name.starts_with("ENZREMOTE-"))
            || self.screens.iter().any(|s| s.output == output)
        {
            return;
        }
        let scale = info.map_or(1, |i| i.scale_factor.clamp(1, 4));
        let surface = self.compositor.create_surface(qh);
        let region = self.compositor.wl_compositor().create_region(qh, ());
        surface.set_input_region(Some(&region));
        let scale = SurfaceScale::new(scale, self.scale_protocols.as_ref(), &surface, qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Background,
            Some("enzimos-wallpaper"),
            Some(&output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();
        self.screens.push(Screen {
            output,
            alpha: self
                .alpha_manager
                .as_ref()
                .map(|m| m.get_surface(layer.wl_surface(), qh, ())),
            layer,
            scale,
            pixels: Vec::new(),
            pool: None,
            fade_pool: None,
            size: (0, 0),
            started: None,
            pending_frame: None,
            dirty: false,
            completed: false,
            pictures: None,
            original: None,
            position: 0,
        });
    }

    fn render(&mut self, index: usize, qh: &QueueHandle<Self>) {
        if self.settings.held {
            // The compositor stacks layers by creation, so one without a buffer keeps its place.
            self.screens[index].dirty = false;
            self.screens[index].completed = true;
        } else {
            self.prepare(index);
            self.draw(index, qh);
        }
    }

    /// Decodes the held picture, then shows it once standard input closes.
    fn reveal(
        &mut self,
        queue: &mut EventQueue<Self>,
        qh: &QueueHandle<Self>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.settings.held = false;
        for index in 0..self.screens.len() {
            self.prepare(index);
        }
        std::io::stdin().read_to_end(&mut Vec::new())?;
        for index in 0..self.screens.len() {
            self.draw(index, qh);
        }
        queue.roundtrip(self)?;
        std::io::stdout().write_all(b"shown\n")?;
        Ok(())
    }

    fn prepare(&mut self, index: usize) {
        let screen = &mut self.screens[index];
        let (width, height) = screen.scale.scale().physical(screen.size);
        let name = self.output.info(&screen.output).and_then(|info| info.name);
        screen.position = name
            .as_ref()
            .and_then(|n| self.positions.get(n))
            .copied()
            .unwrap_or_default();
        let settings = name.as_ref().and_then(|n| self.overrides.get(n));
        if let Some(old) = screen.pictures.take() {
            old.destroy();
        }
        let chosen = settings.unwrap_or(&self.settings);
        screen.original = None;
        screen.pixels = self
            .manager
            .as_ref()
            .and_then(|_| {
                let path = chosen
                    .image
                    .as_ref()
                    .filter(|_| chosen.different && chosen.fit == "fill")?;
                let image = load_page(path, screen.position as usize, width, height)?;
                screen.original = Some(path.clone());
                Some(image.pixels().map(|p| [p[0], p[1], p[2]]).collect())
            })
            .or_else(|| {
                settings.and_then(|override_settings| {
                    pixels(override_settings, width, height, index).ok()
                })
            })
            .unwrap_or_else(|| {
                pixels(&self.settings, width, height, index)
                    .expect("Wallpaper image could not be rendered")
            });
        // Resizing a mapped set replaces its texture in place. Restarting the fade would expose the layer below.
        if screen.original.is_none() {
            screen.started = None;
        }
        // A callback for the previous size cannot acknowledge the replacement.
        screen.pending_frame = screen.pending_frame.map(|_| false);
        screen.completed = false;
        screen.dirty = false;
    }

    fn draw(&mut self, index: usize, qh: &QueueHandle<Self>) {
        let screen = &mut self.screens[index];
        let (width, height) = screen.scale.scale().physical(screen.size);
        let elapsed = screen
            .started
            .map_or(Duration::ZERO, |start| start.elapsed());
        let opacity = if self.settings.animate {
            ((elapsed.as_secs_f32() / FADE.as_secs_f32()).min(1.0) * 255.0)
                .round()
                .max(1.0) as u8
        } else {
            255
        };
        let surface = screen.layer.wl_surface();
        if let Some(alpha) = &screen.alpha {
            alpha.set_multiplier(u32::from(opacity) * 0x01010101);
        }
        // With wp_alpha_modifier the compositor retains the original buffer.
        if !screen.pixels.is_empty() {
            let opacity = if screen.alpha.is_some() { 255 } else { opacity };
            let stride = width as i32 * 4;
            let frame_bytes = (stride as usize).saturating_mul(height as usize).max(4);
            let pool = if opacity == 255 {
                // Allocate the final opaque frame in a single-frame pool so any
                // double-buffered fade pool can be released once acknowledged.
                screen
                    .pool
                    .insert(SlotPool::new(frame_bytes, &self.shm).expect("Wallpaper frame pool"))
            } else {
                screen.fade_pool.get_or_insert_with(|| {
                    SlotPool::new(frame_bytes, &self.shm).expect("Wallpaper fade pool")
                })
            };
            let (buffer, data) = pool
                .create_buffer(
                    width as i32,
                    height as i32,
                    stride,
                    wl_shm::Format::Argb8888,
                )
                .expect("Wallpaper frame buffer");
            for (pixel, rgb) in data.as_chunks_mut::<4>().0.iter_mut().zip(&screen.pixels) {
                pixel.copy_from_slice(&packed_pixel(*rgb, opacity));
            }
            buffer
                .attach_to(surface)
                .expect("Wallpaper frame attachment");
            if screen.alpha.is_some() {
                screen.pixels = Vec::new();
            }
        }
        screen.scale.apply(surface, screen.size);
        surface.damage_buffer(0, 0, width as i32, height as i32);
        if screen.pending_frame.is_none() {
            surface.frame(qh, surface.clone());
            screen.pending_frame = Some(opacity == 255);
        }
        screen.started.get_or_insert_with(Instant::now);
        screen.layer.commit();
    }

    fn announce(&mut self) {
        if !self.announced && !self.screens.is_empty() && self.screens.iter().all(|s| s.completed) {
            std::io::stdout()
                .write_all(b"ready\n")
                .expect("Wallpaper presentation acknowledgement");
            self.announced = true;
            // Prepare the opposite appearance after presentation, one output
            // at a time so decodes do not multiply peak memory use.
            let mut queue = Vec::new();
            for (slot, screen) in self.screens.iter().enumerate() {
                let settings = self
                    .output
                    .info(&screen.output)
                    .and_then(|i| i.name)
                    .and_then(|name| self.overrides.get(&name))
                    .unwrap_or(&self.settings);
                let Some(other) = settings.image.as_deref().and_then(bundled_counterpart) else {
                    continue;
                };
                let (w, h) = screen.scale.scale().physical(screen.size);
                let next = Preferences {
                    image: Some(other),
                    ..settings.clone()
                };
                if let Some(cache) = PictureCache::new(&next, w, h, slot)
                    && cache.open(w as usize * h as usize).is_none()
                {
                    queue.push((slot, next, w, h));
                }
            }
            if !queue.is_empty() {
                let _ = std::thread::Builder::new().spawn(move || {
                    for (slot, next, w, h) in queue {
                        let _ = pixels(&next, w, h, slot);
                    }
                    reclaim_heap();
                });
            }
        }
    }

    fn screen(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.screens
            .iter()
            .position(|s| s.layer.wl_surface() == surface)
    }
}

impl CompositorHandler for Wallpaper {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if let Some(index) = self.screen(surface) {
            let screen = &mut self.screens[index];
            screen.dirty |= screen.scale.set_integer(factor.clamp(1, 4));
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        let Some(index) = self.screen(surface) else {
            return;
        };
        let screen = &mut self.screens[index];
        let opaque = screen.pending_frame.take() == Some(true);
        if !screen.dirty {
            if opaque {
                if screen.original.is_some()
                    && let Some(manager) = &self.manager
                {
                    screen.pictures = Some(manager.get_set(screen.position, surface, qh, ()));
                }
                screen.completed = true;
                screen.pixels = Vec::new();
                screen.fade_pool = None;
                if self.screens.iter().all(|s| s.completed) {
                    reclaim_heap();
                }
            } else {
                self.draw(index, qh);
            }
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Wallpaper {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.add(qh, output);
    }
    fn update_output(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        // The name arrives with the output's first description.
        self.add(qh, output);
    }
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.screens.retain(|s| s.output != output);
    }
}

impl ShmHandler for Wallpaper {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl LayerShellHandler for Wallpaper {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.screens.retain(|s| &s.layer != layer);
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let size = configure.new_size;
        let Some(index) = self.screens.iter().position(|s| &s.layer == layer) else {
            return;
        };
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let screen = &mut self.screens[index];
        screen.dirty |= size != screen.size;
        screen.size = size;
    }
}

impl ScaleHandler for Wallpaper {
    fn preferred_scale_changed(&mut self, surface: &wl_surface::WlSurface, scale: u32) {
        if let Some(index) = self.screen(surface) {
            let screen = &mut self.screens[index];
            screen.dirty |= screen.scale.set_preferred(scale);
        }
    }
}

fn load_page(path: &std::path::Path, index: usize, width: u32, height: u32) -> Option<RgbaImage> {
    if u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
        return None;
    }
    let file = desktop_picture(path, index, width, height)?;
    let image = raster::open(file).ok()?.into_rgba8();
    Some(fit_desktop_picture(&image, width, height))
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some(set) = self.pictures.take() {
            set.destroy();
        }
    }
}

impl Dispatch<EnzuiWallpaperManagerV1, ()> for Wallpaper {
    fn event(
        state: &mut Self,
        _: &EnzuiWallpaperManagerV1,
        event: material_protocol::enzui_wallpaper_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let material_protocol::enzui_wallpaper_manager_v1::Event::Position { output, position } =
            event;
        state.positions.insert(output, position);
    }
}

impl Dispatch<EnzuiWallpaperSetV1, ()> for Wallpaper {
    fn event(
        state: &mut Self,
        set: &EnzuiWallpaperSetV1,
        event: PictureEvent,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let Some(screen) = state
            .screens
            .iter_mut()
            .find(|s| s.pictures.as_ref() == Some(set))
        else {
            return;
        };
        let Some(path) = screen.original.as_ref() else {
            return;
        };
        match event {
            PictureEvent::Ready => {
                // The scene owns the full texture now. Keep the layer mapped for stacking.
                if !matches!(
                    screen.scale.scale(),
                    enzimos_shell::surface_scale::Scale::Fractional(_)
                ) {
                    return;
                }
                let mut pool = SlotPool::new(4, &state.shm).expect("Wallpaper layer");
                let (buffer, data) = pool
                    .create_buffer(1, 1, 4, wl_shm::Format::Argb8888)
                    .expect("Wallpaper placeholder");
                data.fill(0);
                let surface = screen.layer.wl_surface();
                buffer.attach_to(surface).expect("Wallpaper attachment");
                surface.damage_buffer(0, 0, 1, 1);
                surface.commit();
                screen.pool = None;
            }
            PictureEvent::Need { index } => {
                let (w, h) = screen.scale.scale().physical(screen.size);
                let Some(image) = load_page(path, index as usize, w, h) else {
                    return;
                };
                let Ok(mut pool) = SlotPool::new(image.len(), &state.shm) else {
                    return;
                };
                let Ok((buffer, data)) =
                    pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Xrgb8888)
                else {
                    return;
                };
                for (out, p) in data.as_chunks_mut::<4>().0.iter_mut().zip(image.pixels()) {
                    *out = [p[2], p[1], p[0], 255];
                }
                let surface = state.compositor.create_surface(qh);
                buffer
                    .attach_to(&surface)
                    .expect("Desktop picture attachment");
                surface.damage_buffer(0, 0, w as i32, h as i32);
                surface.commit();
                set.supply(index, &surface);
                surface.destroy();
                drop(image);
                reclaim_heap();
            }
        }
    }
}

delegate_surface_scale!(Wallpaper);
delegate_compositor!(Wallpaper);
delegate_output!(Wallpaper);
delegate_shm!(Wallpaper);
delegate_layer!(Wallpaper);
delegate_registry!(Wallpaper);

impl ProvidesRegistryState for Wallpaper {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

impl Dispatch<wl_region::WlRegion, ()> for Wallpaper {
    fn event(
        _: &mut Self,
        _: &wl_region::WlRegion,
        _: wl_region::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(Wallpaper: ignore WpAlphaModifierV1);
wayland_client::delegate_noop!(Wallpaper: ignore WpAlphaModifierSurfaceV1);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let settings = Preferences::parse(&mut args)?;
    let mut overrides = std::collections::HashMap::new();
    while let Some(name) = args.next() {
        let preference = Preferences::parse(&mut args)?;
        if overrides.len() >= 32 || overrides.insert(name, preference).is_some() {
            return Err(tr("shell-invalid-wallpaper-arguments").into());
        }
    }
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init(&connection)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let mut state = Wallpaper {
        registry: RegistryState::new(&globals),
        output: OutputState::new(&globals, &qh),
        compositor,
        scale_protocols: ScaleProtocols::bind(&globals, &qh),
        layer_shell,
        positions: Default::default(),
        manager: globals
            .bind::<EnzuiWallpaperManagerV1, _, _>(&qh, 1..=1, ())
            .ok(),
        alpha_manager: globals.bind::<WpAlphaModifierV1, _, _>(&qh, 1..=1, ()).ok(),
        shm,
        settings,
        overrides,
        screens: Vec::new(),
        announced: false,
    };
    loop {
        queue.blocking_dispatch(&mut state)?;
        for index in 0..state.screens.len() {
            let screen = &state.screens[index];
            if screen.dirty && screen.size != (0, 0) {
                state.render(index, &qh);
            }
        }
        state.announce();
        if state.announced && state.settings.held {
            state.reveal(&mut queue, &qh)?;
        }
    }
}
