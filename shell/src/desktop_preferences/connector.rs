use std::fs::{self, File};
use std::os::fd::AsRawFd;

// Prefixes of libdrm's drmModeObjectProperties and drmModePropertyRes.
#[repr(C)]
struct Properties {
    count: u32,
    ids: *const u32,
    values: *const u64,
}
#[repr(C)]
struct Property {
    id: u32,
    flags: u32,
    name: [u8; 32],
}

#[repr(C)]
struct Blob {
    id: u32,
    len: u32,
    data: *const u8,
}

#[derive(Default)]
pub(super) struct Driver {
    pub capable: Option<bool>,
    pub pq: bool,
    pub clear: bool,
    pub bt2020: bool,
    pub bad_link: bool,
}

#[allow(
    unsafe_code,
    reason = "Read connector properties through the libdrm C API"
)]
#[link(name = "drm")]
unsafe extern "C" {
    fn drmModeGetPropertyBlob(fd: i32, id: u32) -> *mut Blob;
    fn drmModeFreePropertyBlob(blob: *mut Blob);
    fn drmSetClientCap(fd: i32, cap: u64, value: u64) -> i32;
    fn drmModeObjectGetProperties(fd: i32, id: u32, kind: u32) -> *mut Properties;
    fn drmModeFreeObjectProperties(properties: *mut Properties);
    fn drmModeGetProperty(fd: i32, id: u32) -> *mut Property;
    fn drmModeFreeProperty(property: *mut Property);
}

#[allow(
    unsafe_code,
    reason = "Read connector properties through the libdrm C API"
)]
fn driver_hdr(card: &str, id: u32) -> Option<Driver> {
    let mut driver = Driver::default();
    let file = File::open(format!("/dev/dri/{card}")).ok()?;
    let fd = file.as_raw_fd();
    let mut metadata = false;
    let mut colorspace = false;
    let mut default_space = false;
    let mut complete = true;
    // SAFETY: libdrm owns the ID array until FreeObjectProperties. Each non-null
    // property is read before freeing it, while the card descriptor stays open.
    unsafe {
        const ATOMIC: u64 = 3;
        const CONNECTOR: u32 = 0xc0c0c0c0;
        if drmSetClientCap(fd, ATOMIC, 1) != 0 {
            return Some(Driver {
                capable: Some(false),
                ..Default::default()
            });
        }
        let props = drmModeObjectGetProperties(fd, id, CONNECTOR);
        if props.is_null() {
            return None;
        }
        for index in 0..(*props).count {
            let property = drmModeGetProperty(fd, *(*props).ids.add(index as usize));
            if property.is_null() {
                complete = false;
                continue;
            }
            let name = (*property).name;
            let value = *(*props).values.add(index as usize);
            if name.starts_with(b"HDR_OUTPUT_METADATA\0") {
                metadata = true;
                driver.clear = value == 0;
                if value != 0 {
                    let blob = drmModeGetPropertyBlob(fd, value as u32);
                    if !blob.is_null() {
                        // The DRM HDR type-1 infoframe starts after the four-byte metadata type.
                        driver.pq = (*blob).len >= 6
                            && !(*blob).data.is_null()
                            && *(*blob).data.add(4) == 2;
                        drmModeFreePropertyBlob(blob);
                    }
                }
            } else if name.starts_with(b"Colorspace\0") {
                colorspace = true;
                default_space = value == 0;
                driver.bt2020 = matches!(value, 8..=10);
            } else if name.starts_with(b"link-status\0") {
                driver.bad_link = value != 0;
            }
            drmModeFreeProperty(property);
        }
        drmModeFreeObjectProperties(props);
    }
    driver.clear &= complete && default_space;
    driver.capable = complete.then_some(metadata && colorspace);
    Some(driver)
}

pub(super) fn read(name: &str) -> Option<(super::edid::Panel, Driver)> {
    let mut matches = fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let (card, connector) = file.to_str()?.split_once('-')?;
            if connector != name
                || card.strip_prefix("card")?.parse::<u32>().is_err()
                || fs::read_to_string(entry.path().join("status")).ok()?.trim() != "connected"
            {
                return None;
            }
            Some((card.to_owned(), entry.path()))
        });
    let (card, path) = matches.next()?;
    // Connector names are local to a GPU. Never borrow another card's properties.
    if matches.next().is_some() {
        return None;
    }
    let panel = super::edid::parse(&fs::read(path.join("edid")).ok()?);
    let driver = if panel.hdr {
        fs::read_to_string(path.join("connector_id"))
            .ok()
            .and_then(|id| driver_hdr(&card, id.trim().parse().ok()?))
    } else {
        None
    };
    Some((panel, driver.unwrap_or_default()))
}
