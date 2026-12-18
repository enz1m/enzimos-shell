/// Reads the (msgid, translations) pairs of a GNU gettext catalog. A plural entry's msgid is
/// its singular form; the plural forms follow as translations.
pub fn catalog(bytes: &[u8]) -> Vec<(String, Vec<String>)> {
    let word = |at: usize, big: bool| -> Option<usize> {
        let raw: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(raw)
        } else {
            u32::from_le_bytes(raw)
        } as usize)
    };
    let big = match word(0, false) {
        Some(0x9504_12de) => false,
        Some(0xde12_0495) => true,
        _ => return Vec::new(),
    };
    let (Some(count), Some(ids), Some(strs)) = (word(8, big), word(12, big), word(16, big)) else {
        return Vec::new();
    };
    let string = |table: usize, index: usize| -> Option<&[u8]> {
        let entry = table.checked_add(index.checked_mul(8)?)?;
        let length = word(entry, big)?;
        let offset = word(entry.checked_add(4)?, big)?;
        bytes.get(offset..offset.checked_add(length)?)
    };
    let mut entries = Vec::new();
    for index in 0..count.min(100_000) {
        let (Some(id), Some(text)) = (string(ids, index), string(strs, index)) else {
            break;
        };
        let id = id.split(|b| *b == 0).next().unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let forms = text
            .split(|b| *b == 0)
            .map(|form| String::from_utf8_lossy(form).into_owned())
            .collect();
        entries.push((String::from_utf8_lossy(id).into_owned(), forms));
    }
    entries
}
