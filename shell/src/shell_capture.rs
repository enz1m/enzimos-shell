use super::{Message, Shell, window_settings};
use enzui_shell::capture::{Rect, Source};
use enzui_shell::compositor::ControlGeometry;
use enzui_shell::i18n::tr;
use enzui_shell::notifications::{capture::CaptureNotice, server::Command};
use iced::widget::image::Handle;
use iced::{Point, Task, window};

mod view;
use std::{collections::HashMap, time::Duration};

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
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    New(Point, Option<Rect>),
    Resize(Rect, Edges),
    Move(f32, f32),
}

// The edges of the area under the pointer: left, right, top, bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Edges(bool, bool, bool, bool);

impl Edges {
    fn any(self) -> bool {
        self.0 || self.1 || self.2 || self.3
    }
}

// Which edges of `area` a press at `point` takes hold of; near a corner two.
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

// A window that can be chosen, in the output's logical pixels.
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
    Saved(Result<CaptureNotice, String>),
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
}

impl Capture {
    pub(crate) fn owns(&self, id: window::Id) -> bool {
        self.screens.contains_key(&id)
    }
}

impl CaptureScreen {
    fn selection(&self) -> Option<Rect> {
        let frame = &self.frame;
        match self.kind {
            Kind::Area => self.area,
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

    // The pointer's shape: what pressing here would do.
    fn interaction(&self) -> iced::mouse::Interaction {
        use iced::mouse::Interaction;
        match self.kind {
            Kind::Screen => return Interaction::Idle,
            Kind::Window => return Interaction::Pointer,
            Kind::Area => {}
        }
        let held = match self.drag {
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

// A window's own picture, its corners transparent as they are rounded on
// screen.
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

// The windows on `output`'s visible desktop, the most recently used first.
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
            Kind::Area => {
                if let Some(area) = screen.area.as_mut() {
                    let moved = Rect {
                        x: area.x + dx,
                        y: area.y + dy,
                        ..*area
                    };
                    *area = Rect {
                        x: moved.x.clamp(0.0, (size.0 - moved.width).max(0.0)),
                        y: moved.y.clamp(0.0, (size.1 - moved.height).max(0.0)),
                        ..moved
                    };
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
                    |result| Message::Capture(CaptureMessage::Saved(result)),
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
                    |result| Message::Capture(CaptureMessage::Saved(result)),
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
                            record: self.capture.record,
                            kind: self.capture.kind,
                            pointer,
                            area: Some(area),
                            drag: None,
                            cursor: Point::ORIGIN,
                            windows,
                            selected,
                        },
                    );
                    open.push(task.map(Message::Opened));
                }
                if let Some((_, id)) = focus {
                    self.capture.active = Some(id);
                    Task::batch(open).chain(window::gain_focus(id))
                } else {
                    self.notice = error;
                    self.close_capture()
                }
            }
            CaptureMessage::On(id, action) => self.capture_action(id, action),
            CaptureMessage::StartRecording(target) => self.start_recording(target),
            CaptureMessage::Saved(result) => {
                match result {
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
                Task::none()
            }
            CaptureAction::Kind(kind) => {
                screen.kind = kind;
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
                    // The window under the pointer is the one chosen.
                    (Kind::Window, _) => {
                        if let Some(index) = screen.window_at(point) {
                            screen.selected = Some(index);
                        }
                    }
                    (Kind::Area, Some(Drag::New(from, _))) => {
                        screen.area = Some(Rect::spanning(clamp(from), clamp(point)));
                    }
                    (Kind::Area, Some(Drag::Resize(from, Edges(left, right, top, bottom)))) => {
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
                        screen.area = Some(Rect::spanning(
                            clamp(Point::new(x0, y0)),
                            clamp(Point::new(x1, y1)),
                        ));
                    }
                    (Kind::Area, Some(Drag::Move(dx, dy))) => {
                        if let Some(area) = screen.area.as_mut() {
                            area.x = (point.x - dx).clamp(0.0, (size.0 - area.width).max(0.0));
                            area.y = (point.y - dy).clamp(0.0, (size.1 - area.height).max(0.0));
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
                    Kind::Area => {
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
                // A click without a drag keeps the area there was.
                if let Some(Drag::New(from, before)) = screen.drag.take()
                    && (from.x - screen.cursor.x).abs() < 4.0
                    && (from.y - screen.cursor.y).abs() < 4.0
                    && before.is_some()
                {
                    screen.area = before;
                }
                Task::none()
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
            |result| Message::Capture(CaptureMessage::Saved(result)),
        );
        close.chain(shot)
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
