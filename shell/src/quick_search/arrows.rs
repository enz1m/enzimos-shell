//! Lets Left and Right leave a text field where they no longer move its caret.

use iced::advanced::{
    Layout, Shell, Widget, layout, mouse, overlay, renderer,
    widget::{self, tree},
};
use iced::widget::text_input;
use iced::{Element, Event, Length, Rectangle, Size, Vector, keyboard};

struct ArrowGuard<'a, Message> {
    field: Element<'a, Message>,
    value: &'a str,
    leave: Box<dyn Fn(isize) -> Option<Message> + 'a>,
}

/// `field` shows `value`. `leave` gets 1 for Right at the end of the text and
/// -1 for Left anywhere; where it has no message, the field gets the key.
pub(super) fn arrow_guard<'a, Message: 'a>(
    field: Element<'a, Message>,
    value: &'a str,
    leave: impl Fn(isize) -> Option<Message> + 'a,
) -> Element<'a, Message> {
    Element::new(ArrowGuard {
        field,
        value,
        leave: Box::new(leave),
    })
}

/// The caret of the focused input in `tree`, `None` while text is selected.
fn caret(tree: &widget::Tree, value: &text_input::Value) -> Option<usize> {
    type Input = text_input::State<<iced::Renderer as iced::advanced::text::Renderer>::Paragraph>;
    if tree.tag != tree::Tag::of::<Input>() {
        return tree.children.iter().find_map(|child| caret(child, value));
    }
    let input = tree.state.downcast_ref::<Input>();
    match input.cursor().state(value) {
        text_input::cursor::State::Index(index) if input.is_focused() => Some(index),
        _ => None,
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for ArrowGuard<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.field.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.field.as_widget().state()
    }

    fn diff(&mut self, tree: &mut widget::Tree) {
        self.field.as_widget_mut().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.field.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) {
        self.field.as_widget_mut().layout(tree, renderer, limits);
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.field
            .as_widget_mut()
            .operate(tree, layout, viewport, renderer, operation);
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
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(key),
            modifiers,
            ..
        }) = event
            && modifiers.is_empty()
            && let Some(step) = match key {
                keyboard::key::Named::ArrowRight => Some(1),
                keyboard::key::Named::ArrowLeft => Some(-1),
                _ => None,
            }
        {
            let value = text_input::Value::new(self.value);
            let leaves = caret(tree, &value).is_some_and(|caret| step < 0 || caret >= value.len());
            if let Some(message) = leaves.then(|| (self.leave)(step)).flatten() {
                shell.publish(message);
                shell.capture_event();
                return;
            }
        }
        self.field
            .as_widget_mut()
            .update(tree, event, layout, cursor, renderer, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.field
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        self.field
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
        self.field
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation, window)
    }
}
