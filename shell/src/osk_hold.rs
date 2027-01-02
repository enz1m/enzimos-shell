//! Holding a key of an on-screen keyboard: a letter offers its accented forms
//! in a row above it, and editing keys repeat.
//!
//! The keys keep their own taps. A key held for [`HOLD`] has its press taken
//! away, so lifting no longer types it.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Layout, Renderer as _, Shell, Widget, layout, mouse, renderer};
use iced::widget::{Row, container};
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, touch, window,
};
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(80);
/// A key held longer stops repeating: its release may never arrive.
const REPEAT_LIMIT: Duration = Duration::from_secs(30);
/// How far a held finger may drift before it counts as sliding.
const DRIFT: f32 = 8.0;
/// The room around the row of letters, in key gaps.
const PAD: f32 = 0.75;
/// The narrowest letter in a long row, in key widths.
const NARROWEST: f32 = 0.6;

/// What holding a key does.
#[derive(Clone, Debug)]
pub enum Hold<Message> {
    /// Offers these letters, the key's own first.
    Letters(Vec<String>),
    Repeat(Message),
}

/// A key's place in the grid: its row, then its index in that row.
type Place = (usize, usize);
type Cell<'a, Message> = Box<dyn Fn(String, f32, bool) -> Element<'a, Message> + 'a>;
type Surface<'a, Message> = Box<dyn Fn(Element<'a, Message>) -> Element<'a, Message> + 'a>;

/// A column of key rows with the keys that react to being held.
pub struct HeldKeys<'a, Message> {
    keys: Element<'a, Message>,
    holds: Vec<(Place, Hold<Message>)>,
    key_width: f32,
    gap: f32,
    /// A key for one letter at a width, lit when the finger is on it.
    cell: Cell<'a, Message>,
    /// The pane under the row of letters.
    surface: Surface<'a, Message>,
    choose: fn(String) -> Message,
    row: Option<Element<'a, Message>>,
}

impl<'a, Message: Clone + 'a> HeldKeys<'a, Message> {
    /// `keys` must be a column whose children are the rows of keys. `choose`
    /// is the message a tap on a cell sends.
    pub fn new(
        keys: impl Into<Element<'a, Message>>,
        holds: Vec<(Place, Hold<Message>)>,
        (key_width, gap): (f32, f32),
        cell: impl Fn(String, f32, bool) -> Element<'a, Message> + 'a,
        surface: impl Fn(Element<'a, Message>) -> Element<'a, Message> + 'a,
        choose: fn(String) -> Message,
    ) -> Self {
        Self {
            keys: keys.into(),
            holds,
            key_width,
            gap,
            cell: Box::new(cell),
            surface: Box::new(surface),
            choose,
            row: None,
        }
    }

    fn pad(&self) -> f32 {
        self.gap * PAD
    }

    /// How the open row lies over the keys.
    fn lie(&self, tree: &Tree) -> Option<Lie> {
        let open = tree.state.downcast_ref::<State>().open.as_ref()?;
        let key = key_bounds(tree, open.place)?;
        let (count, room) = (open.letters.len() as f32, tree.children[0].size.width);
        let (left, right) = (key.x + key.width, room - key.x);
        let fit = |room: f32| ((room - (count - 1.0) * self.gap) / count).min(self.key_width);
        let leftward = fit(right) < self.key_width && left > right;
        let width = fit(if leftward { left } else { right })
            .max(self.key_width * NARROWEST)
            .min(fit(room));
        Some(Lie { width, leftward })
    }

    fn show(&mut self, tree: &mut Tree, shell: &mut Shell<'_, Message>) {
        self.build_row(tree);
        shell.invalidate_layout();
        shell.request_redraw();
    }

    fn build_row(&mut self, tree: &mut Tree) {
        let open = tree.state.downcast_ref::<State>().open.as_ref();
        self.row = open.zip(self.lie(tree)).map(|(open, lie)| {
            let cells = open.letters.iter().enumerate().map(|(index, letter)| {
                (self.cell)(letter.clone(), lie.width, open.lit == Some(index))
            });
            let mut cells: Vec<_> = cells.collect();
            if lie.leftward {
                cells.reverse();
            }
            let cells = Row::with_children(cells).spacing(self.gap);
            (self.surface)(container(cells).padding(self.pad()).into())
        });
        match &mut self.row {
            Some(row) => {
                if tree.children.len() < 2 {
                    tree.children.push(Tree::new(row.as_widget()));
                }
                tree.children[1].diff(row.as_widget_mut());
            }
            None => tree.children.truncate(1),
        }
    }

    fn hold_at(&self, tree: &Tree, bounds: Rectangle, position: Point) -> Option<Place> {
        self.holds.iter().map(|(place, _)| *place).find(|place| {
            key_bounds(tree, *place)
                .is_some_and(|key| (key + (bounds.position() - Point::ORIGIN)).contains(position))
        })
    }

    fn hold(&self, place: Place) -> Option<&Hold<Message>> {
        self.holds
            .iter()
            .find(|(held, _)| *held == place)
            .map(|(_, hold)| hold)
    }
}

/// A key's rectangle inside the grid.
fn key_bounds(tree: &Tree, (row, key): Place) -> Option<Rectangle> {
    let row = tree.children.first()?.children.get(row)?;
    let key = row.children.get(key)?;
    Some(Rectangle::new(
        Point::ORIGIN + row.translation + key.translation,
        key.size,
    ))
}

/// The width of a row's cells, and whether its letters run to the left because
/// the key is too close to the right edge.
#[derive(Clone, Copy)]
struct Lie {
    width: f32,
    leftward: bool,
}

/// Where a row of `size` goes over `key`: the key's own letter above it, moved
/// in when the row would pass an edge of the grid.
fn row_position(key: Rectangle, size: Size, room: f32, pad: f32, leftward: bool) -> Point {
    let x = if leftward {
        key.x + key.width + pad - size.width
    } else {
        key.x - pad
    };
    Point::new(
        x.min(room + pad - size.width).max(-pad),
        key.y - size.height - pad * 0.5,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pointer {
    Mouse,
    Finger(touch::Finger),
}

#[derive(Default)]
struct State {
    pressed: Option<Pressed>,
    open: Option<Open>,
}

struct Pressed {
    pointer: Pointer,
    place: Place,
    position: Point,
    since: Instant,
    due: Instant,
    /// The key repeats rather than offering letters.
    repeats: bool,
    /// The key already repeats.
    repeating: bool,
}

/// A row of letters on screen.
struct Open {
    place: Place,
    letters: Vec<String>,
    lit: Option<usize>,
    /// The pointer that opened the row, where it was and whether it slid;
    /// `None` once it was lifted and the row waits for a tap.
    held: Option<(Pointer, Point, bool)>,
}

/// The pointer, position and phase of a press event.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Down,
    Move,
    Up,
    Lost,
}

fn pointer_event(event: &Event, cursor: mouse::Cursor) -> Option<(Pointer, Point, Phase)> {
    match event {
        Event::Touch(event) => {
            let (id, position, phase) = match *event {
                touch::Event::FingerPressed { id, position } => (id, position, Phase::Down),
                touch::Event::FingerMoved { id, position } => (id, position, Phase::Move),
                touch::Event::FingerLifted { id, position } => (id, position, Phase::Up),
                touch::Event::FingerLost { id, position } => (id, position, Phase::Lost),
            };
            Some((Pointer::Finger(id), position, phase))
        }
        Event::Mouse(event) => {
            let phase = match event {
                mouse::Event::ButtonPressed(mouse::Button::Left) => Phase::Down,
                mouse::Event::CursorMoved { .. } => Phase::Move,
                mouse::Event::ButtonReleased(mouse::Button::Left) => Phase::Up,
                mouse::Event::CursorLeft => Phase::Lost,
                _ => return None,
            };
            Some(match (cursor.position(), phase) {
                (Some(position), _) => (Pointer::Mouse, position, phase),
                (None, Phase::Up | Phase::Lost) => (Pointer::Mouse, Point::ORIGIN, Phase::Lost),
                (None, Phase::Down | Phase::Move) => return None,
            })
        }
        _ => None,
    }
}

impl<'a, Message: Clone + 'a> Widget<Message, Theme, Renderer> for HeldKeys<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn diff(&mut self, tree: &mut Tree) {
        if tree.children.is_empty() {
            tree.children.push(Tree::new(self.keys.as_widget()));
        }
        tree.children[0].diff(self.keys.as_widget_mut());
        let state = tree.state.downcast_mut::<State>();
        // Another layout or layer may have put a different key in this place.
        let same = state.open.as_ref().is_some_and(|open| {
            matches!(self.hold(open.place), Some(Hold::Letters(letters)) if *letters == open.letters)
        });
        if !same {
            state.open = None;
        }
        if let Some(pressed) = &state.pressed
            && self
                .hold(pressed.place)
                .is_none_or(|hold| matches!(hold, Hold::Repeat(_)) != pressed.repeats)
        {
            state.pressed = None;
        }
        self.build_row(tree);
    }

    fn size(&self) -> Size<Length> {
        self.keys.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        self.keys
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
        tree.children[0].translation = Vector::ZERO;
        let open = tree.state.downcast_ref::<State>().open.as_ref();
        let key = open.and_then(|open| key_bounds(tree, open.place));
        let leftward = self.lie(tree).is_some_and(|lie| lie.leftward);
        if let (Some(row), Some(key)) = (&mut self.row, key) {
            let room = tree.size.width;
            let pad = self.gap * PAD;
            let child = &mut tree.children[1];
            row.as_widget_mut().layout(
                child,
                renderer,
                &layout::Limits::new(Size::ZERO, Size::INFINITE),
            );
            child.translation = row_position(key, child.size, room, pad, leftward) - Point::ORIGIN;
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds(), viewport);
        operation.traverse(&mut |operation| {
            for (child, (layout, tree)) in std::iter::once(&mut self.keys)
                .chain(&mut self.row)
                .zip(layout.iter_mut(&mut tree.children))
            {
                child
                    .as_widget_mut()
                    .operate(tree, layout, viewport, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let frame = match event {
            Event::Window(window::Event::RedrawRequested(now)) => Some(*now),
            _ => None,
        };
        let pointed = pointer_event(event, cursor);
        let keys_layout = layout.child(&tree.children, 0);

        if let Some(pointed) = pointed
            && self.row.is_some()
        {
            // Another finger may still hold a key it pressed before the row opened.
            if matches!(pointed.2, Phase::Up | Phase::Lost) {
                self.keys.as_widget_mut().update(
                    &mut tree.children[0],
                    event,
                    keys_layout,
                    cursor,
                    renderer,
                    shell,
                    viewport,
                );
            }
            let row = layout.child(&tree.children, 1).bounds();
            self.row_event(tree, pointed, row, shell);
            return;
        }
        if matches!(event, Event::Window(window::Event::Unfocused)) {
            // Typing hands the focus to the app, also while a finger is down.
            let open = &tree.state.downcast_ref::<State>().open;
            if open.as_ref().is_some_and(|open| open.held.is_none()) {
                self.close(tree, shell);
            }
        }

        self.keys.as_widget_mut().update(
            &mut tree.children[0],
            event,
            keys_layout,
            cursor,
            renderer,
            shell,
            viewport,
        );
        if let Some(row) = &mut self.row {
            let row_layout = layout.child(&tree.children, 1);
            row.as_widget_mut().update(
                &mut tree.children[1],
                event,
                row_layout,
                cursor,
                renderer,
                shell,
                viewport,
            );
        }

        if let Some((pointer, position, phase)) = pointed {
            let place = self.hold_at(tree, bounds, position);
            let state = tree.state.downcast_mut::<State>();
            if phase == Phase::Down {
                state.pressed = place.map(|place| Pressed {
                    repeats: matches!(self.hold(place), Some(Hold::Repeat(_))),
                    pointer,
                    place,
                    position,
                    since: Instant::now(),
                    due: Instant::now() + HOLD,
                    repeating: false,
                });
            } else if let Some(pressed) = &mut state.pressed
                && pressed.pointer == pointer
            {
                // Before the first frames are drawn a finger can hold and slide off unseen.
                let held = pressed.due <= Instant::now()
                    && matches!(self.hold(pressed.place), Some(Hold::Letters(_)));
                if phase == Phase::Move && place == Some(pressed.place) {
                    pressed.position = position;
                } else if phase != Phase::Move || !held {
                    state.pressed = None;
                }
            }
        }

        let state = tree.state.downcast_mut::<State>();
        let Some(pressed) = &mut state.pressed else {
            return;
        };
        let now = frame.unwrap_or_else(Instant::now);
        if pressed.repeating && now >= pressed.since + REPEAT_LIMIT {
            state.pressed = None;
            return;
        }
        if now < pressed.due {
            shell.request_redraw();
            return;
        }
        let (pointer, position, first) = (pressed.pointer, pressed.position, !pressed.repeating);
        match self
            .holds
            .iter()
            .find_map(|(place, hold)| (*place == pressed.place).then_some(hold))
        {
            Some(Hold::Repeat(message)) => {
                shell.publish(message.clone());
                pressed.repeating = true;
                // Frames carry the time they will be shown, ahead of the clock.
                pressed.due = now + REPEAT;
                shell.request_redraw();
            }
            Some(Hold::Letters(letters)) => {
                state.open = Some(Open {
                    place: pressed.place,
                    letters: letters.clone(),
                    lit: Some(0),
                    held: Some((pointer, position, false)),
                });
                state.pressed = None;
                self.show(tree, shell);
            }
            None => state.pressed = None,
        }
        if first {
            let (ended, away) = match pointer {
                Pointer::Finger(id) => (
                    Event::Touch(touch::Event::FingerLost { id, position }),
                    mouse::Cursor::Available(position),
                ),
                Pointer::Mouse => (
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    mouse::Cursor::Unavailable,
                ),
            };
            self.keys.as_widget_mut().update(
                &mut tree.children[0],
                &ended,
                keys_layout,
                away,
                renderer,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let (child, index) = match &self.row {
            Some(row) => (row, 1),
            None => (&self.keys, 0),
        };
        child.as_widget().mouse_interaction(
            &tree.children[index],
            layout.child(&tree.children, index),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let under = if self.row.is_some() {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
        self.keys.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.child(&tree.children, 0),
            under,
            viewport,
        );
        if let Some(row) = &self.row {
            renderer.with_layer(*viewport, |renderer| {
                row.as_widget().draw(
                    &tree.children[1],
                    renderer,
                    theme,
                    style,
                    layout.child(&tree.children, 1),
                    cursor,
                    viewport,
                );
            });
        }
    }
}

impl<'a, Message: Clone + 'a> HeldKeys<'a, Message> {
    /// Handles the pointer while a row is open; the keys below see none of it.
    fn row_event(
        &mut self,
        tree: &mut Tree,
        (pointer, position, phase): (Pointer, Point, Phase),
        row: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(Lie { width, leftward }) = self.lie(tree) else {
            return;
        };
        let (pad, step) = (self.pad(), width + self.gap);
        let first = row.x + pad - self.gap * 0.5;
        let Some(open) = &mut tree.state.downcast_mut::<State>().open else {
            return;
        };
        shell.capture_event();

        if open.held.is_none() && phase == Phase::Down {
            if !row.contains(position) {
                self.close(tree, shell);
                return;
            }
            open.held = Some((pointer, position, true));
        }
        let Some((holder, start, slid)) = &mut open.held else {
            return;
        };
        if *holder != pointer {
            return;
        }
        if phase == Phase::Lost {
            self.close(tree, shell);
            return;
        }
        *slid |= position.distance(*start) > DRIFT;
        let slid = *slid;
        if slid {
            // The finger may stay on the key below and still point at a letter.
            let reach = Rectangle {
                y: row.y - row.height,
                height: row.height * 3.5,
                ..row
            };
            let last = open.letters.len() - 1;
            let cell = (((position.x - first) / step).max(0.0) as usize).min(last);
            let lit = reach
                .contains(position)
                .then_some(if leftward { last - cell } else { cell });
            if lit != open.lit {
                open.lit = lit;
                if phase != Phase::Up {
                    self.show(tree, shell);
                    return;
                }
            }
        }
        match phase {
            Phase::Up if !slid => {
                open.held = None;
                open.lit = None;
                self.show(tree, shell);
            }
            Phase::Up => {
                if let Some(index) = open.lit {
                    shell.publish((self.choose)(open.letters[index].clone()));
                }
                self.close(tree, shell);
            }
            Phase::Down | Phase::Move | Phase::Lost => {}
        }
    }

    fn close(&mut self, tree: &mut Tree, shell: &mut Shell<'_, Message>) {
        tree.state.downcast_mut::<State>().open = None;
        self.show(tree, shell);
    }
}

impl<'a, Message: Clone + 'a> From<HeldKeys<'a, Message>> for Element<'a, Message> {
    fn from(keys: HeldKeys<'a, Message>) -> Self {
        Element::new(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::renderer::Settings;
    use iced::advanced::shell;
    use iced::widget::{column, row, space};
    use iced_runtime::user_interface::{Cache, UserInterface};

    const LATER: Duration = Duration::from_secs(1);

    fn key<'a>(message: &str, width: f32) -> Element<'a, String> {
        let face = space().width(width).height(40.0);
        enzui_widgets::clickable::enz_clickable(face, message.to_owned()).into_element()
    }

    fn typed(steps: &[Event]) -> Vec<String> {
        let mut renderer = iced::futures::executor::block_on(
            <Renderer as renderer::Headless>::new(Settings::default(), Some("tiny-skia")),
        )
        .expect("a headless renderer");
        let keys = HeldKeys::new(
            column![key("q", 40.0), row![key("e", 40.0), key("<", 40.0)]],
            vec![
                (
                    (1, 0),
                    Hold::Letters(vec!["e".into(), "é".into(), "è".into()]),
                ),
                ((1, 1), Hold::Repeat("<".into())),
            ],
            (40.0, 4.0),
            |letter, width, _| key(&letter, width),
            |row| row,
            |letter| letter,
        );
        let size = Size::new(200.0, 80.0);
        let mut screen = UserInterface::build(keys, size, Cache::default(), &mut renderer);
        let mut bus = shell::Bus::new();
        let mut cursor = mouse::Cursor::Unavailable;
        for event in steps {
            cursor = match event {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    mouse::Cursor::Available(*position)
                }
                Event::Mouse(mouse::Event::CursorLeft) => mouse::Cursor::Unavailable,
                event => pointer_event(event, cursor).map_or(cursor, |(_, position, _)| {
                    mouse::Cursor::Available(position)
                }),
            };
            let _ = screen.update(
                &window::Headless,
                &shell::Waker::noop(),
                std::slice::from_ref(event),
                cursor,
                &mut renderer,
                &mut bus,
            );
        }
        bus.messages().to_vec()
    }

    #[test]
    fn holding_a_key_offers_its_letters_or_repeats_it() {
        let id = touch::Finger(1);
        let at = |x, y| Point::new(x, y);
        let down = |position| Event::Touch(touch::Event::FingerPressed { id, position });
        let slide = |position| Event::Touch(touch::Event::FingerMoved { id, position });
        let up = |position| Event::Touch(touch::Event::FingerLifted { id, position });
        let frame = |after| Event::Window(window::Event::RedrawRequested(Instant::now() + after));
        let held = || frame(LATER);
        let other = touch::Finger(2);
        let lost = |position| Event::Touch(touch::Event::FingerLost { id, position });
        let mouse = Event::Mouse;
        let (e, backspace, second) = (at(20.0, 60.0), at(60.0, 60.0), at(40.0, 20.0));

        assert_eq!(typed(&[down(e), up(e)]), ["e"]);
        assert_eq!(typed(&[down(e), held(), slide(second), up(second)]), ["é"]);
        let tapped = [down(e), held(), up(e), down(second), up(second)];
        assert_eq!(typed(&tapped), ["é"]);
        let elsewhere = at(150.0, 70.0);
        let dismissed = [down(e), held(), up(e), down(elsewhere), up(elsewhere)];
        assert!(typed(&dismissed).is_empty());
        let (early, next) = (frame(LATER + REPEAT / 2), frame(LATER + REPEAT * 2));
        let repeated = [down(backspace), held(), early, next, up(backspace)];
        assert_eq!(typed(&repeated), ["<", "<"]);
        let limit = frame(LATER + REPEAT_LIMIT);
        assert_eq!(
            typed(&[down(backspace), held(), limit, frame(LATER * 2)]),
            ["<"]
        );

        let (press, release) = (
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        );
        let moved = |position| mouse(mouse::Event::CursorMoved { position });
        for end in [mouse::Event::CursorLeft, release] {
            let steps = [
                moved(backspace),
                mouse(press),
                held(),
                mouse(end),
                frame(LATER * 2),
            ];
            assert_eq!(typed(&steps), ["<"]);
        }

        // A second finger opens the row while the first still holds q.
        let q = at(20.0, 20.0);
        let second_finger = |event: fn(touch::Finger, Point) -> touch::Event, position| {
            Event::Touch(event(other, position))
        };
        let pressed = |id, position| touch::Event::FingerPressed { id, position };
        let lifted = |id, position| touch::Event::FingerLifted { id, position };
        let overlapping = [
            down(q),
            second_finger(pressed, e),
            held(),
            up(q),
            second_finger(lifted, e),
            down(elsewhere),
            up(elsewhere),
            second_finger(pressed, q),
            second_finger(lifted, q),
        ];
        assert_eq!(typed(&overlapping), ["q", "q"]);

        // A touch cancelled over another letter closes the row for every finger.
        let cancelled = [
            down(e),
            held(),
            lost(second),
            second_finger(pressed, q),
            second_finger(lifted, q),
        ];
        assert_eq!(typed(&cancelled), ["q"]);
    }
}
