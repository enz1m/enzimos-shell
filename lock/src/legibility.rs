//! Chooses text ink, and the soft scrim behind it, for contrast against the
//! lock backdrop.

use iced::{
    Color, Element, Font, Rectangle,
    widget::{container, image, pin, stack, text},
};

const COLS: usize = 32;
const ROWS: usize = 18;
/// WCAG AA for body text is 4.5; the margin covers detail the coarse grid averages away.
pub(crate) const TEXT: f32 = 5.3;
/// WCAG AA for large shapes, such as the clock digits.
pub(crate) const LARGE: f32 = 3.0;
/// A denser scrim would read as a panel instead of a shadow.
const DENSEST: f32 = 0.66;

/// The light and dark extremes of the backdrop in a coarse grid, as
/// relative luminance (10th and 90th percentile of each cell, so single
/// pixels of grain do not decide the ink), and its average colour.
#[derive(Debug)]
pub(crate) struct Tone {
    cells: Vec<(f32, f32)>,
    /// In linear light.
    average: [f32; 3],
}

/// The even dim over the whole backdrop.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Veil {
    pub white: bool,
    pub opacity: f32,
}

impl Tone {
    pub(crate) fn uniform(rgb: [u8; 3]) -> std::sync::Arc<Self> {
        let l = luminance(rgb);
        std::sync::Arc::new(Self {
            cells: vec![(l, l); COLS * ROWS],
            average: rgb.map(|c| linear(f32::from(c) / 255.0)),
        })
    }

    pub(crate) fn measure(width: u32, height: u32, rgba: &[u8]) -> std::sync::Arc<Self> {
        let (w, h) = (width.max(1) as usize, height.max(1) as usize);
        if rgba.len() < w * h * 4 {
            return Self::uniform([0, 0, 0]);
        }
        let mut cells = Vec::with_capacity(COLS * ROWS);
        let mut samples = Vec::new();
        let mut sum = [0.0_f32; 3];
        let mut count = 0.0_f32;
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
                        let rgb = [p[0], p[1], p[2]].map(|c| linear(f32::from(c) / 255.0));
                        for (sum, c) in sum.iter_mut().zip(rgb) {
                            *sum += c;
                        }
                        count += 1.0;
                        samples.push(weigh(rgb));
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
        std::sync::Arc::new(Self {
            cells,
            average: sum.map(|c| c / count.max(1.0)),
        })
    }

    /// Average brightness as the eye sees it, `0..=1`.
    pub(crate) fn brightness(&self) -> f32 {
        encoded(weigh(self.average))
    }

    /// `neutral` with a share of the backdrop's own hue, at `neutral`'s
    /// luminance, so ink and scrims belong to the picture.
    fn tinted(&self, neutral: [f32; 3], share: f32) -> [f32; 3] {
        let neutral = neutral.map(linear);
        // Averages of pale and hazy pictures are nearly grey; steepening brings their hue out.
        let brightest = self.average.iter().fold(0.0002_f32, |top, c| top.max(*c));
        let steep = self.average.map(|c| (c / brightest).powi(3));
        let (own, target) = (weigh(steep), weigh(neutral));
        let mut mixed = [0.0; 3];
        for ((out, n), a) in mixed.iter_mut().zip(neutral).zip(steep) {
            let hue = if brightest > 0.002 {
                a * target / own
            } else {
                n
            };
            *out = encoded((n * (1.0 - share) + hue * share).clamp(0.0, 1.0));
        }
        mixed
    }

    /// The luminances that dark and light ink over `area` (fractions of the
    /// output) must stand off from. `soft` is how much the blurred copy of the
    /// backdrop replaces the sharp one, which evens each cell out.
    fn range(&self, area: Rectangle, soft: f32) -> (f32, f32) {
        let span = |start: f32, length: f32, cells: usize| {
            let first = ((start * cells as f32).floor().max(0.0) as usize).min(cells - 1);
            let last = (((start + length) * cells as f32).ceil() as usize).clamp(first + 1, cells);
            first..last
        };
        let (mut low, mut high) = (Vec::new(), Vec::new());
        for row in span(area.y, area.height, ROWS) {
            for col in span(area.x, area.width, COLS) {
                let (a, b) = self.cells[row * COLS + col];
                let middle = (a + b) * 0.5;
                low.push(a + (middle - a) * soft);
                high.push(b + (middle - b) * soft);
            }
        }
        low.sort_by(f32::total_cmp);
        high.sort_by(f32::total_cmp);
        // One stray cell, such as a street lamp, does not decide for a line. Dark
        // ink ignores less: glass over a dark spot can only sink into it.
        let stray = |share: f32| ((low.len() - 1) as f32 * share).round() as usize;
        (low[stray(0.03)], high[high.len() - 1 - stray(0.10)])
    }
}

fn linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn encoded(light: f32) -> f32 {
    if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055 * light.powf(1.0 / 2.4) - 0.055
    }
}

fn weigh([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn luminance(rgb: [u8; 3]) -> f32 {
    weigh(rgb.map(|c| linear(f32::from(c) / 255.0)))
}

const PALE: [f32; 3] = [0.975, 0.978, 0.99];
const SLATE: [f32; 3] = [0.140, 0.180, 0.285];

/// How text on the bare backdrop is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Etch {
    pub fill: Color,
    /// Pale ink, for a dark backdrop.
    pub pale: bool,
    /// The colour of the soft scrim behind the text, its opacity in alpha.
    pub scrim: Color,
    /// High contrast: plain ink with a solid outline.
    pub outline: bool,
    /// How much of the scrim also follows the letters' own outline.
    pub halo: f32,
}

impl Etch {
    /// Ink for text over `area` (fractions of the output) of `tone` under
    /// `veil`, with the scrim that brings it to `target` contrast. Pale ink
    /// is kept unless it needs `lean` more scrim than dark ink would.
    pub(crate) fn over(
        tone: &Tone,
        area: Rectangle,
        soft: f32,
        veil: Veil,
        lean: f32,
        target: f32,
        high_contrast: bool,
    ) -> Self {
        let (low, high) = tone.range(area, soft);
        let end = if veil.white { 1.0 } else { 0.0 };
        let veiled = |l: f32| encoded(l) + (end - encoded(l)) * veil.opacity.clamp(0.0, 1.0);
        let (low, high) = (veiled(low), veiled(high));
        let (pale, slate) = if high_contrast {
            ([1.0; 3], [0.0; 3])
        } else {
            (tone.tinted(PALE, 0.10), tone.tinted(SLATE, 0.40))
        };
        // The backdrop's brightest value under pale ink, and darkest under slate.
        let ceiling = encoded((weigh(pale.map(linear)) + 0.05) / target - 0.05);
        let floor = encoded(((weigh(slate.map(linear)) + 0.05) * target - 0.05).min(1.0));
        let shade = tone.tinted([0.040, 0.070, 0.200], 0.3);
        let glow = tone.tinted([0.97, 0.975, 0.985], 0.2);
        let dark = weigh(shade);
        let under_pale = ((high - ceiling) / (high - dark).max(0.01)).clamp(0.0, 1.0);
        let bright = weigh(glow);
        let under_slate = ((floor - low) / (bright - low).max(0.01)).clamp(0.0, 1.0);
        let is_pale = under_pale <= under_slate + lean;
        let (ink, scrim, opacity) = if is_pale {
            (pale, shade, under_pale)
        } else {
            (slate, glow, under_slate)
        };
        let color = |[r, g, b]: [f32; 3], a: f32| Color::from_rgba(r, g, b, a);
        Self {
            fill: color(ink, 1.0),
            pale: is_pale,
            scrim: color(scrim, opacity.min(DENSEST)),
            outline: high_contrast,
            halo: 0.0,
        }
    }

    /// This ink on its way to `other`.
    pub(crate) fn toward(self, other: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            fill: Color {
                r: mix(self.fill.r, other.fill.r),
                g: mix(self.fill.g, other.fill.g),
                b: mix(self.fill.b, other.fill.b),
                a: mix(self.fill.a, other.fill.a),
            },
            scrim: self.scrim,
            // Gone early on, so that the moving text is not laid out many times a frame.
            halo: (1.0 - 6.0 * t).max(0.0),
            ..other
        }
    }

    pub(crate) fn faded(self, alpha: f32) -> Self {
        Self {
            fill: self.fill.scale_alpha(alpha),
            scrim: self.scrim.scale_alpha(alpha),
            ..self
        }
    }
}

/// The scrim of `etch` behind text that fills `bounds` on an output of `size`, in two parts
/// that add up to its opacity over the text. Most of it runs in from the nearer of the top and
/// bottom edges and fades out past the text, like dusk over the picture; the rest is a soft
/// shadow around the text. Neither has an edge to see.
pub(crate) fn scrim<'a, Message: 'a>(
    etch: Etch,
    bounds: Rectangle,
    size: iced::Size,
) -> Option<Element<'a, Message>> {
    if etch.scrim.a < 0.01 {
        return None;
    }
    let [dusk, shadow] = textures(etch.scrim);
    let top = bounds.center_y() < size.height * 0.5;
    let reach = if top {
        bounds.y + bounds.height
    } else {
        size.height - bounds.y
    };
    // The texture holds the fade twice, mirrored; the output shows one half of it.
    let half = (reach / HELD).max(reach + size.height * 0.45);
    let (width, height) = (bounds.width * 1.6 + 440.0, bounds.height * 3.0 + 260.0);
    let first = etch.scrim.a * 0.88;
    let layer = |handle: image::Handle, area: Rectangle, opacity: f32| {
        pin(image(handle)
            .width(area.width)
            .height(area.height)
            .content_fit(iced::ContentFit::Fill)
            .opacity(opacity))
        .x(area.x)
        .y(area.y)
    };
    Some(
        stack![
            layer(
                dusk,
                Rectangle {
                    x: 0.0,
                    y: if top { -half } else { size.height - half },
                    width: size.width,
                    height: half * 2.0,
                },
                first,
            ),
            layer(
                shadow,
                Rectangle {
                    x: bounds.center_x() - width * 0.5,
                    y: bounds.center_y() - height * 0.5,
                    width,
                    height,
                },
                (etch.scrim.a - first) / (1.0 - first),
            ),
        ]
        .into(),
    )
}

/// The scrim of `etch` as a soft shadow close around a line of text in `bounds`, which leaves
/// the rest of the picture alone.
pub(crate) fn shadow<'a, Message: 'a>(
    etch: Etch,
    bounds: Rectangle,
) -> Option<Element<'a, Message>> {
    if etch.scrim.a < 0.01 {
        return None;
    }
    let [_, shadow] = textures(etch.scrim);
    let (width, height) = (bounds.width * 1.06 + 60.0, bounds.height * 1.5 + 30.0);
    Some(
        pin(image(shadow)
            .width(width)
            .height(height)
            .content_fit(iced::ContentFit::Fill)
            // Denser, it would show as a patch on a plain sky; the letters' halo adds the rest.
            .opacity(etch.scrim.a.min(0.26)))
        .x(bounds.center_x() - width * 0.5)
        .y(bounds.center_y() - height * 0.5)
        .into(),
    )
}

/// The share of the dusk's reach that it covers evenly.
const HELD: f32 = 0.45;

/// The dusk and the shadow in `color`, opaque where they are densest.
fn textures(color: Color) -> [image::Handle; 2] {
    type Drawn = Vec<([u8; 3], [image::Handle; 2])>;
    const SIDE: u32 = 96;
    const STEPS: u32 = 256;
    static DRAWN: std::sync::Mutex<Drawn> = std::sync::Mutex::new(Vec::new());
    let key = [color.r, color.g, color.b].map(|c| (c * 255.0).round() as u8);
    let mut drawn = DRAWN.lock().expect("scrim cache");
    if let Some((_, handles)) = drawn.iter().find(|(color, _)| *color == key) {
        return handles.clone();
    }
    let from_middle = |i: u32, count: u32| ((i as f32 + 0.5) / count as f32 * 2.0 - 1.0).abs();
    let pixel = |distance: f32, held: f32| {
        let t = ((1.0 - distance) / (1.0 - held)).clamp(0.0, 1.0);
        let a = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        [key[0], key[1], key[2], (a * 255.0).round() as u8]
    };
    let handles = [
        image::Handle::from_rgba(
            1,
            STEPS,
            (0..STEPS)
                .flat_map(|row| pixel(from_middle(row, STEPS), HELD))
                .collect::<Vec<_>>(),
        ),
        image::Handle::from_rgba(
            SIDE,
            SIDE,
            (0..SIDE * SIDE)
                .flat_map(|i| {
                    let (x, y) = (from_middle(i % SIDE, SIDE), from_middle(i / SIDE, SIDE));
                    pixel(x.powi(3).hypot(y.powi(3)).cbrt(), 0.05)
                })
                .collect::<Vec<_>>(),
        ),
    ];
    if drawn.len() >= 8 {
        drawn.clear();
    }
    drawn.push((key, handles.clone()));
    handles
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
    let halo = (etch.scrim.a * 0.65).min(0.32) * etch.halo;
    if halo > 0.004 && !etch.outline {
        let around = Color {
            a: halo,
            ..etch.scrim
        };
        // The first layer only gives the stack its size.
        let mut layers = stack![line(Color::TRANSPARENT)];
        for step in 0..12_u8 {
            let (y, x) = (f32::from(step) * std::f32::consts::TAU / 12.0).sin_cos();
            let reach = if step % 2 == 0 { 3.0 } else { 1.5 };
            layers = layers.push(pin(line(around)).x(x * reach).y(y * reach));
        }
        return layers.push(line(etch.fill)).into();
    }
    if !etch.outline || size < 18.0 {
        // Thin caption strokes meet the contrast target without an outline.
        return line(etch.fill).into();
    }
    let edge = Color {
        a: etch.fill.a,
        ..if etch.pale {
            Color::BLACK
        } else {
            Color::WHITE
        }
    };
    let o = (size / 20.0).round().max(1.0);
    let pad = |x: f32, y: f32| at(o + x, o + y, edge);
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
}
