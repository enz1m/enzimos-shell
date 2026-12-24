//! Secondary activation for a pressable surface: a held press or the context-menu key.
//!
//! A primary-button or touch press that stays within [`MOVE_TOLERANCE`] for
//! [`HOLD`] publishes the secondary message, and the release that follows is
//! withheld from the child so its primary action does not also run. A finger that
//! travels further runs neither. While a press is held, the surface darkens
//! gradually toward the threshold. [`SecondaryPress::on_hold`] gives the held
//! press an action of its own. The Menu
//! key or Shift+F10 publishes the same message while a button inside the child
//! has keyboard focus. Right-click and the assistive-technology action are left
//! to [`enzui_widgets::context_target`].

use enzui_widgets::focus_button::any_focused_in;
use iced::advanced::layout::Measure as _;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Size, Vector, keyboard, touch, window,
};
use std::time::{Duration, Instant};

/// How long a press must be held to count as a secondary activation.
pub const HOLD: Duration = Duration::from_millis(500);
/// How far a held press may travel before it becomes a drag or scroll instead.
pub const MOVE_TOLERANCE: f32 = 8.0;
// A quick tap must not flash the feedback.
const FEEDBACK_DELAY: Duration = Duration::from_millis(120);
const FEEDBACK_ALPHA: f32 = 0.10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Mouse,
    Finger(touch::Finger),
}

#[derive(Clone, Copy, Debug)]
struct Press {
    source: Source,
    origin: Point,
    start: Instant,
}

#[derive(Debug, Default)]
struct State {
    press: Option<Press>,
    // Overlay traversal supplies the content-to-window correction missing from update.
    translation: Vector,
    // This press fired a held action or became a scroll; its release is withheld.
    spent: Option<Source>,
    feedback: f32,
}

/// Wrap `child` so a held press or the context-menu key publishes `on_secondary`.
///
/// The callback receives logical window coordinates: the press point, or the
/// frame centre for the key. `None` leaves the child unchanged. The hold is
/// measured from presented frames, so it fires on the first frame at or after
/// [`HOLD`].
pub fn secondary_press<'a, Message: 'a>(
    child: impl Into<Element<'a, Message>>,
    on_secondary: Option<impl Fn(Point) -> Message + 'a>,
) -> SecondaryPress<'a, Message> {
    SecondaryPress {
        child: child.into(),
        on_secondary: on_secondary.map(|f| Box::new(f) as Box<dyn Fn(Point) -> Message + 'a>),
        on_hold: None,
        hold: true,
        radius: 0.0,
        ink: Color::BLACK,
        reduced_motion: false,
    }
}

/// Builder returned by [`secondary_press`].
#[must_use]
pub struct SecondaryPress<'a, Message> {
    child: Element<'a, Message>,
    on_secondary: Option<Box<dyn Fn(Point) -> Message + 'a>>,
    on_hold: Option<Option<Box<dyn Fn() -> Message + 'a>>>,
    hold: bool,
    radius: f32,
    ink: Color,
    reduced_motion: bool,
}

impl<'a, Message> SecondaryPress<'a, Message> {
    /// Publish `message` for a held press instead of the secondary message.
    /// `None` leaves a held press to the child, as an ordinary click.
    pub fn on_hold(mut self, message: Option<Message>) -> Self
    where
        Message: Clone + 'a,
    {
        self.on_hold = Some(
            message
                .map(|message| Box::new(move || message.clone()) as Box<dyn Fn() -> Message + 'a>),
        );
        self
    }

    fn holds(&self) -> bool {
        match &self.on_hold {
            Some(on_hold) => on_hold.is_some(),
            None => self.on_secondary.is_some(),
        }
    }

    fn held(&self, at: Point) -> Option<Message> {
        match &self.on_hold {
            Some(on_hold) => on_hold.as_ref().map(|publish| publish()),
            None => self.on_secondary.as_ref().map(|publish| publish(at)),
        }
    }

    /// Accept held presses; defaults to true. False keeps only the keyboard path,
    /// for a surface whose child already uses a held press, such as a slider.
    pub fn hold(mut self, hold: bool) -> Self {
        self.hold = hold;
        self
    }

    /// The held-press feedback's ink and corner radius.
    pub fn feedback(mut self, ink: Color, radius: f32) -> Self {
        self.ink = ink;
        self.radius = radius;
        self
    }

    /// Show the held-press feedback at once rather than ramping it.
    pub fn reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }

    fn progress(&self, elapsed: Duration) -> f32 {
        if elapsed < FEEDBACK_DELAY {
            0.0
        } else if self.reduced_motion {
            1.0
        } else {
            ((elapsed - FEEDBACK_DELAY).as_secs_f32() / (HOLD - FEEDBACK_DELAY).as_secs_f32())
                .clamp(0.0, 1.0)
        }
    }
}

fn is_menu_key(key: &keyboard::Key, modifiers: keyboard::Modifiers) -> bool {
    use keyboard::key::Named;
    matches!(key, keyboard::Key::Named(Named::ContextMenu))
        || (matches!(key, keyboard::Key::Named(Named::F10)) && modifiers.shift())
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for SecondaryPress<'_, Message> {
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

    fn is_void(&self) -> bool {
        self.child.as_widget().is_void()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        let size = self.size();
        layout::frame(limits, size, |limits| {
            self.child
                .as_widget_mut()
                .measure(&mut tree.children[0], renderer, limits)
        })
        .apply(tree);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let layout = child_layout(layout, tree);
        self.child.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            viewport,
            renderer,
            operation,
        );
    }

    fn frame_interest(&self, tree: &Tree) -> bool {
        (self.holds() && tree.state.downcast_ref::<State>().press.is_some())
            || enzui_widgets::frame_routing::interest_opaque(tree)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let layout = child_layout(layout, tree);
        let enabled = self.on_secondary.is_some() || self.holds();
        let captured = shell.is_event_captured();
        let state = tree.state.downcast_mut::<State>();
        let mut withheld = None;
        match event {
            Event::Window(window::Event::Unfocused) => {
                state.press = None;
                state.spent = None;
                state.feedback = 0.0;
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if enabled && self.hold && !captured =>
            {
                state.spent = None;
                state.press = cursor
                    .position_over(bounds)
                    .filter(|point| viewport.contains(*point))
                    .map(|origin| Press {
                        source: Source::Mouse,
                        origin,
                        start: Instant::now(),
                    });
            }
            Event::Touch(touch::Event::FingerPressed { id, position })
                if enabled
                    && self.hold
                    && !captured
                    && state.press.is_none()
                    && bounds.contains(*position)
                    && viewport.contains(*position) =>
            {
                state.spent = None;
                state.press = Some(Press {
                    source: Source::Finger(*id),
                    origin: *position,
                    start: Instant::now(),
                });
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if state.press.is_some_and(|press| {
                    press.source == Source::Mouse
                        && press.origin.distance(*position) > MOVE_TOLERANCE
                }) {
                    state.press = None;
                    state.feedback = 0.0;
                    shell.request_redraw();
                }
            }
            Event::Touch(touch::Event::FingerMoved { id, position }) => {
                if state.press.is_some_and(|press| {
                    press.source == Source::Finger(*id)
                        && press.origin.distance(*position) > MOVE_TOLERANCE
                }) {
                    state.press = None;
                    state.spent = Some(Source::Finger(*id));
                    state.feedback = 0.0;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state
                    .press
                    .is_some_and(|press| press.source == Source::Mouse)
                {
                    state.press = None;
                    state.feedback = 0.0;
                    shell.request_redraw();
                }
                if state.spent == Some(Source::Mouse) {
                    state.spent = None;
                    withheld = Some((event.clone(), mouse::Cursor::Unavailable));
                }
            }
            Event::Touch(
                touch::Event::FingerLifted { id, position }
                | touch::Event::FingerLost { id, position },
            ) => {
                if state
                    .press
                    .is_some_and(|press| press.source == Source::Finger(*id))
                {
                    state.press = None;
                    state.feedback = 0.0;
                    shell.request_redraw();
                }
                if state.spent == Some(Source::Finger(*id)) {
                    state.spent = None;
                    withheld = Some((
                        Event::Touch(touch::Event::FingerLost {
                            id: *id,
                            position: *position,
                        }),
                        cursor,
                    ));
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) if self.holds() => {
                if let Some(press) = state.press {
                    let elapsed = now.saturating_duration_since(press.start);
                    if elapsed >= HOLD {
                        state.press = None;
                        state.feedback = 0.0;
                        state.spent = Some(press.source);
                        if let Some(message) = self.held(press.origin + state.translation) {
                            shell.publish(message);
                        }
                        shell.request_redraw();
                    } else {
                        state.feedback = self.progress(elapsed);
                        if self.reduced_motion && elapsed < FEEDBACK_DELAY {
                            shell.request_redraw_at(press.start + FEEDBACK_DELAY);
                        } else if self.reduced_motion {
                            shell.request_redraw_at(press.start + HOLD);
                        } else {
                            shell.request_redraw();
                        }
                    }
                }
            }
            _ => {}
        }

        if let Some((event, cursor)) = withheld {
            self.child.as_widget_mut().update(
                &mut tree.children[0],
                &event,
                layout,
                cursor,
                renderer,
                shell,
                viewport,
            );
            enzui_widgets::frame_routing::refresh_opaque_child(&self.child, tree, 0);
            shell.capture_event();
            return;
        }

        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                | Event::Touch(touch::Event::FingerPressed { .. })
        ) && self.holds()
            && tree.state.downcast_ref::<State>().press.is_some()
        {
            shell.request_redraw();
        }

        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );
        enzui_widgets::frame_routing::refresh_opaque_child(&self.child, tree, 0);

        if let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event
            && !shell.is_event_captured()
            && is_menu_key(key, *modifiers)
            && any_focused_in(&tree.children[0])
            && let Some(on_secondary) = &self.on_secondary
        {
            let translation = tree.state.downcast_ref::<State>().translation;
            shell.publish(on_secondary(bounds.center() + translation));
            shell.capture_event();
        }
    }

    fn update_frame(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if tree.state.downcast_ref::<State>().press.is_some() {
            self.update(tree, event, layout, cursor, renderer, shell, viewport);
        } else {
            let layout = child_layout(layout, tree);
            enzui_widgets::frame_routing::forward_frame_opaque(
                &mut self.child,
                tree,
                0,
                event,
                layout,
                cursor,
                renderer,
                shell,
                viewport,
            );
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
        let bounds = layout.bounds();
        let layout = child_layout(layout, tree);
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let feedback = tree.state.downcast_ref::<State>().feedback;
        if feedback > 0.0 {
            use iced::advanced::Renderer as _;
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: iced::Border {
                        radius: self.radius.into(),
                        ..iced::Border::default()
                    },
                    ..renderer::Quad::default()
                },
                Color {
                    a: self.ink.a * FEEDBACK_ALPHA * feedback,
                    ..self.ink
                },
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let layout = child_layout(layout, tree);
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        tree.state.downcast_mut::<State>().translation = translation;
        let layout = child_layout(layout, tree);
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
            window,
        )
    }
}

impl<'a, Message: 'a> From<SecondaryPress<'a, Message>> for Element<'a, Message> {
    fn from(widget: SecondaryPress<'a, Message>) -> Self {
        Element::new(widget)
    }
}

// Cached layouts may lag the frame; fall back to the wrapper layout until reconciliation.
fn child_layout(layout: Layout, tree: &Tree) -> Layout {
    layout.children(&tree.children).next().unwrap_or(layout)
}
