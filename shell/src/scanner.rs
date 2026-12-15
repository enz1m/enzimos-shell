//! SANE discovery and acquisition. Only the portal owns scan jobs.
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::process::Command;

mod export;
pub use export::{Format, save};
pub const BUS: &str = "dev.enzim.Scanner1";
pub const PATH: &str = "/dev/enzim/Scanner1";

pub async fn open(preferred: String) -> Result<(), String> {
    let bus = zbus::Connection::session()
        .await
        .map_err(|_| crate::i18n::tr("shell-scan-err-bus"))?;
    bus.call_method(Some(BUS), PATH, Some(BUS), "Open", &(preferred,))
        .await
        .map(|_| ())
        .map_err(|_| crate::i18n::tr("shell-scan-err-open-dialog").into())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    endpoint: Option<String>,
}
impl Device {
    pub fn manual(address: &str, wsd: bool) -> Result<Self, String> {
        let address = address.trim();
        let host = address
            .strip_prefix("https://")
            .or_else(|| address.strip_prefix("http://"))
            .ok_or_else(|| crate::i18n::tr("shell-scan-err-url-scheme"))?;
        if host.split('/').next().unwrap_or("").is_empty()
            || address.len() > 512
            || !address
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b":/.-_[]%".contains(&c))
        {
            return Err(crate::i18n::tr("shell-scan-err-url").into());
        }
        let proto = if wsd { "WSD" } else { "eSCL" };
        Ok(Self {
            id: format!("{proto}:{address}"),
            name: format!("{} · {proto}", host.split('/').next().unwrap_or(host)),
            endpoint: Some(address.into()),
        })
    }
    fn command(&self) -> Result<(Command, Option<tempfile::TempDir>), String> {
        let mut cmd = command();
        let Some(url) = &self.endpoint else {
            cmd.arg("-d").arg(&self.id);
            return Ok((cmd, None));
        };
        let wsd = self.id.starts_with("WSD:");
        Self::manual(url, wsd)?;
        let dir = tempfile::tempdir().map_err(|_| crate::i18n::tr("shell-scan-err-prepare"))?;
        let (proto, index) = if wsd { ("WSD", "w0") } else { ("eSCL", "e0") };
        std::fs::write(dir.path().join("dll.conf"), "airscan\n")
            .and_then(|()| {
                std::fs::write(
                    dir.path().join("airscan.conf"),
                    format!(
                        "[devices]\nScanner = {url}, {proto}\n[options]\ndiscovery = disable\n"
                    ),
                )
            })
            .map_err(|_| crate::i18n::tr("shell-scan-err-configure"))?;
        cmd.env("SANE_CONFIG_DIR", dir.path())
            .arg("-d")
            .arg(format!("airscan:{index}:Scanner"));
        Ok((cmd, Some(dir)))
    }
}
fn config() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|p| p.join("enzimos/scanners.json"))
}
pub fn saved() -> Vec<Device> {
    config()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}
pub fn remember(d: &Device, add: bool) -> Result<Vec<Device>, String> {
    let mut items = saved();
    items.retain(|v| v.id != d.id);
    if add {
        items.push(d.clone());
    }
    let path = config().ok_or_else(|| crate::i18n::tr("shell-scan-err-settings-dir"))?;
    let dir = path
        .parent()
        .ok_or_else(|| crate::i18n::tr("shell-scan-err-settings-dir"))?;
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&file, &items)?;
        file.persist(&path)?;
        Ok(())
    };
    write().map_err(|_| crate::i18n::tr("shell-scan-err-save-settings"))?;
    Ok(items)
}
fn command() -> Command {
    let mut cmd = Command::new("scanimage");
    cmd.env("LC_ALL", "C")
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    cmd
}
async fn output(cmd: &mut Command, seconds: u64) -> Result<std::process::Output, String> {
    tokio::time::timeout(Duration::from_secs(seconds), cmd.output())
        .await
        .map_err(|_| crate::i18n::tr("shell-scan-err-timeout"))?
        .map_err(|_| crate::i18n::tr("shell-scan-err-sane").into())
}
fn error(out: &std::process::Output) -> String {
    let line = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
    if line.contains("busy") {
        crate::i18n::tr("shell-scan-err-busy")
    } else if line.contains("jam") {
        crate::i18n::tr("shell-scan-err-jam")
    } else if line.contains("out of documents") || line.contains("no documents") {
        crate::i18n::tr("shell-scan-err-no-paper")
    } else if line.contains("denied") {
        crate::i18n::tr("shell-scan-err-denied")
    } else if line.contains("cover") {
        crate::i18n::tr("shell-scan-err-cover")
    } else {
        crate::i18n::tr("shell-scan-err-generic")
    }
    .into()
}
pub async fn discover() -> Result<Vec<Device>, String> {
    let out = output(command().args(["-f", "%d\t%v\t%m%n"]), 35).await?;
    if !out.status.success() {
        return Err(error(&out));
    }
    let mut list = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines().take(128) {
        let mut parts = line.splitn(3, '\t');
        let (Some(id), Some(vendor), Some(model)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if id.is_empty() || id.starts_with("v4l:") {
            continue;
        }
        list.push(Device {
            id: id.into(),
            name: format!("{vendor} {model}").trim().into(),
            endpoint: None,
        });
    }
    Ok(list)
}
#[derive(Clone, Debug, Default)]
pub struct Caps {
    pub modes: Vec<String>,
    pub sources: Vec<String>,
    pub dpi: Vec<u32>,
    pub size: [f32; 2],
    pub duplex: bool,
}
fn choices(line: &str) -> Vec<String> {
    line.split(" [")
        .next()
        .unwrap_or("")
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('['))
        .map(String::from)
        .collect()
}
fn caps(text: &str) -> Caps {
    let mut c = Caps::default();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.contains("[inactive]"))
    {
        if let Some(v) = line.strip_prefix("--mode ") {
            c.modes = choices(v);
        }
        if let Some(v) = line.strip_prefix("--source ") {
            c.sources = choices(v);
        }
        if line.starts_with("--duplex[") || line.starts_with("--duplex ") {
            c.duplex = true;
        }
        if let Some(v) = line.strip_prefix("--resolution ") {
            let range = v.split("dpi").next().unwrap_or("").trim();
            if let Some((lo, hi)) = range.split_once("..") {
                let lo = lo.parse::<u32>().unwrap_or(75);
                let hi = hi.parse::<u32>().unwrap_or(600);
                c.dpi = [75, 100, 150, 200, 300, 400, 600]
                    .into_iter()
                    .filter(|x| *x >= lo && *x <= hi)
                    .collect();
            } else {
                c.dpi = range
                    .split('|')
                    .filter_map(|s| s.trim().parse().ok())
                    .filter(|v| *v > 0 && *v <= 600)
                    .collect();
            }
        }
        for (i, key) in ["-x ", "-y "].iter().enumerate() {
            if let Some(v) = line
                .strip_prefix(key)
                .and_then(|s| s.split_once("mm"))
                .map(|x| x.0)
            {
                c.size[i] = v
                    .rsplit("..")
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0.);
            }
        }
    }
    c
}
pub async fn capabilities(device: &Device, source: Option<&str>) -> Result<Caps, String> {
    let (mut cmd, _dir) = device.command()?;
    if let Some(s) = source {
        cmd.arg("--source").arg(s);
    }
    let out = output(cmd.arg("--help"), 35).await?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || !text.contains("Options specific to device") {
        return Err(error(&out));
    }
    Ok(caps(&text))
}
#[derive(Clone, Debug)]
pub struct Plan {
    pub device: Device,
    pub source: Option<String>,
    pub mode: Option<String>,
    pub dpi: Option<u32>,
    pub area: Option<[f32; 4]>,
    pub duplex: Option<bool>,
    pub preview: bool,
    pub remaining: usize,
}
#[derive(Clone, Debug)]
pub struct Page {
    _dir: Arc<tempfile::TempDir>,
    pub path: PathBuf,
    pub dpi: u32,
    pub thumbnail: iced::widget::image::Handle,
}
pub const MAX_PAGES: usize = 32;
pub fn validate_area(area: [f32; 4], size: [f32; 2], dpi: u32) -> bool {
    let [x, y, w, h] = area;
    x >= 0.
        && y >= 0.
        && w >= 1.
        && h >= 1.
        && x + w <= size[0] + 0.01
        && y + h <= size[1] + 0.01
        && w * h * (dpi as f32 / 25.4).powi(2) <= 50_000_000.
}
pub async fn acquire(plan: Plan) -> Result<Vec<Page>, String> {
    let (mut cmd, _conf) = plan.device.command()?;
    let dir = Arc::new(tempfile::tempdir().map_err(|_| crate::i18n::tr("shell-scan-err-space"))?);
    cmd.current_dir(dir.path())
        .args(["--format=png", "--batch=page-%d.png"]);
    let mut feeder = false;
    if let Some(source) = &plan.source {
        let lower = source.to_ascii_lowercase();
        feeder = lower.contains("adf") || lower.contains("feeder");
        cmd.arg("--source").arg(source);
    }
    let count = if feeder && !plan.preview {
        plan.remaining.min(MAX_PAGES)
    } else {
        1
    };
    if count == 0 {
        return Err(crate::i18n::tr("shell-scan-page-limit").into());
    }
    cmd.arg(format!("--batch-count={count}"));
    if let Some(mode) = plan.mode {
        cmd.arg("--mode").arg(mode);
    }
    if let Some(dpi) = plan.dpi {
        cmd.arg("--resolution").arg(dpi.to_string());
    }
    if let Some(v) = plan.duplex {
        cmd.arg(if v { "--duplex=yes" } else { "--duplex=no" });
    }
    if let Some(area) = plan.area {
        for (flag, value) in ["-l", "-t", "-x", "-y"].into_iter().zip(area) {
            cmd.arg(flag).arg(value.to_string());
        }
    }
    let out = output(&mut cmd, if feeder { 600 } else { 180 }).await?;
    let done = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
    if !out.status.success() && !done.contains("out of documents") {
        return Err(error(&out));
    }
    tokio::task::spawn_blocking(move || {
        let mut pages = Vec::new();
        for index in 1..=count {
            let path = dir.path().join(format!("page-{index}.png"));
            if !path.exists() {
                break;
            }
            let pixels = read(&path)?.thumbnail(800, 900).into_rgba8();
            let thumbnail = iced::widget::image::Handle::from_rgba(
                pixels.width(),
                pixels.height(),
                pixels.into_raw(),
            );
            pages.push(Page {
                _dir: Arc::clone(&dir),
                path,
                dpi: plan.dpi.unwrap_or(300),
                thumbnail,
            });
        }
        if pages.is_empty() {
            Err(error(&out))
        } else {
            Ok(pages)
        }
    })
    .await
    .map_err(|_| crate::i18n::tr("shell-scan-err-process"))?
}
fn read(path: &Path) -> Result<raster::DynamicImage, String> {
    let (w, h) =
        raster::image_dimensions(path).map_err(|_| crate::i18n::tr("shell-scan-err-incomplete"))?;
    if u64::from(w) * u64::from(h) > 50_000_000 {
        return Err(crate::i18n::tr("shell-scan-err-too-large").into());
    }
    raster::open(path).map_err(|_| crate::i18n::tr("shell-scan-err-decode").into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires an explicitly selected scanner"]
    async fn live_scan() {
        let id = std::env::var("ENZUI_SCAN_TEST_DEVICE").unwrap();
        let device = match id.split_once(':') {
            Some(("eSCL", url)) => Device::manual(url, false).unwrap(),
            Some(("WSD", url)) => Device::manual(url, true).unwrap(),
            _ => discover()
                .await
                .unwrap()
                .into_iter()
                .find(|d| d.id == id)
                .unwrap(),
        };
        let caps = capabilities(&device, None).await.unwrap();
        println!("{caps:?}");
        let pages = acquire(Plan {
            device,
            source: caps.sources.first().cloned(),
            mode: caps.modes.first().cloned(),
            dpi: caps.dpi.first().copied(),
            area: Some([0., 0., 80., 100.]),
            duplex: None,
            preview: true,
            remaining: 1,
        })
        .await
        .unwrap();
        assert_eq!(pages.len(), 1);
        let dims = raster::image_dimensions(&pages[0].path).unwrap();
        println!("Preview dimensions {dims:?}");
        assert!(dims.0 > 0 && dims.1 > 0);
    }
    #[test]
    fn scan_options_match_source_and_geometry() {
        let c = caps(
            "--source Flatbed|ADF Duplex [Flatbed]\n --resolution 75|150|300|600|1200dpi [300]\n --mode Color|Gray [Gray]\n -x 0..215.9mm [210]\n -y 0..297mm [297]\n --duplex[=(yes|no)] [no]",
        );
        assert_eq!(c.sources, ["Flatbed", "ADF Duplex"]);
        assert_eq!(c.dpi, [75, 150, 300, 600]);
        assert!(c.duplex);
        assert!(validate_area([1., 2., 210., 290.], c.size, 300));
        assert!(!validate_area([10., 2., 210., 290.], c.size, 300));
        assert!(!validate_area([0., 0., f32::NAN, 297.], c.size, 300));
    }
    #[test]
    fn scan_address_rejects_configuration_injection() {
        for value in [
            "file:///tmp",
            "http://x\n[options]",
            "http://user@host",
            "http://x,y",
        ] {
            assert!(Device::manual(value, false).is_err());
        }
        assert!(Device::manual("http://scanner.local/eSCL", false).is_ok());
    }
}
