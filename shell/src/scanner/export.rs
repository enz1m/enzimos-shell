use super::{Page, read};
use std::io::{Seek, Write};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Png,
    Jpeg,
}
impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Pdf => "application/pdf",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }
}
fn jpeg(page: &Page) -> std::io::Result<(Vec<u8>, u32, u32)> {
    let image = read(&page.path).map_err(std::io::Error::other)?.into_rgb8();
    let mut bytes = Vec::new();
    raster::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 92)
        .encode_image(&image)
        .map_err(std::io::Error::other)?;
    Ok((bytes, image.width(), image.height()))
}
// Stream one JPEG at a time. Physical dimensions come from the acquisition DPI.
fn pdf(out: &mut std::fs::File, pages: &[Page]) -> std::io::Result<()> {
    let mut offsets = Vec::new();
    fn object(out: &mut std::fs::File, offsets: &mut Vec<u64>) -> std::io::Result<()> {
        offsets.push(out.stream_position()?);
        writeln!(out, "{} 0 obj", offsets.len())
    }
    writeln!(out, "%PDF-1.4")?;
    object(out, &mut offsets)?;
    writeln!(out, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
    object(out, &mut offsets)?;
    write!(out, "<< /Type /Pages /Count {} /Kids [", pages.len())?;
    for i in 0..pages.len() {
        write!(out, "{} 0 R ", 3 + 3 * i)?;
    }
    writeln!(out, "] >>\nendobj")?;
    for page in pages {
        let (data, w, h) = jpeg(page)?;
        let factor = 72. / f64::from(page.dpi.max(1));
        let (width, height) = (f64::from(w) * factor, f64::from(h) * factor);
        let id = offsets.len() + 1;
        object(out, &mut offsets)?;
        writeln!(
            out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width:.3} {height:.3}] /Resources << /XObject << /Scan {} 0 R >> >> /Contents {} 0 R >>\nendobj",
            id + 1,
            id + 2
        )?;
        object(out, &mut offsets)?;
        writeln!(
            out,
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream",
            data.len()
        )?;
        out.write_all(&data)?;
        writeln!(out, "\nendstream\nendobj")?;
        object(out, &mut offsets)?;
        let draw = format!("q {width:.3} 0 0 {height:.3} 0 0 cm /Scan Do Q\n");
        writeln!(
            out,
            "<< /Length {} >>\nstream\n{draw}endstream\nendobj",
            draw.len()
        )?;
    }
    let pos = out.stream_position()?;
    let size = offsets.len() + 1;
    writeln!(out, "xref\n0 {size}\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ")?;
    }
    writeln!(
        out,
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{pos}\n%%EOF"
    )
}
pub fn save(pages: &[Page], format: Format) -> Result<Vec<PathBuf>, String> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("No home directory")?);
    let pictures = std::process::Command::new("xdg-user-dir")
        .arg("PICTURES")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .filter(|p| p.is_absolute() && p != &home)
        .unwrap_or_else(|| home.join("Pictures"));
    save_in(pages, format, &pictures.join("Scans"))
        .map_err(|_| "Could not save the scan. Check free space and folder permissions.".into())
}
fn save_in(pages: &[Page], format: Format, dir: &std::path::Path) -> std::io::Result<Vec<PathBuf>> {
    if pages.is_empty() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    std::fs::create_dir_all(dir)?;
    let mut pending = Vec::new();
    let stamp = chrono::Local::now()
        .format("%Y-%m-%d %H-%M-%S-%3f")
        .to_string();
    for (i, page) in pages.iter().enumerate() {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        match format {
            Format::Pdf => pdf(file.as_file_mut(), pages)?,
            Format::Jpeg => file.write_all(&jpeg(page)?.0)?,
            Format::Png => {
                std::io::copy(&mut std::fs::File::open(&page.path)?, &mut file)?;
            }
        }
        file.as_file().sync_all()?;
        let suffix = if format != Format::Pdf && pages.len() > 1 {
            format!(" - {:02}", i + 1)
        } else {
            String::new()
        };
        let path = dir.join(format!("Scan {stamp}{suffix}.{}", format.extension()));
        pending.push((file, path));
        if format == Format::Pdf {
            break;
        }
    }
    let mut paths = Vec::new();
    for (file, path) in pending {
        file.persist_noclobber(&path)?;
        paths.push(path);
    }
    Ok(paths)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_exports_multiple_pages_without_replacing_files() {
        let dir = std::sync::Arc::new(tempfile::tempdir().unwrap());
        let path = dir.path().join("input.png");
        raster::RgbImage::new(30, 60).save(&path).unwrap();
        let page = Page {
            _dir: dir.clone(),
            thumbnail: iced::widget::image::Handle::from_path(&path),
            path,
            dpi: 72,
        };
        let pages = [page.clone(), page];
        for format in [Format::Pdf, Format::Jpeg, Format::Png] {
            let paths = save_in(&pages, format, dir.path()).unwrap();
            if format == Format::Pdf {
                assert_eq!(paths.len(), 1);
                let bytes = std::fs::read(&paths[0]).unwrap();
                assert!(String::from_utf8_lossy(&bytes).contains("/Count 2"));
            } else {
                assert_eq!(paths.len(), 2);
                for p in paths {
                    assert_eq!(raster::image_dimensions(p).unwrap(), (30, 60));
                }
            }
        }
    }
}
