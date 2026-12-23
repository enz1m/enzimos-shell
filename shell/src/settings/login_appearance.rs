//! Publish and read bounded public login screen appearance via `dev.enzim.System1`.

use super::{Settings, Store};
use crate::desktop_preferences::{BUNDLED_PICTURES, Wallpaper, WallpaperKind};
use crate::session_preferences::{ClockSize, LockClock, LockLayout, LockMaterial};
use base64::Engine as _;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use zbus::{Connection, Proxy, zvariant::Fd};

/// Protected system directory holding per-UID public login appearance documents.
pub const PUBLIC_DIRECTORY: &str = "/var/lib/enzimos-login-appearance";

const SYSTEM1_NAME: &str = "dev.enzim.System1";
const SYSTEM1_PATH: &str = "/dev/enzim/System1";
/// The largest screen on which a personal picture stays sharp.
const SCREEN: (u32, u32) = (3840, 2400);
/// Room for a picture of another shape that fills such a screen.
const MAX_WIDTH: u32 = 4320;
const MAX_HEIGHT: u32 = 2880;
const MAX_PNG_BYTES: usize = 24 * 1024 * 1024;
const MAX_PUBLIC_JSON_BYTES: u64 = 33 * 1024 * 1024;
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LAST_RETRY: Duration = Duration::from_secs(640);

/// Public background choice read by the greeter without touching user homes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishedBackground {
    Default,
    Color(String),
    Scene(String),
    /// The name of a picture installed with the desktop.
    Bundled(String),
    Image(Vec<u8>),
}

/// Validated public login appearance for one local account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedLoginAppearance {
    pub clock: LockClock,
    pub clock_24h: bool,
    pub reduced_motion: bool,
    /// The desktop's light mode; absent from documents that predate it.
    pub light: Option<bool>,
    pub background: PublishedBackground,
}

fn selected_wallpaper(settings: &Settings) -> Wallpaper {
    let mut selected = settings.wallpaper.clone();
    if let Some(path) = &settings.session.lock_clock.background {
        selected.kind = WallpaperKind::Image;
        selected.image = Some(path.clone());
        if selected.resolved().kind == WallpaperKind::Image {
            return selected;
        }
        selected = settings.wallpaper.clone();
    }
    selected.resolved().themed(settings.light)
}

fn encode_rgb_png(image: &raster::RgbImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let encoder = raster::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        raster::codecs::png::CompressionType::Fast,
        raster::codecs::png::FilterType::Adaptive,
    );
    raster::ImageEncoder::write_image(
        encoder,
        image.as_raw(),
        image.width(),
        image.height(),
        raster::ExtendedColorType::Rgb8,
    )
    .map_err(|error| error.to_string())?;
    Ok(out)
}

/// The size at which a picture still fills [`SCREEN`], within the public limits.
fn public_size(width: u32, height: u32) -> (u32, u32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let scale = (f64::from(SCREEN.0) / w)
        .max(f64::from(SCREEN.1) / h)
        .min(f64::from(MAX_WIDTH) / w)
        .min(f64::from(MAX_HEIGHT) / h);
    if scale >= 1.0 {
        return (width, height);
    }
    (
        ((w * scale).round() as u32).clamp(1, MAX_WIDTH),
        ((h * scale).round() as u32).clamp(1, MAX_HEIGHT),
    )
}

fn encode_bounded_image(mut image: raster::RgbaImage, max_bytes: usize) -> Result<Vec<u8>, String> {
    let (w, h) = public_size(image.width(), image.height());
    if (w, h) != image.dimensions() {
        image = raster::imageops::resize(&image, w, h, raster::imageops::FilterType::Triangle);
    }
    let base_rgb = raster::DynamicImage::ImageRgba8(image).to_rgb8();
    let out = encode_rgb_png(&base_rgb)?;
    if out.len() <= max_bytes {
        return Ok(out);
    }
    for factor in [0.9_f64, 0.8, 0.65, 0.5, 0.4, 0.3, 0.25, 0.18, 0.12] {
        let w = ((f64::from(base_rgb.width()) * factor).round() as u32).max(1);
        let h = ((f64::from(base_rgb.height()) * factor).round() as u32).max(1);
        let scaled =
            raster::imageops::resize(&base_rgb, w, h, raster::imageops::FilterType::Triangle);
        let candidate = encode_rgb_png(&scaled)?;
        if candidate.len() <= max_bytes {
            return Ok(candidate);
        }
    }
    Err("Login wallpaper exceeds maximum public PNG size".into())
}

fn encode_bounded_png(path: &Path) -> Result<Vec<u8>, String> {
    let image = crate::profile_image::decode(path)?;
    encode_bounded_image(image, MAX_PNG_BYTES)
}

fn valid_hex_color(color: &str) -> bool {
    color.len() == 7
        && color.as_bytes()[0] == b'#'
        && color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

fn valid_bundled_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The name of a picture in the desktop's own folder, which every account can read.
fn bundled_name(path: &Path, root: &Path) -> Option<String> {
    let folder = root.join(BUNDLED_PICTURES).canonicalize().ok()?;
    let name = path.file_name()?.to_str()?.strip_suffix(".webp")?;
    (path.parent()?.canonicalize().ok()? == folder && valid_bundled_name(name))
        .then(|| name.to_owned())
}

fn valid_scene_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn material_wire(material: LockMaterial) -> &'static str {
    match material {
        LockMaterial::Glass => "glass",
        LockMaterial::FrostedGlass => "frosted_glass",
        LockMaterial::Simple => "simple",
    }
}

fn layout_wire(layout: LockLayout) -> &'static str {
    match layout {
        LockLayout::Centered => "centered",
        LockLayout::Split => "split",
        LockLayout::Stacked => "stacked",
        LockLayout::Corner => "corner",
    }
}

fn size_wire(size: ClockSize) -> &'static str {
    match size {
        ClockSize::Small => "small",
        ClockSize::Medium => "medium",
        ClockSize::Large => "large",
    }
}

fn valid_font(font: &str) -> bool {
    !font.is_empty()
        && font.len() <= 128
        && !font
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

fn build_request(settings: &Settings) -> (Value, Vec<u8>) {
    let clock = &settings.session.lock_clock;
    let default_clock = LockClock::default();
    // The service refuses such a name, which would leave the previous picture public.
    let font = Some(clock.font_family())
        .filter(|font| valid_font(font))
        .unwrap_or_else(|| default_clock.font_family());
    let resolved = selected_wallpaper(settings);

    let (background, png_bytes) = match resolved.kind {
        WallpaperKind::Image => {
            let bundled = resolved.image.as_deref().and_then(|path| {
                let root = std::env::var_os("ENZUI_DESKTOP_ROOT")?;
                bundled_name(Path::new(path), Path::new(&root))
            });
            if let Some(name) = bundled {
                (json!({"kind": "bundled", "name": name}), Vec::new())
            } else if let Some(path) = resolved.image.as_deref() {
                match encode_bounded_png(Path::new(path)) {
                    Ok(bytes) => (json!({"kind": "image"}), bytes),
                    Err(error) => {
                        eprintln!("Unable to encode login wallpaper for publication: {error}");
                        (json!({"kind": "default"}), Vec::new())
                    }
                }
            } else {
                (json!({"kind": "default"}), Vec::new())
            }
        }
        WallpaperKind::Color if valid_hex_color(&resolved.color) => (
            json!({"kind": "color", "color": resolved.color}),
            Vec::new(),
        ),
        WallpaperKind::Live => match resolved.scene.as_deref().filter(|id| valid_scene_id(id)) {
            Some(id) => (json!({"kind": "scene", "id": id}), Vec::new()),
            None => (json!({"kind": "default"}), Vec::new()),
        },
        _ => (json!({"kind": "default"}), Vec::new()),
    };

    let body = json!({
        "schema": 1,
        "appearance": {
            "show_time": clock.show_time,
            "show_date": clock.show_date,
            "clock_24h": settings.session.clock_24h,
            "reduced_motion": !settings.compositor.animations,
            "light": settings.light,
            "material": material_wire(clock.material()),
            "layout": layout_wire(clock.layout),
            "size": size_wire(clock.size),
            "font": font,
            "weight": clock.weight,
            "hide_wallpaper_clock": clock.hide_wallpaper_clock,
            "hide_wallpaper_date": clock.hide_wallpaper_date,
            "background": background,
        }
    });
    (body, png_bytes)
}

#[allow(
    unsafe_code,
    reason = "Create and seal an anonymous memfd for System1 LoginAppearance."
)]
fn sealed_memfd(bytes: &[u8]) -> Result<File, String> {
    // SAFETY: memfd_create takes a static NUL-terminated name and valid flags.
    let raw = unsafe {
        libc::memfd_create(
            c"enzimos-login-appearance".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if raw < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: raw is a fresh owned file descriptor from memfd_create.
    let mut file = unsafe { File::from_raw_fd(raw) };
    if !bytes.is_empty() {
        file.write_all(bytes).map_err(|error| error.to_string())?;
    }
    // SAFETY: fchmod operates only on our owned anonymous memfd.
    if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
    // SAFETY: fcntl F_ADD_SEALS takes integer flags on our owned memfd.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(file)
}

async fn call_system1<B>(method: &str, body: &B, limit: Duration) -> Result<Value, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    tokio::time::timeout(limit, async {
        let connection = Connection::system().await?;
        let proxy = Proxy::new(&connection, SYSTEM1_NAME, SYSTEM1_PATH, SYSTEM1_NAME).await?;
        proxy.call::<_, _, String>(method, body).await
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
    .and_then(|reply| serde_json::from_str(&reply).map_err(|error| error.to_string()))
}

async fn sharing(action: &str) -> Result<bool, String> {
    let body = json!({"schema": 1, "action": action}).to_string();
    let reply = call_system1("LoginSharing", &body.as_str(), Duration::from_secs(10)).await?;
    reply["shared"]
        .as_bool()
        .ok_or_else(|| "The login sharing reply is invalid".into())
}

/// Whether the system service shares this account's appearance with the login screen.
pub async fn login_sharing() -> Result<bool, String> {
    sharing("status").await
}

/// Changes that choice and returns the stored one. Only the Settings switch may turn it on.
pub async fn set_login_sharing(shared: bool) -> Result<bool, String> {
    sharing(if shared { "on" } else { "off" }).await
}

/// Repeats an opt-out until the service confirms it.
pub async fn stop_login_sharing() -> Result<bool, String> {
    let mut delay = FIRST_RETRY;
    loop {
        let result = set_login_sharing(false).await;
        if result.is_ok() || delay > LAST_RETRY {
            return result;
        }
        tokio::time::sleep(delay).await;
        delay *= 2;
    }
}

/// Publishes the current login appearance and wallpaper copy, if this account shares them.
/// A failure would leave the previous picture public, so it is retried with the settings of
/// that moment until a newer call takes over.
pub async fn publish_login_appearance(store: Store) -> Result<(), String> {
    static NEWEST: AtomicU64 = AtomicU64::new(0);
    static PUBLICATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let number = NEWEST.fetch_add(1, Ordering::Relaxed) + 1;
    let mut delay = FIRST_RETRY;
    loop {
        let result = {
            let _publication = PUBLICATION.lock().await;
            if NEWEST.load(Ordering::Relaxed) != number {
                return Ok(());
            }
            publish_once(store.clone()).await
        };
        if result.is_ok() || delay > LAST_RETRY {
            return result;
        }
        tokio::time::sleep(delay).await;
        delay *= 2;
    }
}

async fn publish_once(store: Store) -> Result<(), String> {
    if !login_sharing().await? {
        return Ok(());
    }
    let (body, file) = tokio::task::spawn_blocking(move || {
        let (body, png_bytes) = build_request(&store.load()?);
        Ok::<_, String>((body.to_string(), sealed_memfd(&png_bytes)?))
    })
    .await
    .map_err(|error| error.to_string())??;
    let request = (body.as_str(), Fd::from(&file));
    call_system1("LoginAppearance", &request, Duration::from_secs(60)).await?;
    Ok(())
}

/// Reads and validates one user's published public login appearance document.
pub fn read_published(uid: u32, account: &str) -> Option<PublishedLoginAppearance> {
    read_published_in(Path::new(PUBLIC_DIRECTORY), uid, account, true)
}

fn read_published_in(
    directory: &Path,
    uid: u32,
    account: &str,
    require_root: bool,
) -> Option<PublishedLoginAppearance> {
    if uid < 1000 || account.is_empty() {
        return None;
    }
    let path = directory.join(format!("{uid}.json"));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || (require_root && meta.uid() != 0)
        || (meta.mode() & 0o022 != 0)
        || meta.len() > MAX_PUBLIC_JSON_BYTES
    {
        return None;
    }
    let mut raw = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_PUBLIC_JSON_BYTES + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() as u64 > MAX_PUBLIC_JSON_BYTES {
        return None;
    }
    let doc: Value = serde_json::from_slice(&raw).ok()?;
    if doc["schema"].as_u64() != Some(1)
        || doc["uid"].as_u64() != Some(u64::from(uid))
        || doc["account"].as_str() != Some(account)
    {
        return None;
    }
    let app = doc.get("appearance")?;
    let material = match app["material"].as_str()? {
        "glass" => LockMaterial::Glass,
        "frosted_glass" => LockMaterial::FrostedGlass,
        "simple" => LockMaterial::Simple,
        _ => return None,
    };
    let layout = match app["layout"].as_str()? {
        "centered" => LockLayout::Centered,
        "split" => LockLayout::Split,
        "stacked" => LockLayout::Stacked,
        "corner" => LockLayout::Corner,
        _ => return None,
    };
    let size = match app["size"].as_str()? {
        "small" => ClockSize::Small,
        "medium" => ClockSize::Medium,
        "large" => ClockSize::Large,
        _ => return None,
    };
    let font = app["font"].as_str()?.to_owned();
    if !valid_font(&font) {
        return None;
    }
    let weight = u16::try_from(app["weight"].as_u64()?).ok()?;
    if !(100..=900).contains(&weight) {
        return None;
    }
    let bg = app.get("background")?;
    let background = match bg["kind"].as_str()? {
        "default" => PublishedBackground::Default,
        "color" => {
            let color = bg["color"].as_str()?;
            if !valid_hex_color(color) {
                return None;
            }
            PublishedBackground::Color(color.to_owned())
        }
        "scene" => {
            let id = bg["id"].as_str()?;
            if !valid_scene_id(id) {
                return None;
            }
            PublishedBackground::Scene(id.to_owned())
        }
        "bundled" => {
            let name = bg["name"].as_str()?;
            if !valid_bundled_name(name) {
                return None;
            }
            PublishedBackground::Bundled(name.to_owned())
        }
        "image" => {
            let encoded = doc["image_png_base64"].as_str()?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()?;
            if bytes.len() > MAX_PNG_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return None;
            }
            PublishedBackground::Image(bytes)
        }
        _ => return None,
    };
    let clock = LockClock {
        show_time: app["show_time"].as_bool()?,
        show_date: app["show_date"].as_bool()?,
        style: material.style(),
        size,
        material: Some(material),
        layout,
        font: Some(font),
        weight,
        background: None,
        hide_wallpaper_clock: app["hide_wallpaper_clock"].as_bool()?,
        hide_wallpaper_date: app["hide_wallpaper_date"].as_bool()?,
        show_media: false,
    };
    Some(PublishedLoginAppearance {
        clock,
        clock_24h: app["clock_24h"].as_bool()?,
        reduced_motion: app["reduced_motion"].as_bool()?,
        light: app["light"].as_bool(),
        background,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn published_document_round_trips_and_rejects_a_mismatched_account() {
        let dir = tempfile::tempdir().unwrap();
        let png = b"\x89PNG\r\n\x1a\nfake-png";
        let doc = json!({
            "schema": 1,
            "uid": 1000,
            "account": "alice",
            "appearance": {
                "show_time": true,
                "show_date": false,
                "clock_24h": true,
                "reduced_motion": false,
                "light": true,
                "material": "frosted_glass",
                "layout": "split",
                "size": "large",
                "font": "Nunito",
                "weight": 700,
                "hide_wallpaper_clock": true,
                "hide_wallpaper_date": false,
                "background": {"kind": "image"}
            },
            "image_png_base64": base64::engine::general_purpose::STANDARD.encode(png)
        });
        let path = dir.path().join("1000.json");
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let parsed = read_published_in(dir.path(), 1000, "alice", false).unwrap();
        assert_eq!(parsed.background, PublishedBackground::Image(png.to_vec()));
        assert_eq!(parsed.clock.layout, LockLayout::Split);
        assert_eq!(parsed.clock.material(), LockMaterial::FrostedGlass);
        assert!(!parsed.clock.show_date);
        assert_eq!(parsed.light, Some(true));

        assert!(read_published_in(dir.path(), 1000, "bob", false).is_none());
        assert!(read_published_in(dir.path(), 1001, "alice", false).is_none());
    }

    #[test]
    fn personal_pictures_fill_a_large_screen_within_the_public_limits() {
        for (from, to) in [
            ((7680, 4320), (4267, 2400)),
            ((6000, 4000), (3840, 2560)),
            ((1080, 8000), (389, 2880)),
            ((1920, 1080), (1920, 1080)),
        ] {
            assert_eq!(public_size(from.0, from.1), to);
        }
    }

    #[test]
    fn only_pictures_in_the_desktop_folder_are_shared_by_name() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join(BUNDLED_PICTURES);
        std::fs::create_dir_all(&folder).unwrap();
        let name = bundled_name(&folder.join("enzimos-veil.webp"), root.path());
        assert_eq!(name.as_deref(), Some("enzimos-veil"));
        for other in [
            "aspects/enzimos-veil.webp",
            "../enzimos-veil.webp",
            "My.webp",
        ] {
            std::fs::create_dir_all(folder.join(other).parent().unwrap()).unwrap();
            assert_eq!(bundled_name(&folder.join(other), root.path()), None);
        }
        assert!(!valid_bundled_name("../enzimos-veil"));
    }
}
