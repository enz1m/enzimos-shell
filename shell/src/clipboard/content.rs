use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use iced::widget::image::Handle;
use raster::{ImageDecoder, ImageFormat, ImageReader, Limits};
use sha2::{Digest, Sha256};
use std::{io::Cursor, sync::Arc};

pub const MAX_TRANSFER: usize = 16 * 1024 * 1024;
/// Two 4K screens side by side.
const MAX_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAX_TEXT: usize = 1024 * 1024;
pub const MAX_URI_LIST: usize = 256 * 1024;
/// Most copied paths whose kind is looked up; larger selections count the rest as files.
const MAX_INSPECTED: usize = 64;
pub const SELF_MIME: &str = "application/x-enzui-clipboard-restore";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mime {
    Text,
    Png,
    Files,
}
impl Mime {
    pub fn names(self) -> &'static [&'static str] {
        match self {
            Self::Text => &["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"],
            Self::Png => &["image/png"],
            Self::Files => &["text/uri-list"],
        }
    }
    pub fn limit(self) -> usize {
        match self {
            Self::Text => MAX_TEXT,
            Self::Png => MAX_TRANSFER,
            Self::Files => MAX_URI_LIST,
        }
    }
}
/// What a history entry shows beside its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// Text that is a single web address.
    Link,
    Image,
    /// Copied local files: the first one's name and whether it is a folder,
    /// with the selection's size and how many of it are folders.
    Files {
        name: String,
        folder: bool,
        count: usize,
        folders: usize,
    },
}
#[derive(Clone)]
pub struct Content {
    pub mime: Mime,
    pub kind: Kind,
    pub bytes: Arc<[u8]>,
    pub preview: String,
    pub image: Option<Handle>,
    pub image_bytes: usize,
    pub digest: [u8; 32],
}
impl Content {
    pub fn decode(mime: Mime, bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > mime.limit() {
            return Err(tr("shell-clipboard-content-exceeds-its-limit").into());
        }
        let (kind, preview, image, image_bytes) = match mime {
            Mime::Text => {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| tr("shell-clipboard-text-is-not-utf-8"))?;
                let kind = if is_link(text) {
                    Kind::Link
                } else {
                    Kind::Text
                };
                (kind, plain(text), None, 0)
            }
            Mime::Files => {
                let paths = file_paths(&bytes)?;
                let mut folders = 0;
                let mut first = None;
                for (index, path) in paths.iter().enumerate().take(MAX_INSPECTED) {
                    let folder = std::fs::metadata(path).is_ok_and(|m| m.is_dir());
                    folders += usize::from(folder);
                    if index == 0 {
                        let name = path.file_name().map_or_else(
                            || path.to_string_lossy(),
                            std::ffi::OsStr::to_string_lossy,
                        );
                        first = Some((plain(&name), folder));
                    }
                }
                let (name, folder) = first.unwrap_or_default();
                let count = paths.len();
                let preview = match (count, folders) {
                    (1, _) => name.clone(),
                    (_, 0) => enzimos_shell::i18n::count("shell-clipboard-files", count),
                    (_, f) if f == count => {
                        enzimos_shell::i18n::count("shell-clipboard-folders", count)
                    }
                    _ => enzimos_shell::i18n::count("shell-clipboard-items", count),
                };
                let kind = Kind::Files {
                    name,
                    folder,
                    count,
                    folders,
                };
                (kind, preview, None, 0)
            }
            Mime::Png => {
                let mut reader = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png);
                let mut limits = Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(8192);
                limits.max_alloc = Some(8 * MAX_PIXELS);
                reader.limits(limits);
                let decoder = reader
                    .into_decoder()
                    .map_err(|_| tr("shell-invalid-clipboard-image"))?;
                let (w, h) = decoder.dimensions();
                if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
                    return Err(tr("shell-clipboard-image-dimensions-exceed-their-limit").into());
                }
                let decoded = raster::DynamicImage::from_decoder(decoder)
                    .map_err(|_| tr("shell-invalid-clipboard-image"))?;
                let thumb = decoded.thumbnail(256, 256).into_rgba8();
                let (width, height) = thumb.dimensions();
                let pixels = thumb.into_raw();
                let length = pixels.len();
                (
                    Kind::Image,
                    tr!("shell-image", "arg0" => format!("{:}", w), "arg1" => format!("{:}", h)),
                    Some(Handle::from_rgba(width, height, pixels)),
                    length,
                )
            }
        };
        // Fluent isolates numeric arguments; plugin text admits no bidi controls.
        let preview = preview
            .chars()
            .filter(|c| !matches!(*c as u32, 0x2066..=0x2069))
            .collect();
        let mut digest = Sha256::new();
        digest.update([match mime {
            Mime::Text => 0,
            Mime::Png => 1,
            Mime::Files => 2,
        }]);
        digest.update(&bytes);
        Ok(Self {
            digest: digest.finalize().into(),
            mime,
            kind,
            bytes: bytes.into(),
            preview,
            image,
            image_bytes,
        })
    }
    /// The copied local files; none for text and pictures.
    pub fn paths(&self) -> Vec<std::path::PathBuf> {
        match self.mime {
            Mime::Files => file_paths(&self.bytes).unwrap_or_default(),
            _ => Vec::new(),
        }
    }
    /// The copied picture, at most `side` pixels a side.
    pub fn picture(&self, side: u32) -> Option<Handle> {
        if !matches!(self.mime, Mime::Png) {
            return None;
        }
        let picture = raster::load_from_memory_with_format(&self.bytes, ImageFormat::Png).ok()?;
        let picture = if picture.width().max(picture.height()) > side {
            picture.thumbnail(side, side)
        } else {
            picture
        }
        .into_rgba8();
        let (width, height) = picture.dimensions();
        Some(Handle::from_rgba(width, height, picture.into_raw()))
    }
    pub fn size(&self) -> usize {
        self.bytes.len() + self.image_bytes
    }
}
/// The text with whitespace as spaces and without controls or bidi overrides, at most 240
/// characters.
fn plain(text: &str) -> String {
    text.chars()
        .filter_map(|c| {
            if c.is_whitespace() {
                Some(' ')
            } else if c.is_control()
                || matches!(c as u32, 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff)
            {
                None
            } else {
                Some(c)
            }
        })
        .take(240)
        .collect()
}
fn is_link(text: &str) -> bool {
    let text = text.trim();
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        !rest.is_empty() && !text.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}
/// The local paths of a `text/uri-list`; any other kind of address refuses the list.
fn file_paths(bytes: &[u8]) -> Result<Vec<std::path::PathBuf>, String> {
    use std::os::unix::ffi::OsStringExt;
    let refused = || tr("shell-clipboard-files-are-not-local");
    let text = std::str::from_utf8(bytes).map_err(|_| refused())?;
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let rest = line.strip_prefix("file://").ok_or_else(refused)?;
        let path = rest.strip_prefix("localhost").unwrap_or(rest);
        if !path.starts_with('/') {
            return Err(refused().into());
        }
        let mut decoded = Vec::with_capacity(path.len());
        let mut raw = path.bytes();
        while let Some(byte) = raw.next() {
            if byte == b'%' {
                let digits = [raw.next(), raw.next()];
                let value = match digits {
                    [Some(high), Some(low)] => std::str::from_utf8(&[high, low])
                        .ok()
                        .and_then(|hex| u8::from_str_radix(hex, 16).ok()),
                    _ => None,
                };
                decoded.push(value.ok_or_else(refused)?);
            } else {
                decoded.push(byte);
            }
        }
        if decoded.contains(&0) {
            return Err(refused().into());
        }
        paths.push(std::path::PathBuf::from(std::ffi::OsString::from_vec(
            decoded,
        )));
    }
    if paths.is_empty() {
        return Err(refused().into());
    }
    Ok(paths)
}
pub fn choose(mimes: &[String]) -> Option<(Mime, String)> {
    if mimes.iter().any(|m| {
        let lower = m.to_ascii_lowercase();
        m == SELF_MIME
            || lower.contains("password")
            || lower.contains("sensitive")
            || lower.contains("secret")
    }) {
        return None;
    }
    let offered = |name: &str| mimes.iter().any(|m| m == name);
    // Browsers can offer a copied web address as a URI list beside its text; a file
    // manager marks a file selection with its own type or offers no text.
    let files = offered("text/uri-list")
        && (offered("x-special/gnome-copied-files")
            || offered("application/x-kde4-urilist")
            || !Mime::Text.names().iter().any(|name| offered(name)));
    for mime in [Mime::Png, Mime::Files, Mime::Text] {
        if mime == Mime::Files && !files {
            continue;
        }
        for name in mime.names() {
            if mimes.iter().any(|m| m == name) {
                return Some((mime, (*name).into()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_behaviour() {
        // Negotiation prefers png and refuses sensitive or self offers.
        {
            let list = |s: &[&str]| s.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
            assert_eq!(
                choose(&list(&["text/plain", "image/png"])).unwrap().0,
                Mime::Png
            );
            assert_eq!(
                choose(&list(&["text/plain", "text/plain;charset=utf-8"]))
                    .unwrap()
                    .1,
                "text/plain;charset=utf-8"
            );
            for excluded in [
                SELF_MIME,
                "x-kde-passwordManagerHint",
                "application/x-sensitive",
            ] {
                assert!(choose(&list(&["text/plain", excluded])).is_none());
            }
            assert!(choose(&list(&["image/svg+xml"])).is_none());
            // A file manager's selection is files; a browser's address beside its text stays text.
            assert_eq!(
                choose(&list(&["x-special/gnome-copied-files", "text/uri-list"]))
                    .unwrap()
                    .0,
                Mime::Files
            );
            assert_eq!(
                choose(&list(&[
                    "text/uri-list",
                    "text/plain",
                    "x-special/gnome-copied-files"
                ]))
                .unwrap()
                .0,
                Mime::Files
            );
            assert_eq!(
                choose(&list(&["text/uri-list", "text/plain"])).unwrap().0,
                Mime::Text
            );
            assert!(
                choose(&list(&[
                    "text/uri-list",
                    "x-special/gnome-copied-files",
                    "x-kde-passwordManagerHint"
                ]))
                .is_none()
            );
        }
        // Text kinds: a lone web address is a link.
        {
            let kind = |text: &str| Content::decode(Mime::Text, text.into()).unwrap().kind;
            assert_eq!(kind(" https://example.org/a?b=c\n"), Kind::Link);
            assert_eq!(kind("see https://example.org"), Kind::Text);
            assert_eq!(kind("https://"), Kind::Text);
            assert_eq!(kind("ftp://example.org"), Kind::Text);
        }
        // Files show their name or count, never the path.
        {
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("Project files");
            std::fs::create_dir(&folder).unwrap();
            let uri = |name: &str| {
                format!(
                    "file://{}/{}",
                    root.path().display(),
                    name.replace(' ', "%20")
                )
            };
            let single = Content::decode(
                Mime::Files,
                format!("{}\r\n", uri("Quarterly report.pdf")).into(),
            )
            .unwrap();
            assert_eq!(single.preview, "Quarterly report.pdf");
            assert_eq!(
                single.kind,
                Kind::Files {
                    name: "Quarterly report.pdf".into(),
                    folder: false,
                    count: 1,
                    folders: 0
                }
            );
            let directory = Content::decode(Mime::Files, uri("Project files").into()).unwrap();
            assert!(matches!(directory.kind, Kind::Files { folder: true, .. }));
            let many = Content::decode(
                Mime::Files,
                format!(
                    "# comment\n{}\n{}\n{}\n",
                    uri("a.ogg"),
                    uri("b.mp4"),
                    uri("c.png")
                )
                .into(),
            )
            .unwrap();
            assert_eq!(many.preview, "3 files");
            let mixed = Content::decode(
                Mime::Files,
                format!("{}\n{}", uri("Project files"), uri("a.ogg")).into(),
            )
            .unwrap();
            assert_eq!(mixed.preview, "2 items");
            let local =
                Content::decode(Mime::Files, b"file://localhost/tmp/x%41.txt".to_vec()).unwrap();
            assert_eq!(local.preview, "xA.txt");
            for refused in [
                &b"https://example.org/a.pdf"[..],
                b"file://host.example/a.pdf",
                b"file:///a%00b",
                b"file:///a%zz",
                b"# only a comment\n",
            ] {
                assert!(Content::decode(Mime::Files, refused.to_vec()).is_err());
            }
        }
        // Previews are bounded but restoration preserves exact text bytes.
        {
            let bytes = "fixture\n\t\u{202e}text".as_bytes().to_vec();
            let content = Content::decode(Mime::Text, bytes.clone()).unwrap();
            assert_eq!(content.preview, "fixture  text");
            assert_eq!(&*content.bytes, bytes);
            assert!(Content::decode(Mime::Text, vec![0xff]).is_err());
            assert!(Content::decode(Mime::Text, vec![b'a'; MAX_TEXT + 1]).is_err());
            assert_eq!(
                Content::decode(Mime::Text, vec![b'a'; 1000])
                    .unwrap()
                    .preview
                    .len(),
                240
            );
        }
        // Image decode is bounded and uses raw thumbnail handles.
        {
            let image = raster::RgbaImage::from_pixel(600, 100, raster::Rgba([30, 90, 160, 255]));
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, ImageFormat::Png).unwrap();
            let content = Content::decode(Mime::Png, bytes.into_inner()).unwrap();
            assert_eq!(content.preview, "Image 600 × 100");
            assert!(content.image.is_some());
            assert!(content.image_bytes <= 256 * 256 * 4);
            assert!(Content::decode(Mime::Png, b"not png".to_vec()).is_err());
            assert!(Content::decode(Mime::Png, vec![0; MAX_TRANSFER + 1]).is_err());
        }
    }
}
