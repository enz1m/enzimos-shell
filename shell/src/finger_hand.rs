//! A hand to choose a finger on, which then moves in on that fingertip and shows the
//! enrollment there.
//!
//! The five fingers form one radio group with a single Tab stop. Arrow keys follow the
//! fingers as drawn and skip the added ones, and Enter submits the choice. The paths are
//! placed before they are stroked, so lines keep their width at every size.

mod drawing;

use crate::fingerprint_art::{ArtState, FingerprintArt};
use drawing::{At, CREASES, FINGERS, OUTLINE};
use enzui_core::collect::SemanticsNode;
use enzui_core::focus::{FocusState, PressFocus, press_focus_from_cursor};
use enzui_core::identity::derive_id;
use enzui_core::semantics::{Role, Semantics, Toggle};
use enzui_widgets::activation::ActivationRequest;
use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Layout, Renderer as _, Shell, Widget, layout, mouse, renderer};
use iced::keyboard::{self, key::Named};
use iced::widget::canvas::{Frame, LineCap, LineJoin, Path, Program, Stroke, path::lyon_path};
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, touch, window,
};
use lyon_path::math::{Angle, Transform, point};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const ID: &str = "finger-hand";
const ZOOM: Duration = Duration::from_millis(460);
/// Half the width of a finger that takes a press.
const REACH: f32 = 11.0;
/// The fingertip's radius on screen once the drawing has moved in.
const NEAR: f32 = 68.0;

/// Five fingers, from the thumb to the little finger.
pub struct FingerHand<'a, Message> {
    pub left: bool,
    pub chosen: usize,
    pub added: [bool; 5],
    /// What screen readers call the group and each finger.
    pub label: String,
    pub names: [String; 5],
    /// Shows the chosen fingertip with this print, and what it says.
    pub scan: Option<(FingerprintArt, String)>,
    pub reduced_motion: bool,
    pub size: Size,
    /// The rounding of the surface's corner that the drawing runs into.
    pub corner: f32,
    pub on_choose: Box<dyn Fn(usize) -> Message + 'a>,
    pub on_submit: Message,
}

#[derive(Default)]
struct State {
    focus: FocusState,
    window: u64,
    hovered: Option<usize>,
    zoom: f32,
    /// When the current move began, from where and to where.
    moving: Option<(Instant, f32, f32)>,
    art: ArtState,
    activated: Option<usize>,
}

impl iced::advanced::widget::operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focus.is_focused()
    }
    fn focus(&mut self) {
        self.focus.focus();
    }
    fn unfocus(&mut self) {
        self.focus.unfocus();
    }
}

struct Shapes {
    outline: Path,
    creases: Vec<Path>,
    tips: [Path; 5],
}

fn at((x, y): At) -> Point {
    Point::new(x, y)
}

static SHAPES: LazyLock<Shapes> = LazyLock::new(|| {
    let curves = |points: &[At]| {
        Path::new(|path| {
            path.move_to(at(points[0]));
            for curve in points[1..].as_chunks::<3>().0 {
                path.bezier_curve_to(at(curve[0]), at(curve[1]), at(curve[2]));
            }
        })
    };
    Shapes {
        outline: curves(OUTLINE),
        creases: CREASES.iter().map(|crease| curves(crease)).collect(),
        tips: std::array::from_fn(|finger| {
            let tip = FINGERS[finger].tip;
            Path::new(|path| {
                path.move_to(at(tip[0]));
                for point in &tip[1..] {
                    path.line_to(at(*point));
                }
                path.close();
            })
        }),
    }
});

fn distance(from: Point, a: Point, b: Point) -> f32 {
    let along = b - a;
    let length = along.x * along.x + along.y * along.y;
    let to = from - a;
    let t = ((to.x * along.x + to.y * along.y) / length).clamp(0.0, 1.0);
    from.distance(a + along * t)
}

fn blend(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

fn finger_id(finger: usize) -> Id {
    derive_id(ID, &finger.to_string())
}

impl<Message> FingerHand<'_, Message> {
    fn mirror(&self) -> f32 {
        if self.left { 1.0 } else { -1.0 }
    }

    fn target(&self) -> f32 {
        if self.scan.is_some() { 1.0 } else { 0.0 }
    }

    fn free(&self, finger: usize) -> bool {
        self.scan.is_none() && !self.added[finger]
    }

    fn scale(&self, size: Size) -> f32 {
        (size.height / 212.0).min((size.width - 16.0) / 146.0)
    }

    /// Where the chosen fingertip ends up, which is also the middle of the print.
    fn near(size: Size) -> Point {
        Point::new(size.width * 0.5, size.height * 0.43)
    }

    /// From the drawing to the widget: the whole hand at 0, the chosen fingertip at 1.
    fn camera(&self, size: Size, zoom: f32) -> Transform {
        let mirror = self.mirror();
        let far = self.scale(size);
        let raise = if far < size.height / 212.0 {
            10.0 - 28.0 * far
        } else {
            0.0
        };
        let wrist = Point::new(
            size.width * 0.5 + mirror * 11.5 * far,
            size.height - 2.0 + raise,
        );
        let finger = &FINGERS[self.chosen];
        let focus = Vector::new(finger.pad.0, finger.pad.1 + finger.radius * 0.25);
        let from = wrist + Vector::new(mirror * focus.x, focus.y) * far;
        let place = from + (Self::near(size) - from) * zoom;
        let scale = far * (NEAR / finger.radius / far).powf(zoom);
        Transform::translation(-focus.x, -focus.y)
            .then_rotate(Angle::degrees(-finger.tilt * zoom))
            .then_scale(mirror * scale, scale)
            .then_translate(lyon_path::math::vector(place.x, place.y))
    }

    fn bone(&self, size: Size, finger: usize) -> impl Iterator<Item = Point> {
        let camera = self.camera(size, 0.0);
        FINGERS[finger].bone.iter().map(move |&(x, y)| {
            let p = camera.transform_point(point(x, y));
            Point::new(p.x, p.y)
        })
    }

    fn finger_at(&self, bounds: Rectangle, position: Point) -> Option<usize> {
        if self.scan.is_some() || !bounds.contains(position) {
            return None;
        }
        let position = position - Vector::new(bounds.x, bounds.y);
        (0..5)
            .map(|finger| {
                let bone: Vec<_> = self.bone(bounds.size(), finger).collect();
                let near = bone
                    .windows(2)
                    .map(|part| distance(position, part[0], part[1]))
                    .fold(f32::INFINITY, f32::min);
                (finger, near)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, near)| *near <= REACH * self.scale(bounds.size()))
            .map(|(finger, _)| finger)
    }

    /// The finger a key moves to, left to right as drawn.
    fn step(&self, named: Named) -> Option<usize> {
        let drawn = |place: usize| if self.left { place } else { 4 - place };
        let here = drawn(self.chosen);
        let places: Box<dyn Iterator<Item = usize>> = match named {
            Named::ArrowRight | Named::ArrowDown => Box::new((1..5).map(|n| (here + n) % 5)),
            Named::ArrowLeft | Named::ArrowUp => Box::new((1..5).map(|n| (here + 5 - n) % 5)),
            Named::Home => Box::new(0..5),
            Named::End => Box::new((0..5).rev()),
            _ => return None,
        };
        places.map(drawn).find(|finger| self.free(*finger))
    }

    fn advance(&self, state: &mut State, now: Instant) {
        let target = self.target();
        if self.reduced_motion || (state.zoom - target).abs() < f32::EPSILON {
            state.zoom = target;
            state.moving = None;
            return;
        }
        if state.moving.is_none_or(|(_, _, to)| to != target) {
            state.moving = Some((now, state.zoom, target));
        }
        let Some((start, from, _)) = state.moving else {
            return;
        };
        let t = now.saturating_duration_since(start).as_secs_f32() / ZOOM.as_secs_f32();
        state.zoom = if t >= 1.0 {
            target
        } else {
            from + (target - from) * (1.0 - (1.0 - t).powi(3))
        };
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for FingerHand<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            zoom: self.target(),
            ..State::default()
        })
    }

    fn diff(&mut self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if self.scan.is_some() {
            state.focus.unfocus();
            state.hovered = None;
        } else {
            state.art = ArtState::default();
        }
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.size.width.into(), self.size.height.into())
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) {
        tree.size = layout::atomic(limits, self.size.width, self.size.height);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        if let Some((_, status)) = &self.scan {
            let print = Semantics::new(Role::Image).label(status.clone());
            operation.custom(None, bounds, &mut SemanticsNode::new(print));
            return;
        }
        let id = Id::new(ID);
        operation.focusable(Some(&id), bounds, state);
        let group = Semantics::new(Role::RadioGroup)
            .label(self.label.clone())
            .focused(state.focus.is_focused())
            .active_descendant(finger_id(self.chosen));
        operation.custom(Some(&id), bounds, &mut SemanticsNode::group(group));
        operation.container(Some(&id), bounds, viewport);
        operation.traverse(&mut |operation| {
            for place in 0..5 {
                let finger = if self.left { place } else { 4 - place };
                let reach = REACH * self.scale(bounds.size());
                let area = self
                    .bone(bounds.size(), finger)
                    .map(|p| Rectangle::new(p, Size::ZERO))
                    .reduce(|a, b| a.union(&b))
                    .unwrap_or_default()
                    .expand(reach)
                    + Vector::new(bounds.x, bounds.y);
                let id = finger_id(finger);
                let radio = Semantics::new(Role::RadioButton)
                    .label(self.names[finger].clone())
                    .toggled(if finger == self.chosen {
                        Toggle::True
                    } else {
                        Toggle::False
                    })
                    .disabled(!self.free(finger))
                    .default_action();
                operation.custom(Some(&id), area, &mut SemanticsNode::new(radio));
                if self.free(finger) {
                    let mut request = ActivationRequest::new(id.clone());
                    operation.custom(Some(&id), area, &mut request);
                    if request.armed() {
                        state.activated = Some(finger);
                    }
                }
            }
        });
    }

    fn frame_interest(&self, tree: &Tree) -> bool {
        let state = tree.state.downcast_ref::<State>();
        (state.zoom - self.target()).abs() > f32::EPSILON
            || self
                .scan
                .as_ref()
                .is_some_and(|(art, _)| Program::<Message>::frame_interest(art, &state.art))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        state.window = enzui_core::focus::window_key(shell.window());
        enzui_core::focus::note_input_event_for(event, state.window);

        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            self.advance(state, *now);
            if let Some((art, _)) = &self.scan {
                let _ = Program::<Message>::update(art, &mut state.art, event, bounds, cursor);
            }
            if self.frame_interest(tree) {
                shell.request_redraw();
            }
            return;
        }
        if self.scan.is_some() {
            return;
        }
        if let Some(finger) = state.activated.take().filter(|finger| self.free(*finger)) {
            shell.publish((self.on_choose)(finger));
        }

        let hovered = cursor
            .position()
            .and_then(|position| self.finger_at(bounds, position))
            .filter(|finger| self.free(*finger));
        if state.hovered != hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
        if let Some(decision) = press_focus_from_cursor(event, cursor, bounds) {
            match decision {
                PressFocus::Take => state.focus.focus(),
                PressFocus::Drop => state.focus.unfocus(),
                PressFocus::Leave => {}
            }
            shell.request_redraw();
        }
        let pressed = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => cursor.position(),
            Event::Touch(touch::Event::FingerPressed { position, .. }) => Some(*position),
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                modifiers,
                ..
            }) if state.focus.is_focused()
                && !modifiers.control()
                && !modifiers.alt()
                && !modifiers.logo() =>
            {
                match named {
                    Named::Enter => shell.publish(self.on_submit.clone()),
                    Named::Space => {}
                    Named::ArrowLeft
                    | Named::ArrowRight
                    | Named::ArrowUp
                    | Named::ArrowDown
                    | Named::Home
                    | Named::End => {
                        if let Some(finger) = self.step(*named) {
                            shell.publish((self.on_choose)(finger));
                        }
                    }
                    _ => return,
                }
                shell.capture_event();
                None
            }
            _ => None,
        };
        if let Some(finger) = pressed
            .and_then(|position| self.finger_at(bounds, position))
            .filter(|finger| self.free(*finger))
        {
            shell.publish((self.on_choose)(finger));
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        cursor
            .position()
            .and_then(|position| self.finger_at(layout.bounds(), position))
            .filter(|finger| self.free(*finger))
            .map_or(mouse::Interaction::None, |_| mouse::Interaction::Pointer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<State>();
        let palette = enzui_widgets::theme_lookup::palette(theme);
        let ink = |strength| blend(palette.surface_elevated, palette.text, strength);
        let skin = ink(0.07);
        let size = bounds.size();
        let camera = self.camera(size, state.zoom);
        let marks = 1.0 - state.zoom;
        let line = |width: f32, color: Color| {
            Stroke::default()
                .with_width(width)
                .with_line_cap(LineCap::Round)
                .with_line_join(LineJoin::Round)
                .with_color(color)
        };

        let mut frame = Frame::new(renderer, size);
        let outline = SHAPES.outline.transform(&camera);
        frame.fill(&outline, skin);
        for crease in &SHAPES.creases {
            frame.stroke(&crease.transform(&camera), line(1.1, ink(0.27)));
        }
        let focused =
            enzui_core::focus::focus_ring_visible_for(state.focus.is_focused(), state.window);
        for finger in 0..5 {
            let fill = if self.added[finger] {
                blend(skin, palette.success, 0.38 * marks)
            } else if finger == self.chosen {
                blend(skin, palette.accent, marks)
            } else if state.hovered == Some(finger) {
                blend(skin, palette.accent, 0.28)
            } else {
                continue;
            };
            let tip = SHAPES.tips[finger].transform(&camera);
            if focused && finger == self.chosen {
                frame.stroke(&tip, line(9.0, palette.focus_ring));
                frame.stroke(&tip, line(4.5, palette.surface_elevated));
            }
            frame.fill(&tip, fill);
        }
        frame.stroke(&outline, line(1.4, ink(0.54)));
        if self.scan.is_none() {
            let radius = 7.0 * self.scale(size);
            for finger in (0..5).filter(|finger| self.added[*finger]) {
                let end = FINGERS[finger].bone[FINGERS[finger].bone.len() - 1];
                let end = camera.transform_point(point(end.0 + 5.0, end.1 - 1.0));
                let middle = Point::new(end.x, end.y);
                frame.fill(
                    &Path::circle(middle, radius + 1.5),
                    palette.surface_elevated,
                );
                frame.fill(&Path::circle(middle, radius), palette.success);
                let tick = Path::new(|path| {
                    let unit = radius / 12.0;
                    path.move_to(middle + Vector::new(-5.5, 0.5) * unit);
                    path.line_to(middle + Vector::new(-1.5, 4.5) * unit);
                    path.line_to(middle + Vector::new(6.0, -4.0) * unit);
                });
                frame.stroke(&tick, line(3.0 * radius / 12.0, Color::WHITE));
            }
        }
        let hand = frame.into_geometry();
        let corner = iced::border::Radius {
            bottom_left: self.corner,
            ..Default::default()
        };
        renderer.with_layer_rounded(visible, corner, |renderer| {
            renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
                renderer.draw_geometry(hand);
            });
        });

        if let Some((art, _)) = &self.scan {
            // The print's own middle sits a little below the middle of its square.
            let side = 100.0;
            let corner = Self::near(size) - Vector::new(side * 0.5, side * 0.54);
            let area = Rectangle::new(
                corner + Vector::new(bounds.x, bounds.y),
                Size::new(side, side),
            );
            let print = Program::<Message>::draw(art, &state.art, renderer, theme, area, cursor);
            // Before that the finger is narrower than the print.
            let shown = ((state.zoom - 0.85) / 0.15).clamp(0.0, 1.0);
            renderer.with_layer_alpha(visible, shown, |renderer| {
                renderer.with_translation(Vector::new(area.x, area.y), |renderer| {
                    for geometry in print {
                        renderer.draw_geometry(geometry);
                    }
                });
            });
        }
    }
}

impl<'a, Message: Clone + 'a> From<FingerHand<'a, Message>> for Element<'a, Message> {
    fn from(hand: FingerHand<'a, Message>) -> Self {
        Element::new(hand)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_anywhere_on_a_finger_finds_it_and_arrows_skip_added_ones() {
        let bounds = Rectangle::new(Point::new(40.0, 20.0), Size::new(226.0, 300.0));
        for left in [true, false] {
            let hand = FingerHand {
                left,
                chosen: 1,
                added: [false, false, true, false, false],
                label: String::new(),
                names: Default::default(),
                scan: None,
                reduced_motion: false,
                size: bounds.size(),
                corner: 0.0,
                on_choose: Box::new(|finger| finger),
                on_submit: 9,
            };
            for finger in 0..5 {
                for point in hand.bone(bounds.size(), finger) {
                    let point = point + Vector::new(bounds.x, bounds.y);
                    assert_eq!(hand.finger_at(bounds, point), Some(finger));
                }
            }
            assert_eq!(hand.finger_at(bounds, Point::new(150.0, 300.0)), None);
            let (inward, outward) = if left {
                (Named::ArrowRight, Named::ArrowLeft)
            } else {
                (Named::ArrowLeft, Named::ArrowRight)
            };
            assert_eq!(hand.step(inward), Some(3));
            assert_eq!(hand.step(outward), Some(0));
        }
    }
}
