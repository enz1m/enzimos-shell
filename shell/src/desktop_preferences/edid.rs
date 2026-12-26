use sha2::{Digest, Sha256};

#[derive(Default, Debug)]
pub(super) struct Panel {
    pub key: String,
    pub serial: bool,
    pub estimate: Option<&'static str>,
    pub gamut: Option<&'static str>,
    pub hdr: bool,
    pub pq: bool,
    pub peak: u16,
    pub average: u16,
    pub minimum: u16,
    pub wide_signal: bool,
    pub deep_color: bool,
    pub native: Option<&'static str>,
}

type Primaries = [[f64; 2]; 4];

fn valid(p: &Primaries) -> bool {
    let [r, g, b, w] = *p;
    p.iter()
        .all(|[x, y]| *x > 0.0 && *y > 0.0 && x + y <= 1.005)
        && r[0] > 0.48
        && g[1] > 0.42
        && b[0] < 0.28
        && b[1] < 0.25
        && (0.22..0.45).contains(&w[0])
        && (0.22..0.45).contains(&w[1])
        && area(p) > 0.09
}

fn area(&[r, g, b, _]: &Primaries) -> f64 {
    (g[0] - r[0]) * (b[1] - r[1]) - (g[1] - r[1]) * (b[0] - r[0])
}

fn gamut(p: &Primaries) -> (&'static str, Option<&'static str>) {
    // Triangle area in CIE xy. Allow for EDID rounding and ordinary panel variation.
    if area(p) <= 1.10 * 0.2241 {
        return ("sRGB", None);
    }
    let mut best = ("wide", f64::INFINITY);
    for (name, target) in [
        ("P3", [0.68, 0.32, 0.265, 0.69, 0.15, 0.06]),
        ("BT.2020", [0.708, 0.292, 0.17, 0.797, 0.131, 0.046]),
        ("Adobe RGB", [0.64, 0.33, 0.21, 0.71, 0.15, 0.06]),
    ] {
        let distance = p
            .iter()
            .flatten()
            .zip(target)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            .sqrt();
        if distance < best.1 {
            best = (name, distance);
        }
    }
    let nearest = match best.0 {
        "Adobe RGB" => "adobe",
        "BT.2020" => "wide",
        _ => "dp3",
    };
    (if best.1 < 0.085 { best.0 } else { "wide" }, Some(nearest))
}

fn packed(data: &[u8], uv: bool) -> Option<Primaries> {
    let bytes = data.get(..12)?;
    let mut p: Primaries = std::array::from_fn(|i| {
        let [a, b, c] = bytes[i * 3..i * 3 + 3] else {
            unreachable!()
        };
        [
            f64::from(u16::from(a) + (u16::from(b & 15) << 8)) / 4096.,
            f64::from(u16::from(b >> 4) + (u16::from(c) << 4)) / 4096.,
        ]
    });
    if uv {
        for point in &mut p {
            let [u, v] = *point;
            let scale = 6. * u - 16. * v + 12.;
            *point = [9. * u / scale, 4. * v / scale];
        }
    }
    valid(&p).then_some(p)
}

fn cta(mut data: &[u8], panel: &mut Panel) {
    while let Some((&tag, rest)) = data.split_first() {
        let Some((block, next)) = rest.split_at_checked(usize::from(tag & 31)) else {
            break;
        };
        match (tag >> 5, block) {
            (7, [5, a, b, ..]) => panel.wide_signal |= a & 0xe0 != 0 || b & 0x80 != 0,
            (7, [6, eotf, _, rest @ ..]) => {
                panel.hdr |= eotf & 0x0c != 0;
                panel.pq |= eotf & 4 != 0;
                let luminance =
                    |code: u8| (50.0 * 2f64.powf(f64::from(code) / 32.0)).round() as u16;
                if let Some(&peak @ 1..) = rest.first() {
                    let max = luminance(peak);
                    if panel.peak == 0 {
                        panel.peak = max;
                    }
                    if panel.average == 0
                        && let Some(&avg @ 1..) = rest.get(1)
                    {
                        panel.average = luminance(avg);
                    }
                    if let Some(&min) = rest.get(2)
                        && panel.minimum == 0
                    {
                        panel.minimum = (f64::from(max) * 100.0 * (f64::from(min) / 255.).powi(2))
                            .round() as u16;
                    }
                }
            }
            // HDMI and HDMI Forum VSDB deep colour flags describe link precision, not HDR.
            (3, [0x03, 0x0c, 0x00, _, _, caps, ..]) => panel.deep_color |= caps & 0x70 != 0,
            (3, [0xd8, 0x5d, 0xc4, _, _, _, caps, ..]) => panel.deep_color |= caps & 7 != 0,
            _ => {}
        }
        data = next;
    }
}

fn display_id(block: &[u8], panel: &mut Panel) -> Option<Primaries> {
    let end = 5 + usize::from(block[2]);
    if end > 126 || !checksum(&block[1..=end]) {
        return None;
    }
    let mut data = &block[5..end];
    let mut native = None;
    while let [tag, rev, len, rest @ ..] = data {
        let Some((value, next)) = rest.split_at_checked(usize::from(*len)) else {
            break;
        };
        match *tag {
            0x02 if block[1] >> 4 == 1
                && rev & 7 <= 1
                && value
                    .first()
                    .is_some_and(|n| n & 0x70 == 0x30 && n & 15 != 0) =>
            {
                native = packed(&value[1..], rev & 0x80 != 0);
            }
            0x21 if block[1] >> 4 == 2 && rev & 7 <= 1 && value.len() == 29 => {
                native = packed(&value[9..], value[8] & 0x40 != 0);
                // DisplayID luminances are binary16, with negative zero for unavailable data.
                let nits = |i: usize| {
                    let bits = u16::from_le_bytes([value[i], value[i + 1]]);
                    let exponent = i32::from(bits >> 10);
                    if exponent >= 31 {
                        return 0.;
                    }
                    let mantissa = f64::from(bits & 1023) / 1024.;
                    (mantissa + f64::from(exponent != 0)) * 2f64.powi(exponent.max(1) - 15)
                };
                panel.average = nits(21).round() as u16;
                panel.peak = nits(23).round() as u16;
                panel.minimum = (nits(25) * 10000.).round() as u16;
            }
            0x26 if block[1] >> 4 == 2 && rev & 7 == 0 && value.len() >= 9 => {
                panel.pq |= value[6] & 0x40 != 0;
                panel.hdr |= value[6] & 0x40 != 0;
                panel.wide_signal |= value[6] & 0x78 != 0;
                for flags in value[9..].iter().take(usize::from(value[8].min(7))) {
                    panel.pq |= flags & 15 == 8;
                    panel.hdr |= matches!(flags & 15, 8 | 9);
                    panel.wide_signal |= matches!(flags >> 4, 4..=6);
                }
            }
            0x81 => cta(value, panel),
            _ => {}
        }
        data = next;
    }
    native
}

fn checksum(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |s, b| s.wrapping_add(*b)) == 0
}

pub(super) fn parse(data: &[u8]) -> Panel {
    let mut panel = Panel::default();
    if data.len() < 128
        || !data.starts_with(&[0, 255, 255, 255, 255, 255, 255, 0])
        || !checksum(&data[..128])
        || data[18] != 1
    {
        return panel;
    }
    let base: Primaries = std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let k = 2 * i + j;
            let low = (data[25 + k / 4] >> (6 - 2 * (k % 4))) & 3;
            (f64::from(data[27 + k]) * 4. + f64::from(low)) / 1024.
        })
    });
    let mut native = None;
    for block in data[128..]
        .as_chunks::<128>()
        .0
        .iter()
        .take(usize::from(data[126]))
        .filter(|b| checksum(*b))
    {
        match block[0] {
            2 if (4..=127).contains(&block[2]) => cta(&block[4..usize::from(block[2])], &mut panel),
            0x70 => native = display_id(block, &mut panel).or(native),
            _ => {}
        }
    }
    let primaries = native.or_else(|| valid(&base).then_some(base));
    // PQ is independent of whether the native SDR triangle is usable.
    if primaries.is_some() || panel.pq {
        panel.serial = !matches!(
            &data[12..16],
            [0 | 1, 0, 0, 0] | [255, 255, 255, 255] | [1, 1, 1, 1]
        ) || data[54..126].as_chunks::<18>().0.iter().any(|d| {
            d.starts_with(&[0, 0, 0, 255, 0])
                && !String::from_utf8_lossy(&d[5..])
                    .trim()
                    .eq_ignore_ascii_case("unknown")
                && d[5..]
                    .iter()
                    .any(|b| b.is_ascii_alphanumeric() && *b != b'0')
        });
        panel.key = format!("{:x}", Sha256::digest(data));
    }
    if let Some(p) = primaries {
        let (name, estimate) = gamut(&p);
        panel.gamut = Some(name);
        panel.estimate = estimate;
        if valid(&base)
            && p.iter()
                .flatten()
                .zip(base.iter().flatten())
                .all(|(a, b)| (a - b).abs() < 0.015)
        {
            panel.native = Some("edid");
        }
    }
    panel
}
