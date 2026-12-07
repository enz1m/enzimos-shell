use super::{Message, Shell, window_settings};
use enzui_shell::capture::{Rect, Source};
use enzui_shell::compositor::ControlGeometry;
use enzui_shell::i18n::tr;
use enzui_shell::notifications::{capture::CaptureNotice, server::Command};
use iced::widget::image::Handle;
use iced::{Point, Task, window};

mod text;
mod view;
use std::{collections::HashMap, time::Duration};
use text::{Problem, Reading, Selection};

// A press this close to an edge (or corner) of the selected area resizes it.
const GRIP: f32 = 12.0;

// Capture selection over a frozen desktop; direct screen/window shortcuts bypass selection.
#[derive(Debug, Default)]
pub(crate) struct Capture {
    screens: HashMap<window::Id, CaptureScreen>,
    active: Option<window::Id>,
    placing: bool,
    generation: u64,
    area: Option<Rect>,
    kind: Kind,
    record: bool,
}

#[derive(Debug)]
struct CaptureScreen {
    frame: Frame,
    record: bool,
    kind: Kind,
    pointer: bool,
    area: Option<Rect>,
    drag: Option<Drag>,
    cursor: Point,
    windows: Vec<Target>,
    selected: Option<usize>,
    reading: Reading,
    reads: u64,
    pressed_area: Option<Rect>,
}

#[derive(Clone, Debug)]
pub(crate) struct FrozenScreen {
    index: usize,
    frame: Frame,
    windows: Vec<Target>,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedScreen {
    screen: FrozenScreen,
    geometry: ControlGeometry,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Area,
    Screen,
    Window,
    /// Recognize and copy the text in an area.
    Text,
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    New(Point, Option<Rect>),
    Resize(Rect, Edges),
    Move(f32, f32),
    /// Selecting recognized words from this anchor word.
    Select,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Edges(bool, bool, bool, bool);

impl Edges {
    fn any(self) -> bool {
        self.0 || self.1 || self.2 || self.3
    }
}

fn edges(area: Rect, point: Point) -> Edges {
    let near = |a: f32, b: f32| (a - b).abs() <= GRIP;
    let across = point.y >= area.y - GRIP && point.y <= area.y + area.height + GRIP;
    let along = point.x >= area.x - GRIP && point.x <= area.x + area.width + GRIP;
    let left = across && near(point.x, area.x);
    let right = across && !left && near(point.x, area.x + area.width);
    let top = along && near(point.y, area.y);
    let bottom = along && !top && near(point.y, area.y + area.height);
    Edges(left, right, top, bottom)
}

#[derive(Clone)]
pub(crate) struct Frame {
    output: String,
    origin: (i32, i32),
    size: (f32, f32),
    plain: Handle,
    with_pointer: Option<Handle>,
    allocations: Vec<iced::widget::image::Allocation>,
}
impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("output", &self.output)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Target {
    id: String,
    title: String,
    rect: Rect,
    // Fullscreen windows are drawn without rounded corners.
    rounded: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum CaptureMessage {
    Screen,
    ActiveWindow,
    Frozen(u64, Result<Vec<FrozenScreen>, String>),
    Placed(u64, Vec<Result<PreparedScreen, String>>),
    On(window::Id, CaptureAction),
    StartRecording(enzui_shell::recording::Target),
    Saved(Box<Result<CaptureNotice, String>>),
}

#[derive(Clone, Debug)]
pub(crate) enum CaptureAction {
    Record(bool),
    Kind(Kind),
    Pointer(bool),
    Moved(Point),
    Pressed,
    Released,
    Take,
    Close,
    Settings,
    Ignore,
    Recognized(u64, Result<text::Page, Problem>),
    CopyText { all: bool },
    GetTextModel,
}

impl Capture {
    pub(crate) fn owns(&self, id: window::Id) -> bool {
        self.screens.contains_key(&id)
    }
}

impl CaptureScreen {
    fn set_area(&mut self, area: Option<Rect>) {
        if self.area != area {
            self.area = area;
            self.reading = Reading::Idle;
        }
    }

    fn set_kind(&mut self, kind: Kind) {
        if self.kind != kind {
            self.kind = kind;
            self.reading = Reading::Idle;
        }
    }

    fn selection(&self) -> Option<Rect> {
        let frame = &self.frame;
        match self.kind {
            Kind::Area | Kind::Text => self.area,
            Kind::Screen => Some(Rect {
                x: 0.0,
                y: 0.0,
                width: frame.size.0,
                height: frame.size.1,
            }),
            Kind::Window => self
                .selected
                .and_then(|index| self.windows.get(index))
                .map(|target| target.rect),
        }
    }

    fn window_at(&self, point: Point) -> Option<usize> {
        self.windows
            .iter()
            .position(|target| target.rect.contains((point.x, point.y)))
    }

    fn interaction(&self) -> iced::mouse::Interaction {
        use iced::mouse::Interaction;
        match self.kind {
            Kind::Screen => return Interaction::Idle,
            Kind::Window => return Interaction::Pointer,
            Kind::Area => {}
            Kind::Text => {
                if let Reading::Ready(_) = self.reading
                    && (matches!(self.drag, Some(Drag::Select))
                        || (self.drag.is_none()
                            && self.area.is_some_and(|area| {
                                area.contains((self.cursor.x, self.cursor.y))
                                    && !edges(area, self.cursor).any()
                            })))
                {
                    return Interaction::Text;
                }
            }
        }
        let held = match self.drag {
            Some(Drag::Select) => return Interaction::Text,
            Some(Drag::Move(..)) => return Interaction::Grabbing,
            Some(Drag::New(..)) => return Interaction::Crosshair,
            Some(Drag::Resize(_, held)) => held,
            None => self
                .area
                .map(|area| edges(area, self.cursor))
                .unwrap_or_default(),
        };
        match held {
            Edges(true, _, true, _) | Edges(_, true, _, true) => {
                Interaction::ResizingDiagonallyDown
            }
            Edges(true, _, _, true) | Edges(_, true, true, _) => Interaction::ResizingDiagonallyUp,
            Edges(true, ..) | Edges(_, true, ..) => Interaction::ResizingHorizontally,
            Edges(_, _, true, _) | Edges(_, _, _, true) => Interaction::ResizingVertically,
            _ if self
                .area
                .is_some_and(|area| area.contains((self.cursor.x, self.cursor.y))) =>
            {
                Interaction::Grab
            }
            _ => Interaction::Crosshair,
        }
    }
}

async fn window_picture(
    controls: &enzui_shell::system_controls::SystemControls,
    compositor: &enzui_shell::compositor::Compositor,
    target: Target,
    pointer: bool,
) -> Result<raster::DynamicImage, String> {
    let picture = enzui_shell::capture::grab(controls, &Source::Window(target.id), pointer).await?;
    if !target.rounded {
        return Ok(picture);
    }
    let (radius, power) = compositor.window_rounding().await;
    let scale = picture.width() as f32 / target.rect.width.max(1.0);
    let mut rgba = picture.into_rgba8();
    enzui_shell::capture::round_corners(&mut rgba, radius * scale, power);
    Ok(raster::DynamicImage::ImageRgba8(rgba))
}

fn pixels(handle: &Handle) -> Option<raster::DynamicImage> {
    let Handle::Rgba {
        width,
        height,
        pixels,
        ..
    } = handle
    else {
        return None;
    };
    raster::RgbaImage::from_raw(*width, *height, pixels.to_vec())
        .map(raster::DynamicImage::ImageRgba8)
}

fn handle(image: raster::DynamicImage) -> Handle {
    let rgba = image.into_rgba8();
    Handle::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
}

fn targets(output: &serde_json::Value, clients: &[serde_json::Value]) -> Vec<Target> {
    let number = |value: &serde_json::Value| value.as_f64().unwrap_or(0.0) as f32;
    let workspace = output["activeWorkspace"]["id"].as_i64();
    let (origin_x, origin_y) = (number(&output["x"]), number(&output["y"]));
    let mut found: Vec<(i64, Target)> = clients
        .iter()
        .filter(|client| client["mapped"] != false && client["hidden"] != true)
        .filter(|client| client["monitor"] == output["id"])
        .filter(|client| {
            client["pinned"] == true || client["workspace"]["id"].as_i64() == workspace
        })
        // The shell's own surfaces are not windows to capture.
        .filter(|client| client["pid"].as_u64() != Some(u64::from(std::process::id())))
        .filter_map(|client| {
            let id = match &client["stableId"] {
                serde_json::Value::String(id) => id.clone(),
                serde_json::Value::Number(id) => id.to_string(),
                _ => return None,
            };
            let rect = Rect {
                x: number(&client["at"][0]) - origin_x,
                y: number(&client["at"][1]) - origin_y,
                width: number(&client["size"][0]).max(1.0),
                height: number(&client["size"][1]).max(1.0),
            };
            let title = client["title"]
                .as_str()
                .or_else(|| client["class"].as_str())
                .unwrap_or_else(|| tr("shell-window"))
                .chars()
                .take(120)
                .collect();
            let rounded =
                client["fullscreen"].as_i64().unwrap_or(0) == 0 && client["fullscreen"] != true;
            Some((
                client["focusHistoryID"].as_i64().unwrap_or(i64::MAX),
                Target {
                    id,
                    title,
                    rect,
                    rounded,
                },
            ))
        })
        .collect();
    found.sort_by_key(|(order, _)| *order);
    found
        .into_iter()
        .map(|(_, target)| target)
        .take(64)
        .collect()
}

impl Shell {
    fn wanted_pointer(&self) -> bool {
        self.desired_settings.capture.show_pointer
    }

    pub(crate) fn open_capture(&mut self) -> Task<Message> {
        if !self.capture.screens.is_empty() || self.capture.placing {
            return self.close_capture();
        }
        if self.recording.is_some() {
            return self.stop_recording();
        }
        self.capture.placing = true;
        self.capture.generation = self.capture.generation.wrapping_add(1);
        let generation = self.capture.generation;
        let (had_toast, hide) = self.pause_toasts(true);
        let settle = Duration::from_millis(if had_toast { 180 } else { 0 });
        let (compositor, controls) = (self.compositor.clone(), self.controls.clone());
        let grab = Task::perform(
            async move {
                tokio::time::sleep(settle).await;
                let (outputs, clients) =
                    tokio::join!(compositor.desktop_outputs(), compositor.windows());
                let clients = clients.unwrap_or_default();
                let mut screens = Vec::new();
                let mut pixels = 0.0;
                let mut error = tr("shell-the-screen-could-not-be-captured").to_owned();
                for (index, output) in outputs?.iter().enumerate() {
                    let physical_pixels = output["width"].as_f64().unwrap_or_default()
                        * output["height"].as_f64().unwrap_or_default();
                    // Each retained frame can have two RGBA images.
                    if physical_pixels <= 0.0 || pixels + physical_pixels > 64_000_000.0 {
                        continue;
                    }
                    pixels += physical_pixels;
                    match freeze_screen(&controls, output, &clients, index).await {
                        Ok(screen) => screens.push(screen),
                        Err(reason) => error = reason,
                    }
                }
                if screens.is_empty() {
                    Err(error)
                } else {
                    Ok(screens)
                }
            },
            move |result| Message::Capture(CaptureMessage::Frozen(generation, result)),
        );
        Task::batch([hide, grab])
    }

    pub(crate) fn close_capture(&mut self) -> Task<Message> {
        self.capture.placing = false;
        if let Some(active) = self.capture.active.take()
            && let Some(screen) = self.capture.screens.get(&active)
        {
            self.capture.area = screen.area;
            self.capture.record = screen.record;
            self.capture.kind = screen.kind;
        }
        let (_, toasts) = self.pause_toasts(false);
        Task::batch(
            self.capture
                .screens
                .drain()
                .map(|(id, _)| window::close(id))
                .chain([toasts]),
        )
    }

    pub(crate) fn capture_window(
        &mut self,
        id: window::Id,
        event: &window::Event,
    ) -> Task<Message> {
        match event {
            window::Event::Focused => {
                self.capture.active = Some(id);
                Task::none()
            }
            window::Event::Closed => {
                self.capture.screens.remove(&id);
                self.close_capture()
            }
            window::Event::CloseRequested => self.close_capture(),
            _ => Task::none(),
        }
    }

    // Enter takes the capture; the arrows move the area or choose the next window.
    pub(crate) fn capture_key(
        &mut self,
        id: window::Id,
        key: &iced::keyboard::Key,
    ) -> Task<Message> {
        use iced::keyboard::{Key, key::Named};
        let (dx, dy) = match key {
            Key::Named(Named::Enter) => return self.take_capture(id),
            Key::Named(Named::ArrowLeft) => (-10.0, 0.0),
            Key::Named(Named::ArrowRight) => (10.0, 0.0),
            Key::Named(Named::ArrowUp) => (0.0, -10.0),
            Key::Named(Named::ArrowDown) => (0.0, 10.0),
            _ => return Task::none(),
        };
        let Some(screen) = self.capture.screens.get_mut(&id) else {
            return Task::none();
        };
        let size = screen.frame.size;
        match screen.kind {
            Kind::Area | Kind::Text => {
                if let Some(area) = screen.area {
                    let moved = Rect {
                        x: area.x + dx,
                        y: area.y + dy,
                        ..area
                    };
                    screen.set_area(Some(Rect {
                        x: moved.x.clamp(0.0, (size.0 - moved.width).max(0.0)),
                        y: moved.y.clamp(0.0, (size.1 - moved.height).max(0.0)),
                        ..moved
                    }));
                }
            }
            Kind::Window if !screen.windows.is_empty() => {
                let count = screen.windows.len();
                let current = screen.selected.unwrap_or(0);
                screen.selected = Some(if dx + dy > 0.0 {
                    (current + 1) % count
                } else {
                    (current + count - 1) % count
                });
            }
            _ => {}
        }
        Task::none()
    }

    pub(crate) fn capture_message(&mut self, message: CaptureMessage) -> Task<Message> {
        match message {
            CaptureMessage::Screen => {
                let (compositor, controls, pointer) = (
                    self.compositor.clone(),
                    self.controls.clone(),
                    self.wanted_pointer(),
                );
                let preferences = self.desired_settings.capture.clone();
                let preview = self.desired_settings.notifications.images;
                Task::perform(
                    async move {
                        let output = compositor.focused_output().await?;
                        let name = output["name"]
                            .as_str()
                            .ok_or_else(|| tr("shell-missing-output"))?
                            .to_owned();
                        let image =
                            enzui_shell::capture::grab(&controls, &Source::Output(name), pointer)
                                .await?;
                        keep(image, preferences, &controls, preview).await
                    },
                    |result| Message::Capture(CaptureMessage::Saved(Box::new(result))),
                )
            }
            CaptureMessage::ActiveWindow => {
                let (compositor, controls, pointer) = (
                    self.compositor.clone(),
                    self.controls.clone(),
                    self.wanted_pointer(),
                );
                let preferences = self.desired_settings.capture.clone();
                let preview = self.desired_settings.notifications.images;
                Task::perform(
                    async move {
                        let output = compositor.focused_output().await?;
                        let clients = compositor.windows().await?;
                        let target = targets(&output, &clients)
                            .into_iter()
                            .next()
                            .ok_or_else(|| tr("shell-there-is-no-window-to-capture"))?;
                        let image = window_picture(&controls, &compositor, target, pointer).await?;
                        keep(image, preferences, &controls, preview).await
                    },
                    |result| Message::Capture(CaptureMessage::Saved(Box::new(result))),
                )
            }
            CaptureMessage::Frozen(generation, result) => {
                if !self.capture.placing || generation != self.capture.generation {
                    return Task::none();
                }
                let screens = match result {
                    Ok(screens) => screens,
                    Err(error) => {
                        self.notice = Some(error);
                        return self.close_capture();
                    }
                };
                let prepare = screens.into_iter().map(|mut screen| {
                    let uploads = std::iter::once(screen.frame.plain.clone())
                        .chain(screen.frame.with_pointer.clone())
                        .map(iced::widget::image::allocate);
                    let compositor = self.compositor.clone();
                    Task::batch(uploads).collect().then(move |result| {
                        let Ok(allocations) = result.into_iter().collect::<Result<Vec<_>, _>>()
                        else {
                            return Task::done(Err(
                                tr("shell-the-screen-could-not-be-captured").into()
                            ));
                        };
                        screen.frame.allocations = allocations;
                        let screen = screen.clone();
                        let compositor = compositor.clone();
                        Task::future(async move {
                            let geometry = compositor
                                .prepare_capture_overlay(&screen.frame.output, screen.index)
                                .await?;
                            if (geometry.width, geometry.height) != screen.frame.size {
                                return Err(tr("shell-displays-changed-try-again").into());
                            }
                            Ok(PreparedScreen { screen, geometry })
                        })
                    })
                });
                Task::batch(prepare)
                    .collect()
                    .map(move |result| Message::Capture(CaptureMessage::Placed(generation, result)))
            }
            CaptureMessage::Placed(generation, result) => {
                if !self.capture.placing || generation != self.capture.generation {
                    return Task::none();
                }
                self.capture.placing = false;
                let mut open = Vec::new();
                let mut focus = None;
                let mut error = None;
                for prepared in result {
                    let PreparedScreen { screen, geometry } = match prepared {
                        Ok(prepared) => prepared,
                        Err(reason) => {
                            error = Some(reason);
                            continue;
                        }
                    };
                    let FrozenScreen {
                        index,
                        frame,
                        windows,
                    } = screen;
                    let app_id = format!("dev.enzui.Capture-{index}");
                    let (id, task) =
                        window::open(window_settings(&app_id, geometry.width, geometry.height));
                    if focus.is_none_or(|(first, _)| index < first) {
                        focus = Some((index, id));
                    }
                    let (width, height) = frame.size;
                    let area = self
                        .capture
                        .area
                        .filter(|area| {
                            area.x + area.width <= width && area.y + area.height <= height
                        })
                        .unwrap_or_else(|| Rect {
                            x: (width / 4.0).round(),
                            y: (height / 4.0).round(),
                            width: (width / 2.0).round(),
                            height: (height / 2.0).round(),
                        });
                    let pointer = self.wanted_pointer() && frame.with_pointer.is_some();
                    let selected = (!windows.is_empty()).then_some(0);
                    self.capture.screens.insert(
                        id,
                        CaptureScreen {
                            frame,
                            record: self.capture.record && self.capture.kind != Kind::Text,
                            kind: self.capture.kind,
                            pointer,
                            area: Some(area),
                            drag: None,
                            cursor: Point::ORIGIN,
                            windows,
                            selected,
                            reading: Reading::Idle,
                            reads: 0,
                            pressed_area: None,
                        },
                    );
                    open.push(task.map(Message::Opened));
                }
                if let Some((_, id)) = focus {
                    self.capture.active = Some(id);
                    // Text mode reads the remembered area right away.
                    let read = if self.capture.kind == Kind::Text {
                        self.start_reading(id)
                    } else {
                        Task::none()
                    };
                    Task::batch(open).chain(window::gain_focus(id)).chain(read)
                } else {
                    self.notice = error;
                    self.close_capture()
                }
            }
            CaptureMessage::On(id, action) => self.capture_action(id, action),
            CaptureMessage::StartRecording(target) => self.start_recording(target),
            CaptureMessage::Saved(result) => {
                match *result {
                    Ok(screenshot) => {
                        let fallback = screenshot.fallback().to_owned();
                        if !self.notification.send(Command::PostCapture(screenshot)) {
                            self.notice = Some(fallback);
                        }
                    }
                    Err(error) => self.notice = Some(error),
                }
                Task::none()
            }
        }
    }

    fn capture_action(&mut self, id: window::Id, action: CaptureAction) -> Task<Message> {
        let Some(screen) = self.capture.screens.get_mut(&id) else {
            return Task::none();
        };
        self.capture.active = Some(id);
        match action {
            CaptureAction::Record(record) => {
                screen.record = record;
                // Text is a mode of its own; Screenshot and Record leave it.
                if screen.kind == Kind::Text {
                    screen.set_kind(Kind::Area);
                }
                Task::none()
            }
            CaptureAction::Kind(kind) => {
                let entering = kind == Kind::Text && screen.kind != Kind::Text;
                screen.set_kind(kind);
                if kind == Kind::Text {
                    screen.record = false;
                }
                if entering && screen.area.is_some() {
                    return self.start_reading(id);
                }
                Task::none()
            }
            CaptureAction::Pointer(on) => {
                screen.pointer = on && screen.frame.with_pointer.is_some();
                Task::none()
            }
            CaptureAction::Moved(point) => {
                screen.cursor = point;
                let size = screen.frame.size;
                let clamp = |point: Point| (point.x.clamp(0.0, size.0), point.y.clamp(0.0, size.1));
                match (screen.kind, screen.drag) {
                    (Kind::Window, _) => {
                        if let Some(index) = screen.window_at(point) {
                            screen.selected = Some(index);
                        }
                    }
                    (Kind::Text, Some(Drag::Select)) => {
                        if let Reading::Ready(selection) = &mut screen.reading {
                            selection.focus = text::word_at(&selection.page, point);
                            selection.copied = false;
                        }
                    }
                    (Kind::Area | Kind::Text, Some(Drag::New(from, _))) => {
                        screen.set_area(Some(Rect::spanning(clamp(from), clamp(point))));
                    }
                    (
                        Kind::Area | Kind::Text,
                        Some(Drag::Resize(from, Edges(left, right, top, bottom))),
                    ) => {
                        let (x0, x1) = (
                            if left { point.x } else { from.x },
                            if right { point.x } else { from.x + from.width },
                        );
                        let (y0, y1) = (
                            if top { point.y } else { from.y },
                            if bottom {
                                point.y
                            } else {
                                from.y + from.height
                            },
                        );
                        screen.set_area(Some(Rect::spanning(
                            clamp(Point::new(x0, y0)),
                            clamp(Point::new(x1, y1)),
                        )));
                    }
                    (Kind::Area | Kind::Text, Some(Drag::Move(dx, dy))) => {
                        if let Some(area) = screen.area {
                            screen.set_area(Some(Rect {
                                x: (point.x - dx).clamp(0.0, (size.0 - area.width).max(0.0)),
                                y: (point.y - dy).clamp(0.0, (size.1 - area.height).max(0.0)),
                                ..area
                            }));
                        }
                    }
                    _ => {}
                }
                Task::none()
            }
            CaptureAction::Pressed => {
                let point = screen.cursor;
                match screen.kind {
                    Kind::Window => {
                        if let Some(index) = screen.window_at(point) {
                            screen.selected = Some(index);
                        }
                    }
                    Kind::Text
                        if matches!(screen.reading, Reading::Ready(_))
                            && screen.area.is_some_and(|area| {
                                area.contains((point.x, point.y)) && !edges(area, point).any()
                            }) =>
                    {
                        if let Reading::Ready(selection) = &mut screen.reading {
                            let word = text::word_at(&selection.page, point);
                            selection.anchor = word;
                            selection.focus = word;
                            selection.copied = false;
                        }
                        screen.drag = Some(Drag::Select);
                    }
                    Kind::Area | Kind::Text => {
                        screen.pressed_area = screen.area;
                        screen.drag = Some(match screen.area {
                            Some(area) => match edges(area, point) {
                                held if held.any() => Drag::Resize(area, held),
                                _ if area.contains((point.x, point.y)) => {
                                    Drag::Move(point.x - area.x, point.y - area.y)
                                }
                                _ => Drag::New(point, Some(area)),
                            },
                            None => Drag::New(point, None),
                        });
                    }
                    Kind::Screen => {}
                }
                Task::none()
            }
            CaptureAction::Released => {
                let drag = screen.drag.take();
                if let Some(Drag::New(from, before)) = drag
                    && (from.x - screen.cursor.x).abs() < 4.0
                    && (from.y - screen.cursor.y).abs() < 4.0
                    && before.is_some()
                {
                    screen.set_area(before);
                }
                // Text mode reads a new or changed area as soon as it is let go.
                if screen.kind == Kind::Text
                    && !matches!(drag, None | Some(Drag::Select))
                    && (screen.area != screen.pressed_area
                        || !matches!(screen.reading, Reading::Ready(_) | Reading::Working(_)))
                {
                    return self.start_reading(id);
                }
                Task::none()
            }
            CaptureAction::Recognized(serial, result) => {
                if screen.reading == Reading::Working(serial) {
                    screen.reading = match result {
                        Ok(page) => Reading::Ready(Selection {
                            page,
                            ..Selection::default()
                        }),
                        Err(problem) => Reading::Problem(problem),
                    };
                }
                Task::none()
            }
            CaptureAction::CopyText { all } => self.copy_text(id, all),
            CaptureAction::GetTextModel => {
                let close = self.close_capture();
                close.chain(Task::done(Message::SettingsPage(
                    enzui_shell::ai_services::ServiceId::Ocr.row_route(),
                )))
            }
            CaptureAction::Take => self.take_capture(id),
            CaptureAction::Close => self.close_capture(),
            CaptureAction::Settings => {
                let close = self.close_capture();
                close.chain(Task::done(Message::SettingsPage("capture")))
            }
            CaptureAction::Ignore => Task::none(),
        }
    }

    fn take_capture(&mut self, id: window::Id) -> Task<Message> {
        let Some(screen) = self.capture.screens.get(&id) else {
            return Task::none();
        };
        if screen.kind == Kind::Text {
            return match screen.reading {
                Reading::Ready(_) => self.copy_text(id, false),
                Reading::Working(_) => Task::none(),
                _ => self.start_reading(id),
            };
        }
        let Some(selection) = screen.selection() else {
            self.notice = Some(tr("shell-choose-a-window-first").into());
            return Task::none();
        };
        let frame = screen.frame.clone();
        let kind = screen.kind;
        let record = screen.record;
        let pointer = screen.pointer;
        let window = (kind == Kind::Window)
            .then(|| {
                screen
                    .selected
                    .and_then(|index| screen.windows.get(index).cloned())
            })
            .flatten();
        self.capture.active = Some(id);
        let close = self.close_capture();
        if record {
            let target = match kind {
                Kind::Screen => enzui_shell::recording::Target::Output(frame.output),
                _ => enzui_shell::recording::Target::Area(
                    selection
                        .clamped(frame.size.0, frame.size.1)
                        .geometry(frame.origin),
                ),
            };
            let start = Task::perform(
                async { tokio::time::sleep(Duration::from_millis(300)).await },
                move |()| Message::Capture(CaptureMessage::StartRecording(target)),
            );
            return close.chain(start);
        }
        let (controls, compositor, preferences) = (
            self.controls.clone(),
            self.compositor.clone(),
            self.desired_settings.capture.clone(),
        );
        let image = if pointer {
            frame
                .with_pointer
                .clone()
                .unwrap_or_else(|| frame.plain.clone())
        } else {
            frame.plain.clone()
        };
        let preview = self.desired_settings.notifications.images;
        let shot = Task::perform(
            async move {
                let picture = match (kind, window) {
                    // The window's own content, even where it was covered.
                    (Kind::Window, Some(target)) => {
                        window_picture(&controls, &compositor, target, pointer).await?
                    }
                    (Kind::Screen, _) => tokio::task::spawn_blocking(move || pixels(&image))
                        .await
                        .ok()
                        .flatten()
                        .ok_or_else(|| tr("shell-the-capture-could-not-be-read"))?,
                    _ => tokio::task::spawn_blocking(move || {
                        pixels(&image).map(|picture| {
                            enzui_shell::capture::crop(&picture, selection, frame.size.0)
                        })
                    })
                    .await
                    .ok()
                    .flatten()
                    .ok_or_else(|| tr("shell-the-capture-could-not-be-read"))?,
                };
                keep(picture, preferences, &controls, preview).await
            },
            |result| Message::Capture(CaptureMessage::Saved(Box::new(result))),
        );
        close.chain(shot)
    }
}

impl Shell {
    /// Recognizes the text in the screen's area.
    fn start_reading(&mut self, id: window::Id) -> Task<Message> {
        let Some(screen) = self.capture.screens.get_mut(&id) else {
            return Task::none();
        };
        let (width, height) = screen.frame.size;
        let Some(area) = screen.area.map(|area| area.clamped(width, height)) else {
            return Task::none();
        };
        screen.reads += 1;
        let serial = screen.reads;
        screen.reading = Reading::Working(serial);
        let read = text::reading_area(area, width, height);
        let image = screen.frame.plain.clone();
        Task::perform(
            async move {
                let crop = tokio::task::spawn_blocking(move || {
                    pixels(&image).map(|picture| {
                        enzui_shell::capture::crop(&picture, read, width).into_rgba8()
                    })
                })
                .await
                .ok()
                .flatten()
                .ok_or(Problem::Failed)?;
                let (w, h) = crop.dimensions();
                let result = text::recognize(w, h, crop.into_raw()).await?;
                Ok(text::page(&result, read, area))
            },
            move |result| {
                Message::Capture(CaptureMessage::On(
                    id,
                    CaptureAction::Recognized(serial, result),
                ))
            },
        )
    }

    /// Copies the selected words, or all of them.
    fn copy_text(&mut self, id: window::Id, all: bool) -> Task<Message> {
        let Some(screen) = self.capture.screens.get_mut(&id) else {
            return Task::none();
        };
        let Reading::Ready(selection) = &mut screen.reading else {
            return Task::none();
        };
        let copied = if all {
            text::joined(&selection.page.words)
        } else {
            selection.text()
        };
        if copied.is_empty() {
            return Task::none();
        }
        selection.copied = true;
        // Written while the overlay still has focus, so the compositor
        // accepts it as this desktop's selection.
        let write = iced::clipboard::write(copied)
            .map(move |_| Message::Capture(CaptureMessage::On(id, CaptureAction::Ignore)));
        if all {
            return write.chain(self.close_capture());
        }
        write
    }

    /// Ctrl+A selects every recognized word; Ctrl+C copies the selection.
    pub(crate) fn capture_shortcut(&mut self, id: window::Id, key: char) -> Task<Message> {
        let Some(screen) = self.capture.screens.get_mut(&id) else {
            return Task::none();
        };
        let Reading::Ready(selection) = &mut screen.reading else {
            return Task::none();
        };
        match key {
            'a' => {
                selection.select_all();
                selection.copied = false;
                Task::none()
            }
            'c' => self.copy_text(id, false),
            _ => Task::none(),
        }
    }
}

async fn freeze_screen(
    controls: &enzui_shell::system_controls::SystemControls,
    output: &serde_json::Value,
    clients: &[serde_json::Value],
    index: usize,
) -> Result<FrozenScreen, String> {
    let name = output["name"]
        .as_str()
        .ok_or_else(|| tr("shell-missing-output"))?;
    let scale = output["scale"]
        .as_f64()
        .filter(|scale| *scale > 0.0)
        .ok_or_else(|| tr("shell-missing-output-scale"))?;
    let size = (
        (output["width"].as_f64().unwrap_or_default() / scale).round() as f32,
        (output["height"].as_f64().unwrap_or_default() / scale).round() as f32,
    );
    let origin = (
        output["x"].as_i64().unwrap_or_default() as i32,
        output["y"].as_i64().unwrap_or_default() as i32,
    );
    let source = Source::Output(name.into());
    let (plain, with_pointer) = tokio::join!(
        enzui_shell::capture::grab(controls, &source, false),
        enzui_shell::capture::grab(controls, &source, true),
    );
    Ok(FrozenScreen {
        index,
        frame: Frame {
            output: name.into(),
            origin,
            size,
            plain: handle(plain?),
            with_pointer: with_pointer.ok().map(handle),
            allocations: Vec::new(),
        },
        windows: targets(output, clients),
    })
}

async fn keep(
    image: raster::DynamicImage,
    preferences: enzui_shell::capture::Preferences,
    controls: &enzui_shell::system_controls::SystemControls,
    preview: bool,
) -> Result<CaptureNotice, String> {
    let tool = enzui_shell::capture::clipboard_tool(controls);
    tokio::task::spawn_blocking(move || {
        let saved = enzui_shell::capture::keep(&image, &preferences, tool.as_deref())?;
        Ok(CaptureNotice::screenshot(saved, &image, preview))
    })
    .await
    .map_err(|_| tr("shell-the-screenshot-could-not-be-saved"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_capture() -> (Shell, window::Id) {
        let compositor = enzui_shell::compositor::Compositor::new(
            "/usr/bin/true".into(),
            "fixture".into(),
        )
        .unwrap();
        let mut shell = Shell::new(compositor, "/".into()).0;
        let id = window::Id::unique();
        shell.capture.screens.insert(
            id,
            CaptureScreen {
                frame: Frame {
                    output: "fixture".into(),
                    origin: (0, 0),
                    size: (320.0, 240.0),
                    plain: Handle::from_rgba(1, 1, vec![0; 4]),
                    with_pointer: None,
                    allocations: Vec::new(),
                },
                record: false,
                kind: Kind::Text,
                pointer: false,
                area: Some(Rect::spanning((30.0, 30.0), (130.0, 130.0))),
                drag: None,
                cursor: Point::new(130.0, 80.0),
                windows: Vec::new(),
                selected: None,
                reading: Reading::Working(1),
                reads: 1,
                pressed_area: None,
            },
        );
        (shell, id)
    }

    fn page() -> text::Page {
        text::Page {
            words: vec![text::Word {
                text: "Sample".into(),
                rect: Rect::spanning((45.0, 60.0), (85.0, 78.0)),
                line: 0,
                block: 0,
            }],
        }
    }

    #[test]
    fn capture_ocr_discards_a_result_when_its_area_changes_during_drag() {
        let (mut shell, id) = text_capture();
        let _ = shell.capture_action(id, CaptureAction::Pressed);
        let _ = shell.capture_action(id, CaptureAction::Moved(Point::new(75.0, 80.0)));
        let _ = shell.capture_action(id, CaptureAction::Recognized(1, Ok(page())));
        assert_eq!(shell.capture.screens[&id].reading, Reading::Idle);
        let _ = shell.capture_action(id, CaptureAction::Released);
        assert_eq!(shell.capture.screens[&id].reading, Reading::Working(2));
        let _ = shell.capture_action(id, CaptureAction::Recognized(2, Ok(page())));
        assert!(matches!(shell.capture.screens[&id].reading, Reading::Ready(_)));
    }

    #[test]
    fn capture_ocr_discards_results_when_switching_to_screenshot_or_recording() {
        for action in [
            CaptureAction::Kind(Kind::Screen),
            CaptureAction::Record(true),
            CaptureAction::Record(false),
        ] {
            let (mut shell, id) = text_capture();
            let _ = shell.capture_action(id, CaptureAction::Recognized(1, Ok(page())));
            let _ = shell.capture_action(id, action);
            let _ = shell.capture_shortcut(id, 'c');
            assert_eq!(shell.capture.screens[&id].reading, Reading::Idle);
            assert_ne!(shell.capture.screens[&id].kind, Kind::Text);
        }
    }
}

/// The Text mode shortcut letter (`a` or `c`) for a key press with Ctrl. A
/// non-Latin layout reaches it by the key's position, as on other desktops.
pub(crate) fn text_shortcut(
    key: &iced::keyboard::Key,
    physical_key: iced::keyboard::key::Physical,
    modifiers: iced::keyboard::Modifiers,
) -> Option<char> {
    if !modifiers.control() || modifiers.alt() {
        return None;
    }
    key.to_latin(physical_key)
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| matches!(c, 'a' | 'c'))
}

#[cfg(test)]
mod shortcut_tests {
    use super::text_shortcut;
    use iced::keyboard::key::{Code, Physical};
    use iced::keyboard::{Key, Modifiers};

    #[test]
    fn text_shortcuts_follow_the_key_position_on_non_latin_layouts() {
        let ctrl = Modifiers::CTRL;
        let at = |text: &str, code| {
            text_shortcut(&Key::Character(text.into()), Physical::Code(code), ctrl)
        };
        assert_eq!(at("ф", Code::KeyA), Some('a'));
        assert_eq!(at("с", Code::KeyC), Some('c'));
        assert_eq!(at("ψ", Code::KeyC), Some('c'));
        assert_eq!(at("C", Code::KeyC), Some('c'));
        // AZERTY: the A key types "q", and Ctrl+Q is not Select all.
        assert_eq!(at("q", Code::KeyA), None);
        assert_eq!(at("a", Code::KeyQ), Some('a'));
        assert_eq!(
            text_shortcut(
                &Key::Character("ф".into()),
                Physical::Code(Code::KeyA),
                Modifiers::empty()
            ),
            None
        );
    }
}
