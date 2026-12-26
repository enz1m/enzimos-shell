//! Sizes of memory: main memory, graphics memory and swap.
//!
//! Memory is sold and counted in units of 1024, so these sizes do not go
//! through `format_bytes`, which counts disks, files and downloads in units
//! of 1000.

use crate::i18n::number;

/// A size of memory, such as "32 GB".
#[must_use]
pub fn memory_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    // A size that would round to 1024 is written in the next unit.
    while size >= 1023.95 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    let text = format!("{size:.1}");
    format!(
        "{} {}",
        number(text.strip_suffix(".0").unwrap_or(&text).into()),
        UNITS[unit]
    )
}

/// The size of the fitted memory modules, from udev's record of the firmware's
/// memory table.
#[must_use]
pub fn installed(record: &str) -> Option<u64> {
    record
        .lines()
        .filter_map(|line| {
            let (key, size) = line.strip_prefix("E:MEMORY_DEVICE_")?.split_once('=')?;
            let module = key.strip_suffix("_SIZE")?;
            module.parse::<u16>().ok()?;
            size.parse::<u64>().ok()
        })
        .reduce(u64::saturating_add)
        .filter(|bytes| *bytes > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_reads_as_the_size_it_is_sold_as() {
        let record = "E:MEMORY_ARRAY_MAX_CAPACITY=68719476736\n\
            E:MEMORY_DEVICE_0_SIZE=17179869184\n\
            E:MEMORY_DEVICE_0_VOLATILE_SIZE=17179869184\n\
            E:MEMORY_DEVICE_1_SIZE=17179869184\n";
        assert_eq!(installed(record).map(memory_text).unwrap(), "32 GB");
        assert_eq!(installed("E:ID_MODEL=x\n"), None);
        assert_eq!(memory_text(1_610_612_736), "1.5 GB");
        assert_eq!(memory_text((1 << 30) - 1), "1 GB");
    }
}
