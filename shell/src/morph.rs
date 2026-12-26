//! A surface that changes size inside a larger window.

use enzui_theme::EnzTheme;
use iced::advanced::{
    Shell, Widget,
    layout::{self, Layout},
    overlay, renderer,
    widget::{self, Operation, Tree},
};
use iced::alignment::Horizontal;
use iced::time::Instant;
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};
use std::time::Duration;

/// Holds `child` against an edge of the window and eases it to a new size.
pub struct Morph<'a, Message> {
    child: Element<'a, Message>,
    size: Size,
    limit: f32,
    fit: Option<Fit>,
    side: Horizontal,
    bottom: bool,
    moving: bool,
    duration: Duration,
}

enum Fit {
    Height(widget::Id),
    Width(widget::Id),
}

impl<'a, Message: 'a> Morph<'a, Message> {
    /// `size` is the child's size at rest. It keeps to `side`, and to the
    /// bottom edge when `bottom`.
    pub fn new(
        child: impl Into<Element<'a, Message>>,
        size: Size,
        side: Horizontal,
        bottom: bool,
        theme: &iced::Theme,
    ) -> Self {
        let motion = EnzTheme::from_iced(theme).map(|theme| theme.motion);
        Self {
            child: child.into(),
            size,
            limit: size.height,
            fit: None,
            side,
            bottom,
            moving: true,
            duration: motion
                .filter(|motion| !motion.reduced_motion)
                .map_or(Duration::ZERO, |motion| {
                    Duration::from_secs_f32((motion.normal_ms / 1000.0).clamp(0.0, 1.0))
                }),
        }
    }
    /// Adds the laid-out height of the child's part `id` to the height, up to
    /// `limit`.
    #[must_use]
    pub fn fit(mut self, id: widget::Id, limit: f32) -> Self {
        self.fit = Some(Fit::Height(id));
        self.limit = limit;
        self
    }
    /// Adds the laid-out width of the child's part `id` to the width, up to
    /// `limit`.
    #[must_use]
    pub fn fit_width(mut self, id: widget::Id, limit: f32) -> Self {
        self.fit = Some(Fit::Width(id));
        self.limit = limit;
        self
    }
    /// Whether a change of size eases; otherwise it applies at once.
    #[must_use]
    pub fn moving(mut self, moving: bool) -> Self {
        self.moving = moving;
        self
    }
}

struct State {
    from: Size,
    to: Size,
    progress: f32,
    started: Option<Instant>,
    part: Option<Size>,
    placed: bool,
}

impl State {
    fn size(&self) -> Size {
        let t = 1.0 - (1.0 - self.progress).powi(3);
        Size::new(
            (self.from.width + (self.to.width - self.from.width) * t).round(),
            (self.from.height + (self.to.height - self.from.height) * t).round(),
        )
    }
    fn moving(&self) -> bool {
        self.progress < 1.0
    }
}

struct Measure {
    id: widget::Id,
    size: Option<Size>,
}

impl Operation for Measure {
    fn container(&mut self, id: Option<&widget::Id>, bounds: Rectangle, _: &Rectangle) {
        if id == Some(&self.id) {
            self.size = Some(bounds.size());
        }
    }
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Morph<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }
    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State {
            from: self.size,
            to: self.size,
            progress: 1.0,
            started: None,
            part: None,
            placed: false,
        })
    }
    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.child));
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        let room = limits.max();
        let mut lay_out = |tree: &mut Tree, size: Size| {
            self.child.as_widget_mut().layout(
                &mut tree.children[0],
                renderer,
                &layout::Limits::new(size, size),
            );
        };
        let mut target = self.size;
        if let Some(fit) = &self.fit {
            let current = tree.state.downcast_ref::<State>().size();
            let (id, room) = match fit {
                Fit::Height(id) => (id, Size::new(current.width, self.limit)),
                Fit::Width(id) => (id, Size::new(self.limit, current.height)),
            };
            lay_out(tree, room);
            let mut measure = Measure {
                id: id.clone(),
                size: None,
            };
            let size = tree.children[0].size;
            self.child.as_widget_mut().operate(
                &mut tree.children[0],
                Layout::new(size),
                &Rectangle::INFINITE,
                renderer,
                &mut measure,
            );
            let state = tree.state.downcast_mut::<State>();
            state.part = measure.size.or(state.part);
            let part = state.part.unwrap_or(Size::ZERO);
            match fit {
                Fit::Height(_) => target.height = (target.height + part.height).min(self.limit),
                Fit::Width(_) => target.width = (target.width + part.width).min(self.limit),
            }
        }
        let state = tree.state.downcast_mut::<State>();
        // The first layout, or the first after a still time, sets the size;
        // only later changes ease.
        let placed = std::mem::replace(&mut state.placed, self.moving);
        let settled = !self.moving || !placed;
        if settled || self.duration.is_zero() {
            state.to = target;
            state.progress = 1.0;
        } else if state.to != target {
            state.from = state.size();
            state.to = target;
            state.progress = 0.0;
            state.started = None;
        }
        let size = state.size();
        self.child.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(size, size),
        );
        tree.size = room;
        tree.children[0].translation = Vector::new(
            match self.side {
                Horizontal::Left => 0.0,
                Horizontal::Center => ((room.width - size.width) / 2.0).round(),
                Horizontal::Right => room.width - size.width,
            },
            if self.bottom {
                room.height - size.height
            } else {
                0.0
            },
        );
    }
    fn frame_interest(&self, tree: &Tree) -> bool {
        tree.state.downcast_ref::<State>().moving()
            || tree.children.iter().any(Tree::has_frame_interest)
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
        if let Event::Window(iced::window::Event::RedrawRequested(at)) = event {
            let state = tree.state.downcast_mut::<State>();
            if state.moving() {
                let started = *state.started.get_or_insert(*at);
                state.progress = (at.saturating_duration_since(started).as_secs_f32()
                    / self.duration.as_secs_f32().max(f32::EPSILON))
                .min(1.0);
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
        let child = layout.child(&tree.children, 0);
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            child,
            cursor,
            renderer,
            shell,
            viewport,
        );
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
            layout.child(&tree.children, 0),
            cursor,
            viewport,
        );
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let child = layout.child(&tree.children, 0);
        self.child.as_widget_mut().operate(
            &mut tree.children[0],
            child,
            viewport,
            renderer,
            operation,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout.child(&tree.children, 0),
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'a, Message, iced::Theme, iced::Renderer>> {
        if tree.state.downcast_ref::<State>().moving() {
            return Vec::new();
        }
        let child = layout.child(&tree.children, 0);
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            child,
            renderer,
            viewport,
            translation,
            window,
        )
    }
}

impl<'a, Message: 'a> From<Morph<'a, Message>> for Element<'a, Message> {
    fn from(morph: Morph<'a, Message>) -> Self {
        Element::new(morph)
    }
}
