//! Chooses beveled text ink and opacity for contrast against the lock backdrop.

use iced::{
    Color, Element, Font, Rectangle,
    widget::{container, stack, text},
};

const COLS: usize = 32;
const ROWS: usize = 18;
/// WCAG AA for body text; the hint is 14 px.
const TARGET: f32 = 4.5;
pub(crate) const DARK: [f32; 3] = [0.086, 0.118, 0.180];
const LIGHT: [f32; 3] = [0.980, 0.973, 0.988];

/// The light and dark extremes of the backdrop in a coarse grid, as
/// relative luminance (10th and 90th percentile of each cell, so single
/// pixels of grain do not decide the ink).
#[derive(Debug)]
pub(crate) struct Tone {
    cells: Vec<(f32, f32)>,
}

impl Tone {
    pub(crate) fn uniform(rgb: [u8; 3]) -> std::sync::Arc<Self> {
        let l = luminance(rgb);
        std::sync::Arc::new(Self {
            cells: vec![(l, l); COLS * ROWS],
        })
    }

    pub(crate) fn measure(width: u32, height: u32, rgba: &[u8]) -> std::sync::Arc<Self> {
        let (w, h) = (width.max(1) as usize, height.max(1) as usize);
        if rgba.len() < w * h * 4 {
            return Self::uniform([0, 0, 0]);
        }
        let mut cells = Vec::with_capacity(COLS * ROWS);
        let mut samples = Vec::new();
        for row in 0..ROWS {
            let (y0, y1) = (
                row * h / ROWS,
                ((row + 1) * h / ROWS).max(row * h / ROWS + 1),
            );
            for col in 0..COLS {
                let (x0, x1) = (
                    col * w / COLS,
                    ((col + 1) * w / COLS).max(col * w / COLS + 1),
                );
                let step = ((x1 - x0).min(y1 - y0) / 12).max(1);
                samples.clear();
                for y in (y0..y1.min(h)).step_by(step) {
                    for x in (x0..x1.min(w)).step_by(step) {
                        let p = &rgba[(y * w + x) * 4..][..3];
                        samples.push(luminance([p[0], p[1], p[2]]));
                    }
                }
                if samples.is_empty() {
                    cells.push((0.0, 0.0));
                    continue;
                }
                samples.sort_by(f32::total_cmp);
                let at = |q: f32| samples[((samples.len() - 1) as f32 * q).round() as usize];
                cells.push((at(0.10), at(0.90)));
            }
        }
        std::sync::Arc::new(Self { cells })
    }

    /// The darkest and lightest luminance under `area`, given in fractions
    /// of the output.
    fn range(&self, area: Rectangle) -> (f32, f32) {
        let span = |start: f32, length: f32, cells: usize| {
            let first = ((start * cells as f32).floor().max(0.0) as usize).min(cells - 1);
            let last = (((start + length) * cells as f32).ceil() as usize).clamp(first + 1, cells);
            first..last
        };
        let (mut lo, mut hi) = (1.0_f32, 0.0_f32);
        for row in span(area.y, area.height, ROWS) {
            for col in span(area.x, area.width, COLS) {
                let (a, b) = self.cells[row * COLS + col];
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        (lo, hi.max(lo))
    }
}

fn linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(rgb: [u8; 3]) -> f32 {
    let [r, g, b] = rgb.map(|c| linear(f32::from(c) / 255.0));
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Etch {
    pub fill: Color,
    /// The bevel under the ink: a highlight under dark ink, a shadow under
    /// light ink, like the rim of the glass digits.
    pub bevel: Color,
    /// High contrast: opaque ink with a solid outline instead of a bevel.
    pub outline: bool,
}

impl Etch {
    /// Ink for text over `area` (fractions of the output) of `tone`, under a
    /// dim of opacity `dim`, black or `white`, faded in by `alpha`.
    pub(crate) fn over(
        tone: &Tone,
        area: Rectangle,
        dim: f32,
        white: bool,
        high_contrast: bool,
        alpha: f32,
    ) -> Self {
        let (lo, hi) = tone.range(area);
        // The dim may blend in linear light or in sRGB; assume whichever
        // leaves the text less contrast.
        let dim = dim.clamp(0.0, 1.0);
        let (darkest, lightest) = if white {
            let lift = |l: f32| l.powf(1.0 / 2.2) * (1.0 - dim) + dim;
            (
                (lo * (1.0 - dim) + dim).min(lift(lo).powf(2.2)),
                (hi * (1.0 - dim) + dim).max(lift(hi).powf(2.2)),
            )
        } else {
            (lo * (1.0 - dim).powf(2.2), hi * (1.0 - dim))
        };
        let dark_ink = luminance(DARK.map(|c| (c * 255.0) as u8));
        let light_ink = luminance(LIGHT.map(|c| (c * 255.0) as u8));
        let light = contrast(light_ink, lightest) > contrast(dark_ink, darkest);
        let (ink, worst, floor) = if light {
            (LIGHT, lightest, 0.80)
        } else {
            (DARK, darkest, 0.62)
        };
        let opacity = if high_contrast {
            1.0
        } else {
            let reads = |a: f32| {
                let ink_l = luminance(ink.map(|c| (c * 255.0) as u8));
                let in_linear = a * ink_l + (1.0 - a) * worst;
                let ink_s = ink.map(|c| c * a);
                let back_s = worst.powf(1.0 / 2.2) * (1.0 - a);
                let in_srgb = luminance(ink_s.map(|c| ((c + back_s) * 255.0).min(255.0) as u8));
                contrast(in_linear, worst).min(contrast(in_srgb, worst)) >= TARGET
            };
            (0..=19)
                .map(|step| floor + (1.0 - floor) * step as f32 / 19.0)
                .find(|a| reads(*a))
                .unwrap_or(1.0)
        };
        let [r, g, b] = ink;
        let fill = Color::from_rgba(r, g, b, opacity * alpha);
        let bevel = match (high_contrast, light) {
            (true, true) => Color::from_rgba(0.0, 0.0, 0.0, alpha),
            (true, false) => Color::from_rgba(1.0, 1.0, 1.0, alpha),
            (false, true) => Color::from_rgba(0.0, 0.02, 0.06, 0.34 * alpha),
            (false, false) => Color::from_rgba(1.0, 1.0, 1.0, 0.52 * alpha),
        };
        Self {
            fill,
            bevel,
            outline: high_contrast,
        }
    }
}

pub(crate) fn etched<'a, Message: 'a>(
    content: String,
    size: f32,
    line_height: f32,
    font: Font,
    etch: Etch,
) -> Element<'a, Message> {
    let line = |color: Color| {
        text(content.clone())
            .size(size)
            .line_height(line_height)
            .font(font)
            .color(color)
            // Every layer must break identically; the offset ones have less room.
            .wrapping(text::Wrapping::None)
    };
    let at = |x: f32, y: f32, color: Color| {
        container(line(color)).padding(iced::Padding {
            top: y.max(0.0),
            left: x.max(0.0),
            right: (-x).max(0.0),
            bottom: (-y).max(0.0),
        })
    };
    let bevel = (size / 26.0).round().max(1.0);
    if etch.outline && size < 18.0 {
        // Thin caption strokes meet the contrast target without an outline.
        line(etch.fill).into()
    } else if etch.outline {
        let o = (size / 20.0).round().max(1.0);
        let pad = |x: f32, y: f32| at(o + x, o + y, etch.bevel);
        stack![
            pad(-o, 0.0),
            pad(o, 0.0),
            pad(0.0, -o),
            pad(0.0, o),
            pad(-o, -o),
            pad(o, o),
            pad(-o, o),
            pad(o, -o),
            at(o, o, etch.fill)
        ]
        .into()
    } else {
        let soft = (size / 24.0).clamp(0.5, 1.0);
        stack![
            at(0.0, bevel, etch.bevel.scale_alpha(soft)),
            at(0.0, 0.0, etch.fill)
        ]
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rectangle {
        Rectangle::new(iced::Point::new(0.3, 0.2), iced::Size::new(0.4, 0.1))
    }

    fn reads(etch: Etch, rgb: [u8; 3]) -> f32 {
        let back = rgb.map(|c| f32::from(c) / 255.0);
        let a = etch.fill.a;
        let mix = [etch.fill.r, etch.fill.g, etch.fill.b]
            .iter()
            .zip(back)
            .map(|(ink, bg)| ((ink * a + bg * (1.0 - a)) * 255.0) as u8)
            .collect::<Vec<_>>();
        contrast(luminance([mix[0], mix[1], mix[2]]), luminance(rgb))
    }

    #[test]
    fn ink_reads_on_very_light_and_very_dark_backdrops() {
        for rgb in [[247, 247, 245], [5, 6, 8], [214, 220, 228], [40, 52, 70]] {
            let etch = Etch::over(&Tone::uniform(rgb), area(), 0.0, false, false, 1.0);
            assert!(reads(etch, rgb) >= TARGET, "{rgb:?}: {etch:?}");
            assert!(etch.fill.a < 1.0, "{rgb:?} needs no solid ink");
        }
    }

    #[test]
    fn light_backdrops_take_dark_ink_and_dark_ones_light_ink() {
        let light = Etch::over(
            &Tone::uniform([235, 238, 242]),
            area(),
            0.0,
            false,
            false,
            1.0,
        );
        let dark = Etch::over(&Tone::uniform([18, 22, 30]), area(), 0.0, false, false, 1.0);
        assert!(light.fill.r < 0.2 && dark.fill.r > 0.9);
    }

    #[test]
    fn a_white_veil_keeps_dark_ink_on_light_backdrops_readable() {
        for rgb in [[200, 196, 188], [150, 160, 175]] {
            let etch = Etch::over(&Tone::uniform(rgb), area(), 0.3, true, false, 1.0);
            let veiled = rgb.map(|c| (f32::from(c) * 0.7 + 255.0 * 0.3) as u8);
            assert!(etch.fill.r < 0.2, "{rgb:?}: {etch:?}");
            assert!(reads(etch, veiled) >= TARGET, "{rgb:?}: {etch:?}");
        }
    }

    #[test]
    fn high_contrast_ink_is_solid_and_outlined() {
        let etch = Etch::over(
            &Tone::uniform([128, 128, 128]),
            area(),
            0.0,
            false,
            true,
            1.0,
        );
        assert_eq!(etch.fill.a, 1.0);
        assert!(etch.outline && etch.bevel.a == 1.0);
    }

    #[test]
    fn measured_extremes_cover_the_text_area_only() {
        let (w, h) = (64_u32, 36_u32);
        let rgba = (0..w * h)
            .flat_map(|i| {
                if i % w < w / 2 {
                    [255, 255, 255, 255]
                } else {
                    [0, 0, 0, 255]
                }
            })
            .collect::<Vec<_>>();
        let tone = Tone::measure(w, h, &rgba);
        let left = Rectangle::new(iced::Point::new(0.05, 0.4), iced::Size::new(0.3, 0.2));
        assert_eq!(tone.range(left), (1.0, 1.0));
        let across = Rectangle::new(iced::Point::new(0.3, 0.4), iced::Size::new(0.4, 0.2));
        assert_eq!(tone.range(across), (0.0, 1.0));
    }
}
