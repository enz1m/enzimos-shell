//! Window decoration in logical pixels, independent of thumbnail scale.
use super::{Element, Length, Message};
use enzimos_shell::desktop_preferences::{BorderColor, CompositorPreferences};
use enzimos_shell::theme_palette::rgb;
use iced::advanced::{
    Layout, Renderer as _, Shell, Widget, layout, renderer,
    widget::{Tree, tree},
};
use iced::{Border, Color, Event, Rectangle, Size, mouse, window};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Outline {
    active: Color,
    inactive: Color,
    pub(super) width: f32,
    duration: f32,
}

impl Outline {
    pub(super) fn new(
        p: &CompositorPreferences,
        accent: Color,
        floating: bool,
        reduced: bool,
    ) -> Self {
        // Keep in sync with enzui_window_border_colors in desktop-preferences.lua.
        let mut active = match BorderColor::from_value(p.border_color.into()) {
            BorderColor::Automatic if !floating => accent,
            BorderColor::Automatic | BorderColor::Neutral => rgb(0x92969d),
            BorderColor::Accent => accent,
            BorderColor::White => Color::WHITE,
            BorderColor::Custom => rgb(p.border_custom),
        };
        let opacity = |percent: u8| (f32::from(percent) * 2.55).round() / 255.0;
        active.a = opacity(p.border_opacity);
        Self {
            active,
            inactive: Color {
                a: opacity(p.border_inactive_opacity),
                ..rgb(0x55585d)
            },
            width: f32::from(p.border_size),
            duration: if reduced || !p.animations {
                0.0
            } else {
                0.3 * enzimos_shell::motion::duration_factor(p.animation_rate)
            },
        }
    }

    pub(super) fn layer<'a>(self, selected: bool, radius: f32, inset: f32) -> Element<'a, Message> {
        Element::new(Ring {
            outline: self,
            selected,
            radius,
            inset,
        })
    }
}

// desktop-ease is a parametric cubic; solve x before sampling y.
fn ease(t: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        return t.clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..14 {
        let u = (lo + hi) * 0.5;
        if u * u * u + 0.6 * u * (1.0 - u) < t {
            lo = u;
        } else {
            hi = u;
        }
    }
    let u = (lo + hi) * 0.5;
    2.4 * u * (1.0 - u).powi(2) + 3.0 * u * u * (1.0 - u) + u * u * u
}

struct Ring {
    outline: Outline,
    selected: bool,
    radius: f32,
    inset: f32,
}
struct Fade {
    from: f32,
    to: f32,
    start: Instant,
}
impl Fade {
    fn value(&self, at: Instant, duration: f32) -> f32 {
        if duration <= 0.0 {
            return self.to;
        }
        self.from
            + (self.to - self.from)
                * ease(at.saturating_duration_since(self.start).as_secs_f32() / duration)
    }
}
impl Widget<Message, iced::Theme, iced::Renderer> for Ring {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Fade>()
    }
    fn state(&self) -> tree::State {
        let to = f32::from(self.selected);
        tree::State::new(Fade {
            from: to,
            to,
            start: Instant::now(),
        })
    }
    fn diff(&mut self, tree: &mut Tree) {
        let fade = tree.state.downcast_mut::<Fade>();
        let to = f32::from(self.selected);
        if fade.to != to {
            let now = Instant::now();
            *fade = Fade {
                from: fade.value(now, self.outline.duration),
                to,
                start: now,
            };
        }
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn layout(&mut self, tree: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) {
        tree.size = limits.max();
    }
    fn frame_interest(&self, tree: &Tree) -> bool {
        let fade = tree.state.downcast_ref::<Fade>();
        fade.from != fade.to && self.outline.duration > 0.0
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _: Layout,
        _: mouse::Cursor,
        _: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(at)) = event {
            let fade = tree.state.downcast_mut::<Fade>();
            if fade.value(*at, self.outline.duration) != fade.to {
                shell.request_redraw();
            } else {
                fade.from = fade.to;
            }
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let outline = self.outline;
        if outline.width <= 0.0 {
            return;
        }
        let t = tree
            .state
            .downcast_ref::<Fade>()
            .value(Instant::now(), outline.duration);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let (a, b) = (outline.inactive, outline.active);
        let color = Color::from_rgba(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), mix(a.a, b.a));
        let bounds = layout.bounds().shrink(self.inset - outline.width);
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    radius: (self.radius + outline.width).into(),
                    width: outline.width,
                    color,
                },
                ..Default::default()
            },
            Color::TRANSPARENT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_border_tracks_window_mode_and_motion() {
        let mut p = CompositorPreferences::default();
        let accent = rgb(0x007aff);
        let floating = Outline::new(&p, accent, true, false);
        assert_eq!(
            floating.active,
            Color {
                a: 204.0 / 255.0,
                ..rgb(0x92969d)
            }
        );
        assert_eq!(floating.width, 2.0);
        let tiled = Outline::new(&p, accent, false, true);
        assert_eq!(tiled.active.r, accent.r);
        assert_eq!(tiled.duration, 0.0);
        p.border_size = 0;
        p.border_color = 4;
        p.border_custom = 0x8c1234;
        let custom = Outline::new(&p, accent, true, false);
        assert_eq!(custom.active.r, rgb(0x8c1234).r);
        assert_eq!(custom.width, 0.0);
        assert!((ease(0.275) - 0.8).abs() < 0.001);
    }
}
