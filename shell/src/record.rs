//! A record that turns while music plays, for a track without a picture.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Layout, Shell, Widget, layout, mouse, renderer};
use iced::widget::svg::{Handle, Svg};
use iced::{Element, Event, Length, Radians, Rectangle, Rotation, Size, window};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const TURN: Duration = Duration::from_secs(12);
/// How far the rim moves from one frame to the next, in logical pixels.
const STEP: f32 = 0.8;

static DISC: LazyLock<Handle> =
    LazyLock::new(|| Handle::from_memory(include_bytes!("../../assets/icons/record.svg")));
// Turned drawings are not smoothed, so only the faint shine turns.
static SHINE: LazyLock<Handle> =
    LazyLock::new(|| Handle::from_memory(include_bytes!("../../assets/icons/record-shine.svg")));

/// A record as wide as `size`, turning while `turning`.
pub fn record<'a, Message: 'a>(size: f32, turning: bool) -> Element<'a, Message> {
    Element::new(Record {
        child: Svg::new(DISC.clone()).width(size).height(size).into(),
        size,
        turning,
    })
}

struct Record<'a, Message> {
    child: Element<'a, Message>,
    size: f32,
    turning: bool,
}

#[derive(Default)]
struct State {
    turned: f32,
    frame: Option<Instant>,
}

fn frame_time(size: f32) -> Duration {
    TURN.mul_f32(STEP / (std::f32::consts::PI * size.max(1.0)))
        .clamp(Duration::from_millis(33), Duration::from_millis(160))
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Record<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.child));
    }

    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::pass_through(tree, 0);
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
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return;
        };
        let state = tree.state.downcast_mut::<State>();
        if !self.turning {
            state.frame = None;
            return;
        }
        let step = frame_time(self.size);
        let since = state
            .frame
            .map_or(Duration::ZERO, |frame| now.saturating_duration_since(frame));
        // Out of sight the record gets no frames, and goes on from where it was.
        state.turned += since.min(step * 2).as_secs_f32() / TURN.as_secs_f32();
        state.turned %= 1.0;
        state.frame = Some(*now);
        shell.request_redraw_at(*now + step);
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
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let turned = tree.state.downcast_ref::<State>().turned;
        let shine = Svg::new(SHINE.clone())
            .width(self.size)
            .height(self.size)
            .rotation(Rotation::Floating(Radians(turned * std::f32::consts::TAU)));
        Widget::<Message, iced::Theme, iced::Renderer>::draw(
            &shine,
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}
