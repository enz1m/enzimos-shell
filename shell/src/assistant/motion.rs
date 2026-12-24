//! The moving parts of the Assistant's button: words that roll and a star that
//! turns. Both draw only while they move.

use enzui_widgets::text::enz_text;
use iced::advanced::{
    Renderer as _, Shell, Widget,
    layout::{self, Layout},
    renderer,
    svg::{Handle, Renderer as _, Svg},
    widget::{Tree, tree},
};
use iced::alignment::Horizontal;
use iced::font::Weight;
use iced::time::{Duration, Instant};
use iced::{Color, Element, Event, Length, Radians, Rectangle, Size, Vector, mouse};
use std::sync::LazyLock;

/// How long new words take to roll in.
const ROLL: f32 = 0.32;
/// The star rests, turns once a while and rests again; in seconds.
const FIRST_TURN: f32 = 1.2;
const TURN_EVERY: f32 = 4.0;
const TURN: f32 = 1.2;

/// One line of [`Words`].
#[derive(Clone, Debug)]
pub(super) struct Line {
    pub text: String,
    pub size: f32,
    pub weight: Weight,
    pub color: Color,
}

/// Lines beside an icon. New ones roll in from below while the old ones leave.
pub(super) struct Words<'a, Message> {
    lines: Vec<Line>,
    /// New lines, old lines, and lines that only hold their width.
    parts: [Element<'a, Message>; 3],
    height: f32,
    limit: f32,
    travel: f32,
    /// The side of the icon, which the words keep to.
    side: Horizontal,
    still: bool,
}

struct Roll {
    lines: Vec<Line>,
    old: Vec<Line>,
    progress: f32,
    started: Option<Instant>,
    /// The room a growing button gives the words so far.
    room: f32,
}

fn same(a: &[Line], b: &[Line]) -> bool {
    a.iter()
        .map(|line| &line.text)
        .eq(b.iter().map(|line| &line.text))
}

fn stacked<'a, Message: 'a>(lines: &[Line], limit: f32) -> Element<'a, Message> {
    iced::widget::Column::with_children(lines.iter().map(|line| {
        enz_text(line.text.clone())
            .size_px(line.size)
            .weight(line.weight)
            .color(line.color)
            .single_line_elided()
            .text_max_width(limit)
            .into_element()
    }))
    .spacing(2)
    .into()
}

impl<'a, Message: 'a> Words<'a, Message> {
    pub(super) fn new(lines: Vec<Line>, side: Horizontal, height: f32, limit: f32) -> Self {
        Self {
            parts: [
                stacked(&lines, limit),
                stacked(&[], limit),
                stacked(&[], limit),
            ],
            lines,
            height,
            limit,
            travel: height * 0.7,
            side,
            still: false,
        }
    }
    /// Keeps the width these lines would take as well.
    pub(super) fn room_for(mut self, lines: &[Line]) -> Self {
        self.parts[2] = stacked(lines, self.limit);
        self
    }
    /// Changes words at once.
    pub(super) fn still(mut self, still: bool) -> Self {
        self.still = still;
        self
    }
}

impl<'a, Message: 'a> Widget<Message, iced::Theme, iced::Renderer> for Words<'a, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Fixed(self.height))
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Roll>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Roll {
            lines: self.lines.clone(),
            old: Vec::new(),
            progress: 1.0,
            started: None,
            room: 0.0,
        })
    }
    fn diff(&mut self, tree: &mut Tree) {
        let roll = tree.state.downcast_mut::<Roll>();
        let before = std::mem::replace(&mut roll.lines, self.lines.clone());
        if self.still {
            roll.progress = 1.0;
        } else if !same(&before, &self.lines) && roll.progress >= 0.5 {
            // Words that only just began to roll in give way without a new roll.
            roll.old = before;
            roll.progress = 0.0;
            roll.started = None;
        }
        if roll.progress < 1.0 {
            self.parts[1] = stacked(&roll.old, self.limit);
        }
        tree.diff_children(&mut self.parts);
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        // The words keep their own width while the button is still growing.
        let own = layout::Limits::new(Size::ZERO, Size::new(self.limit, self.height));
        for (part, tree) in self.parts.iter_mut().zip(&mut tree.children) {
            part.as_widget_mut().layout(tree, renderer, &own);
        }
        let room = limits.max().width;
        let width = tree.children[0]
            .size
            .width
            .max(tree.children[2].size.width)
            .min(room);
        for part in &mut tree.children {
            part.translation = Vector::new(
                if self.side == Horizontal::Right {
                    width - part.size.width
                } else {
                    0.0
                },
                ((self.height - part.size.height) / 2.0).round(),
            );
        }
        tree.state.downcast_mut::<Roll>().room = room;
        tree.size = Size::new(width, self.height);
    }
    fn frame_interest(&self, tree: &Tree) -> bool {
        tree.state.downcast_ref::<Roll>().progress < 1.0
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _layout: Layout,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let roll = tree.state.downcast_mut::<Roll>();
        if let Event::Window(iced::window::Event::RedrawRequested(at)) = event
            && roll.progress < 1.0
        {
            let started = *roll.started.get_or_insert(*at);
            roll.progress = (at.saturating_duration_since(started).as_secs_f32() / ROLL).min(1.0);
            shell.request_redraw();
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let roll = tree.state.downcast_ref::<Roll>();
        let bounds = layout.bounds();
        let part = |renderer: &mut iced::Renderer, index: usize, viewport: &Rectangle| {
            self.parts[index].as_widget().draw(
                &tree.children[index],
                renderer,
                theme,
                style,
                layout.child(&tree.children, index),
                cursor,
                viewport,
            );
        };
        if roll.progress >= 1.0 && tree.children[0].size.width <= bounds.width {
            part(renderer, 0, viewport);
            return;
        }
        let clip = Rectangle {
            x: if self.side == Horizontal::Right {
                bounds.x + bounds.width - roll.room
            } else {
                bounds.x
            },
            width: roll.room,
            ..bounds
        };
        let left = (1.0 - roll.progress).powi(3);
        let rolled = [(0, 1.0 - left, left), (1, left, left - 1.0)];
        for (index, alpha, offset) in rolled.into_iter().filter(|(_, alpha, _)| *alpha > 0.0) {
            let offset = Vector::new(0.0, self.travel * offset);
            renderer.with_layer_alpha(clip, alpha, |renderer| {
                renderer.with_translation(offset, |renderer| {
                    part(renderer, index, &(clip - offset));
                });
            });
        }
    }
}

impl<'a, Message: 'a> From<Words<'a, Message>> for Element<'a, Message> {
    fn from(words: Words<'a, Message>) -> Self {
        Element::new(words)
    }
}

const ART: f32 = 24.0;
/// The middle of the star in the icon, which its dot goes around.
const MIDDLE: f32 = 11.0;
const DOT: f32 = 2.0;
/// From the star's middle to the dot's, on both axes.
const ORBIT: f32 = 8.5;

static ICON: LazyLock<Handle> = LazyLock::new(|| {
    Handle::from_memory(
        star_art(
            0,
            r#"<circle cx="19.5" cy="19.5" r="2" fill="currentColor"/>"#,
        )
        .into_bytes(),
    )
});
/// The star alone, in the middle of its picture.
static STAR: LazyLock<Handle> =
    LazyLock::new(|| Handle::from_memory(star_art(-1, "").into_bytes()));

fn star_art(from: i32, dot: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="{from} {from} 24 24"><path d="M11 2.5C11.6 7.6 14.4 10.4 19.5 11C14.4 11.6 11.6 14.4 11 19.5C10.4 14.4 7.6 11.6 2.5 11C7.6 10.4 10.4 7.6 11 2.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>{dot}</svg>"#
    )
}

/// The Assistant's star. While it works, the star makes a slow quarter turn
/// every few seconds and its dot goes around it.
#[derive(Clone, Copy)]
pub(crate) struct Star {
    size: f32,
    color: Color,
    turning: bool,
}

impl Star {
    pub(crate) fn new(size: f32, color: Color) -> Self {
        Self {
            size,
            color,
            turning: false,
        }
    }
    pub(crate) fn turning(mut self, turning: bool) -> Self {
        self.turning = turning;
        self
    }
}

#[derive(Default)]
struct Turn {
    started: Option<Instant>,
    /// How far the current quarter turn is; zero at rest.
    progress: f32,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Star {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Turn>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Turn::default())
    }
    fn diff(&mut self, tree: &mut Tree) {
        if !self.turning {
            *tree.state.downcast_mut::<Turn>() = Turn::default();
        }
    }
    fn layout(&mut self, tree: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) {
        tree.size = limits.resolve(self.size, self.size, Size::ZERO);
    }
    fn frame_interest(&self, _: &Tree) -> bool {
        self.turning
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _layout: Layout,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let Event::Window(iced::window::Event::RedrawRequested(at)) = event else {
            return;
        };
        if !self.turning {
            return;
        }
        let turn = tree.state.downcast_mut::<Turn>();
        let started = *turn.started.get_or_insert(*at);
        let since = at.saturating_duration_since(started).as_secs_f32() - FIRST_TURN;
        let into = since.max(0.0) % TURN_EVERY;
        let before = turn.progress;
        turn.progress = if since >= 0.0 && into < TURN {
            let t = into / TURN;
            if t < 0.5 {
                4.0 * t.powi(3)
            } else {
                1.0 - (2.0 - 2.0 * t).powi(3) / 2.0
            }
        } else {
            0.0
        };
        if since >= 0.0 && into < TURN {
            shell.request_redraw();
        } else {
            if before > 0.0 {
                shell.request_redraw();
            }
            let next = if since < 0.0 {
                -since
            } else {
                TURN_EVERY - into
            };
            shell.schedule_redraw_at(*at + Duration::from_secs_f32(next));
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let progress = tree.state.downcast_ref::<Turn>().progress;
        if progress <= 0.0 {
            renderer.draw_svg(Svg::new(ICON.clone()).color(self.color), bounds, *viewport);
            return;
        }
        let unit = self.size / ART;
        let middle = bounds.position() + Vector::new(MIDDLE * unit, MIDDLE * unit);
        let around = |x: f32, y: f32, size: f32| {
            Rectangle::new(
                iced::Point::new(x - size / 2.0, y - size / 2.0),
                Size::new(size, size),
            )
        };
        let shrunk = 1.0 - 0.16 * (progress * std::f32::consts::PI).sin();
        renderer.draw_svg(
            Svg::new(STAR.clone())
                .color(self.color)
                .rotation(Radians(progress * std::f32::consts::FRAC_PI_2)),
            around(middle.x, middle.y, self.size * shrunk),
            *viewport,
        );
        let (sin, cos) = (progress * std::f32::consts::TAU).sin_cos();
        let orbit = ORBIT * unit;
        renderer.fill_quad(
            renderer::Quad {
                bounds: around(
                    middle.x + orbit * (cos - sin),
                    middle.y + orbit * (cos + sin),
                    2.0 * DOT * unit,
                ),
                border: iced::border::rounded(DOT * unit),
                ..renderer::Quad::default()
            },
            self.color,
        );
    }
}

impl<'a, Message: 'a> From<Star> for Element<'a, Message> {
    fn from(star: Star) -> Self {
        Element::new(star)
    }
}
