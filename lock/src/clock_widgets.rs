use crate::legibility::{Etch, etched};
use crate::ui::Message;
use enzui_core::semantics::{Role, Semantics};
use enzui_shell::i18n;
use enzui_shell::session_preferences::{ClockStyle, LockClock, LockLayout};
use enzui_widgets::{
    adaptive_glass::{AdaptiveGlass, GlassSilhouette, enz_adaptive_glass},
    semantics_container::SemanticsContainer,
};
use iced::{
    Alignment, Color, Element, Size,
    widget::{column, image},
};
use std::sync::Arc;

pub(crate) fn view(
    graphics: &Graphics,
    prefs: &LockClock,
    clock_24h: bool,
    width: f32,
    wake: f32,
    alpha: f32,
    stacked: bool,
    etch: Etch,
) -> Element<'static, Message> {
    // Dark ink means a light backdrop; the plain digits follow the date.
    let light = etch.fill.r < 0.5;
    let now = chrono::Local::now();
    let time = now
        .format(match (clock_24h, stacked) {
            (true, true) => "%H\n%M",
            (false, true) => "%I\n%M",
            (true, false) => "%H:%M",
            (false, false) => "%I:%M",
        })
        .to_string();
    let style = prefs.material().style();
    let font = enzui_shell::lock_fonts::font(
        prefs.font_family(),
        if etch.outline {
            prefs.weight.saturating_sub(100).clamp(400, 600)
        } else {
            prefs.weight.saturating_sub(200).clamp(300, 500)
        },
    );
    let mut face = column![]
        .align_x(Alignment::Center)
        .spacing(6.0 - 2.0 * wake)
        .width(width);
    if prefs.show_date {
        // Quantize font size to reuse shaped and rasterized glyphs during the rise.
        let size = date_size(width, wake, stacked);
        let short = width < size * 12.5;
        face = face.push(etched(
            i18n::clock_date(now.date_naive(), short),
            size,
            1.1,
            font,
            etch,
        ));
    }
    if prefs.show_time {
        let preset = glass_preset(style);
        let graphic = graphics.prepare(&time, prefs.font_family(), prefs.weight, preset.is_some());
        let fill = if light {
            Color::from_rgb8(8, 12, 20)
        } else {
            Color::from_rgb8(246, 244, 250)
        };
        let clock: Element<'static, Message> =
            if let (Some(preset), Some(silhouette)) = (preset, &graphic.silhouette) {
                let glass = enz_adaptive_glass(Arc::clone(silhouette), preset)
                    .width(width)
                    .alpha(alpha)
                    .fallback_color(fill);
                if light {
                    // Clear glass over a pale picture bends almost nothing into
                    // view; a faint slate cast under the lens gives the digits a
                    // body the glass refracts towards its rims.
                    iced::widget::stack![
                        image(graphic.simple_image(true))
                            .width(width)
                            .height(width / graphic.aspect)
                            .content_fit(iced::ContentFit::Fill)
                            .opacity(alpha * 0.20),
                        glass
                    ]
                    .into()
                } else {
                    glass.into()
                }
            } else {
                image(graphic.simple_image(light))
                    .width(width)
                    .height(width / graphic.aspect)
                    .content_fit(iced::ContentFit::Fill)
                    .opacity(alpha)
                    .into()
            };
        let spoken = i18n::time(&now, clock_24h);
        face = face.push(SemanticsContainer::leaf(
            clock,
            Semantics::new(Role::Label).label(spoken),
        ));
        if !clock_24h {
            face = face.push(etched(
                i18n::current().text(if chrono::Timelike::hour(&now) < 12 {
                    "enzui-time-am"
                } else {
                    "enzui-time-pm"
                }),
                13.0,
                1.2,
                font,
                etch,
            ));
        }
    }
    face.into()
}

pub(crate) fn date_size(clock_width: f32, wake: f32, stacked: bool) -> f32 {
    // Scale the text with the artwork to keep their proportions consistent across outputs.
    let ratio = if stacked { 0.078 } else { 0.025 };
    let size = (clock_width * ratio).clamp(14.0, 56.0) * (1.0 - 0.12 * wake);
    (size * 2.0).round() / 2.0
}

pub(crate) fn geometry(
    output: Size,
    prefs: &LockClock,
    wake: f32,
    keyboard: f32,
) -> (f32, f32, f32) {
    let size = (prefs.size.factor() / 0.18).sqrt();
    let wide = output.width >= 680.0;
    let stacked = prefs.stacked(output.width);
    let hero = if stacked {
        (output.height * 0.31 * size).min(output.width * 0.38)
    } else {
        (output.width * 0.80 * size).min(output.height * 1.40)
    };
    let hero = if prefs.layout == LockLayout::Corner && wide {
        hero.min(output.width * 0.50)
    } else {
        hero
    };
    let aspect = enzui_shell::lock_fonts::aspect(prefs.font_family(), prefs.weight, stacked);
    let hero = hero
        .max(100.0)
        .min(output.width - 40.0)
        .min(output.height * 0.48 * aspect);
    let small = if stacked {
        (hero * 0.80).min(output.height * 0.25)
    } else {
        (hero * 0.40).clamp(130.0, 340.0).min(output.width - 48.0)
    };
    let small = small.min(output.height * 0.32 * aspect);
    let width = hero + (small - hero) * wake;
    let center = match prefs.layout {
        LockLayout::Split if wide => output.width * 0.74,
        LockLayout::Corner if wide => output.width * (0.32 - 0.04 * wake),
        _ => output.width * 0.5,
    };
    let top = match prefs.layout {
        LockLayout::Split if wide => output.height * (0.13 + 0.04 * wake),
        LockLayout::Stacked => output.height * (0.10 - 0.08 * wake),
        LockLayout::Corner if wide => output.height * (0.18 - 0.08 * wake),
        _ => output.height * (0.265 - 0.205 * wake),
    };
    let left = center - width * 0.5;
    let compact = if wide {
        (small * 0.62).clamp(100.0, 190.0)
    } else {
        110.0
    };
    let compact = compact.min(output.height * 0.28 * aspect);
    let final_width = width + (compact - width) * keyboard;
    let final_center = if wide {
        24.0 + compact * 0.5
    } else {
        output.width * 0.5
    };
    (
        left + (final_center - compact * 0.5 - left) * keyboard,
        top + (18.0 - top) * keyboard,
        final_width,
    )
}

fn glass_preset(style: ClockStyle) -> Option<AdaptiveGlass> {
    match style {
        ClockStyle::Glass => Some(AdaptiveGlass::Clear),
        ClockStyle::FrostedGlass => Some(AdaptiveGlass::Frosted),
        _ => None,
    }
}

#[cfg(feature = "greeter-preview")]
pub(crate) fn probe(style: ClockStyle, width: f32) -> Element<'static, Message> {
    static PILL: std::sync::OnceLock<Arc<GlassSilhouette>> = std::sync::OnceLock::new();
    let silhouette = PILL.get_or_init(|| Arc::new(GlassSilhouette::from_svg(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 360 128'><rect x='1' y='1' width='358' height='126' rx='63' fill='white'/></svg>",
        360.0, 128.0,
    ).expect("comparison pill")));
    SemanticsContainer::leaf(
        enz_adaptive_glass(
            std::sync::Arc::clone(silhouette),
            glass_preset(style).unwrap_or(AdaptiveGlass::Clear),
        )
        .width(width)
        .fallback_color(Color::from_rgb8(235, 237, 245)),
        Semantics::new(Role::Image).label(enzui_shell::i18n::tr(
            "shell-comparison-pill-using-the-clock-lens",
        )),
    )
    .into()
}

struct Graphic {
    key: String,
    aspect: f32,
    silhouette: Option<Arc<GlassSilhouette>>,
    pending: Option<std::sync::mpsc::Receiver<GlassSilhouette>>,
    document: String,
    simple: std::sync::OnceLock<[image::Handle; 2]>,
}

impl Graphic {
    fn simple_image(&self, light: bool) -> image::Handle {
        self.simple.get_or_init(|| {
            let aspect = self.aspect;
            let width = 1536.0_f32
                .min(1536.0 * aspect)
                .min((480_000.0 * aspect).sqrt())
                .floor()
                .max(1.0) as u32;
            let height = (width as f32 / aspect).ceil() as u32;
            let tree =
                resvg::usvg::Tree::from_str(&self.document, &resvg::usvg::Options::default())
                    .expect("clock vector");
            let mut pixels = resvg::tiny_skia::Pixmap::new(width, height).expect("clock texture");
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(
                    width as f32 / tree.size().width(),
                    height as f32 / tree.size().height(),
                ),
                &mut pixels.as_mut(),
            );
            [[246, 244, 250], [8, 12, 20]].map(|[r, g, b]| {
                image::Handle::from_rgba(
                    width,
                    height,
                    pixels
                        .pixels()
                        .iter()
                        .flat_map(|p| [r, g, b, p.alpha()])
                        .collect::<Vec<_>>(),
                )
            })
        })[usize::from(light)]
        .clone()
    }
}

/// Keep the clock visible as a plain image until its glass is ready. Each
/// graphic owns its receiver, so a late reply cannot replace newer digits.
#[derive(Default)]
pub(crate) struct Graphics(std::cell::RefCell<Option<Graphic>>);

impl Graphics {
    pub(crate) fn pending(&self) -> bool {
        self.0
            .borrow()
            .as_ref()
            .is_some_and(|graphic| graphic.pending.is_some())
    }

    pub(crate) fn tick(&mut self) -> bool {
        let Some(graphic) = self.0.get_mut() else {
            return false;
        };
        let Some(receiver) = &graphic.pending else {
            return false;
        };
        match receiver.try_recv() {
            Ok(value) => graphic.silhouette = Some(Arc::new(value)),
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
        graphic.pending = None;
        true
    }

    fn prepare(
        &self,
        time: &str,
        family: &str,
        weight: u16,
        glass: bool,
    ) -> std::cell::Ref<'_, Graphic> {
        let key = format!("{family}/{weight}/{time}/{glass}");
        let mut cache = self.0.borrow_mut();
        if cache.as_ref().is_none_or(|graphic| graphic.key != key) {
            let (paths, width, height) = enzui_shell::lock_fonts::outlines(family, weight, time)
                .or_else(|| enzui_shell::lock_fonts::outlines("Fredoka", 600, time))
                .expect("bundled numeral outlines");
            let document = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {width} {height}'><g fill='white'>{paths}</g></svg>"
            );
            let pending = glass.then(|| {
                let (sender, receiver) = std::sync::mpsc::channel();
                let svg = document.clone();
                let _ = std::thread::Builder::new().spawn(move || {
                    if let Ok(value) = GlassSilhouette::from_svg(&svg, width, height) {
                        let _ = sender.send(value);
                    }
                });
                receiver
            });
            *cache = Some(Graphic {
                key,
                aspect: width / height,
                pending,
                silhouette: None,
                document,
                simple: std::sync::OnceLock::new(),
            });
        }
        drop(cache);
        std::cell::Ref::map(self.0.borrow(), |cache| {
            cache.as_ref().expect("prepared clock")
        })
    }
}

#[cfg(test)]
mod date_tests {
    #[test]
    fn plain_digits_skip_glass_and_replacing_digits_drops_the_old_reply() {
        let mut graphics = super::Graphics::default();
        assert!(
            graphics
                .prepare("12:30", "Fredoka", 600, true)
                .pending
                .is_some()
        );
        let next = graphics.prepare("12:31", "Fredoka", 600, false);
        assert!(next.silhouette.is_none() && next.pending.is_none());
        drop(next);
        assert!(!graphics.tick());
    }

    #[test]
    fn glass_completion_requests_one_last_frame() {
        let mut graphics = super::Graphics::default();
        drop(graphics.prepare("12:30", "Fredoka", 600, true));
        let current = graphics.0.get_mut().as_mut().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        current.pending = Some(receiver);
        assert!(!graphics.tick());
        assert!(graphics.pending());
        sender
            .send(super::GlassSilhouette::from_alpha(2, 2, &[255; 4]))
            .unwrap();
        assert!(graphics.tick());
        assert!(!graphics.tick());
        assert!(
            graphics
                .prepare("12:30", "Fredoka", 600, true)
                .silhouette
                .is_some()
        );
    }

    #[test]
    fn idle_date_scales_with_the_clock_on_mixed_dpi_outputs() {
        let first = super::date_size(960.0, 0.0, false) * 1.5;
        let second = super::date_size(1440.0, 0.0, false);
        assert!((first - second).abs() <= 0.5);
    }
}
