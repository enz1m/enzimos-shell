//! Drags one tile of a grid with the pointer, leaving a plain press to the tile.

use iced::advanced::{
    Layout, Shell, Widget, layout, mouse, overlay, renderer,
    widget::{self, tree},
};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

const THRESHOLD: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TileDrag {
    /// Where the pointer pressed, and where it is now.
    Start(Point, Point),
    Move(Point),
    Drop,
}

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Idle,
    Pressed(Point),
    Dragging,
}

pub struct TileDragArea<'a, Message> {
    content: Element<'a, Message>,
    grab: Box<dyn Fn(Point) -> bool + 'a>,
    on_drag: Box<dyn Fn(TileDrag) -> Message + 'a>,
}

/// `grab` says whether a press at a point of `content` may become a drag.
pub fn tile_drag_area<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    grab: impl Fn(Point) -> bool + 'a,
    on_drag: impl Fn(TileDrag) -> Message + 'a,
) -> TileDragArea<'a, Message> {
    TileDragArea {
        content: content.into(),
        grab: Box::new(grab),
        on_drag: Box::new(on_drag),
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for TileDragArea<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn diff(&mut self, tree: &mut widget::Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.children[0].translation = Vector::ZERO;
        tree.size = tree.children[0].size;
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let Some((layout, tree)) = layout.iter_mut(&mut tree.children).next() {
            self.content
                .as_widget_mut()
                .operate(tree, layout, viewport, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let at = cursor
            .position()
            .map(|point| point - Vector::new(bounds.x, bounds.y));
        let state = tree.state.downcast_mut::<State>();
        let mut held = matches!(state, State::Dragging);
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                *state = cursor
                    .is_over(bounds.intersection(viewport).unwrap_or_default())
                    .then_some(at)
                    .flatten()
                    .filter(|point| (self.grab)(*point))
                    .map_or(State::Idle, State::Pressed);
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => match (*state, at) {
                (State::Pressed(from), Some(now)) if from.distance(now) > THRESHOLD => {
                    *state = State::Dragging;
                    held = true;
                    shell.publish((self.on_drag)(TileDrag::Start(from, now)));
                }
                (State::Dragging, Some(now)) => {
                    shell.publish((self.on_drag)(TileDrag::Move(now)));
                    shell.capture_event();
                }
                _ => {}
            },
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if held {
                    shell.publish((self.on_drag)(TileDrag::Drop));
                }
                *state = State::Idle;
            }
            _ => {}
        }
        // The pressed tile sees the pointer leave, so a drag never opens it.
        let cursor = if held {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
        if let Some((layout, tree)) = layout.iter_mut(&mut tree.children).next() {
            self.content
                .as_widget_mut()
                .update(tree, event, layout, cursor, renderer, shell, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if matches!(tree.state.downcast_ref::<State>(), State::Dragging) {
            return mouse::Interaction::Grabbing;
        }
        layout.iter(&tree.children).next().map_or_else(
            mouse::Interaction::default,
            |(layout, tree)| {
                self.content
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            },
        )
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some((layout, tree)) = layout.iter(&tree.children).next() {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        layout
            .iter_mut(&mut tree.children)
            .next()
            .map_or_else(Vec::new, |(layout, tree)| {
                self.content.as_widget_mut().overlay(
                    tree,
                    layout,
                    renderer,
                    viewport,
                    translation,
                    window,
                )
            })
    }
}

impl<'a, Message: 'a> From<TileDragArea<'a, Message>> for Element<'a, Message> {
    fn from(widget: TileDragArea<'a, Message>) -> Self {
        Element::new(widget)
    }
}
