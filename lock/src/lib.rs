//! Compositor-enforced lock screen and greetd greeter.
//!
//! The lock survives client failure. Stdout reports `locked` after compositor acknowledgement,
//! `rejected` for a refused lock, and `authenticated` for a managed unlock request or
//! `unlocked` after an ordinary unlock.
//! The greeter authenticates through greetd before starting the selected session.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
mod access;
mod accounts;
mod alarms;
mod appearance;
mod auth;
mod avatars;
mod background;
mod clock_widgets;
mod exec;
mod face;
mod faillock;
mod fingerprint;
mod gpu;
mod greetd;
mod greeter_session;
mod keys;
mod legibility;
mod live_background;
mod look;
mod media;
#[cfg(feature = "greeter-preview")]
mod preview;
mod primary_display;
mod software;
mod switch;
mod wayland_events;
#[cfg(feature = "greeter-preview")]
pub use preview::run as run_preview;
mod ui;

use std::io::{Read as _, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use iced_runtime::user_interface::{self, UserInterface};
use iced_wgpu::{
    Engine, Renderer as WgpuRenderer,
    graphics::{Shell as GraphicsShell, Viewport},
    wgpu,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    protocol::{
        wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry,
        wl_seat, wl_shm, wl_shm_pool, wl_surface, wl_touch,
    },
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

#[allow(
    dead_code,
    non_camel_case_types,
    non_upper_case_globals,
    unused_imports,
    clippy::all,
    clippy::pedantic,
    reason = "Wayland scanner generates protocol bindings with upstream naming and signatures."
)]
mod lock_focus_protocol {
    use wayland_client;
    use wayland_client::protocol::*;
    pub(super) mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../protocols/enzui-lock-focus-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("../protocols/enzui-lock-focus-v1.xml");
}
use lock_focus_protocol::enzui_lock_focus_v1::EnzuiLockFocusV1;

static SWITCH_FAILED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

type IcedRenderer = iced::Renderer;

struct Output {
    output: wl_output::WlOutput,
    global: u32,
    removed: bool,
    name: String,
    scale: i32,
    mode: (i32, i32),
    capture: Option<Capture>,
}

// Screencopy allocates the compositor-requested buffer in a memfd.
struct Capture {
    frame: Option<ZwlrScreencopyFrameV1>,
    format: Option<(wl_shm::Format, u32, u32, u32)>,
    memfd: Option<OwnedFd>,
    buffer: Option<wl_buffer::WlBuffer>,
    y_invert: bool,
    done: Option<Option<background::Picture>>,
}

struct WallpaperFade {
    previous: ui::Images,
    last: Instant,
    elapsed: Duration,
}

impl WallpaperFade {
    const DURATION: Duration = Duration::from_millis(200);

    fn advance(&mut self, now: Instant) -> f32 {
        // A slow first texture upload must not consume the entire transition.
        let step = now
            .saturating_duration_since(self.last)
            .min(Self::DURATION / 4);
        self.last = now;
        self.elapsed += step;
        self.elapsed.as_secs_f32() / Self::DURATION.as_secs_f32()
    }
}

struct Surface {
    output: usize,
    surface: wl_surface::WlSurface,
    lock_surface: Option<ExtSessionLockSurfaceV1>,
    size: (u32, u32),
    configured: bool,
    gpu: Option<SurfaceGpu>,
    images: Option<ui::Images>,
    fade: Option<WallpaperFade>,
    backdrop_ready: bool,
    cursor: iced::mouse::Cursor,
    events: Vec<iced::Event>,
    cache: user_interface::Cache,
    /// The local minute the surface last showed; see [`clock_minute`].
    drawn: Option<i64>,
    buffer_scale: i32,
    fractional: Option<Fractional>,
    /// The physical size the surface's backdrop was last requested at.
    backdrop: Option<(u32, u32)>,
    software_pending: usize,
    /// When the frame callback asked for with the last present was
    /// requested, until the compositor answers it.
    frame_pending: Option<Instant>,
    /// A change arrived while the surface could not draw; see [`frame_pass`].
    stale: bool,
    /// A frame that hides the desktop completely was presented.
    opaque: bool,
}

// A buffer at the preferred scale, rounded as winit rounds it, shown at the
// logical size through a viewport.
struct Fractional {
    scale: WpFractionalScaleV1,
    viewport: WpViewport,
    preferred: Option<u32>,
    destination: Option<(u32, u32)>,
}

/// The wp_fractional_scale_v1 denominator.
const SCALE_DENOMINATOR: u32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scale {
    /// A `wl_surface.set_buffer_scale` factor.
    Integer(u32),
    /// A preferred scale in 120ths, presented through a viewport.
    Fractional(u32),
}

impl Scale {
    fn factor(self) -> f32 {
        match self {
            Self::Integer(scale) => scale as f32,
            Self::Fractional(scale) => scale as f32 / SCALE_DENOMINATOR as f32,
        }
    }

    fn physical(self, (width, height): (u32, u32)) -> (u32, u32) {
        let apply = |length: u32| match self {
            Self::Integer(scale) => length.saturating_mul(scale),
            Self::Fractional(scale) => {
                let scaled = (u64::from(length) * u64::from(scale)
                    + u64::from(SCALE_DENOMINATOR / 2))
                    / u64::from(SCALE_DENOMINATOR);
                u32::try_from(scaled).unwrap_or(u32::MAX)
            }
        };
        (apply(width).max(1), apply(height).max(1))
    }
}

impl Surface {
    fn scale(&self, outputs: &[Output]) -> Scale {
        match self.fractional.as_ref().and_then(|f| f.preferred) {
            Some(preferred) => Scale::Fractional(preferred),
            None => Scale::Integer(outputs[self.output].scale.max(1) as u32),
        }
    }

    fn physical(&self, outputs: &[Output]) -> (u32, u32) {
        self.scale(outputs).physical(self.size)
    }

    // Buffer scale and viewport are double-buffered: a change needs a new
    // frame to take effect, even when the buffer size stays the same.
    fn apply_scale(&mut self, scale: Scale) -> bool {
        let mut changed = false;
        let buffer_scale = match scale {
            Scale::Integer(scale) => scale as i32,
            Scale::Fractional(_) => 1,
        };
        if self.buffer_scale != buffer_scale {
            self.buffer_scale = buffer_scale;
            self.surface.set_buffer_scale(buffer_scale);
            changed = true;
        }
        if let Some(fractional) = &mut self.fractional {
            let destination = matches!(scale, Scale::Fractional(_)).then_some(self.size);
            if fractional.destination != destination {
                fractional.destination = destination;
                let (width, height) = destination.map_or((-1, -1), |(w, h)| (w as i32, h as i32));
                fractional.viewport.set_destination(width, height);
                changed = true;
            }
        }
        changed
    }
}

struct SurfaceGpu {
    surface: Option<wgpu::Surface<'static>>,
    renderer: IcedRenderer,
    format: wgpu::TextureFormat,
    physical: (u32, u32),
}

impl SurfaceGpu {
    fn software(physical: (u32, u32)) -> Self {
        Self {
            surface: None,
            renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(renderer_settings())),
            format: wgpu::TextureFormat::Bgra8Unorm,
            physical,
        }
    }
}

struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wl_seat::WlSeat>,
    lock_manager: Option<ExtSessionLockManagerV1>,
    lock_focus: Option<EnzuiLockFocusV1>,
    screencopy: Option<ZwlrScreencopyManagerV1>,
    cursor_shape: Option<WpCursorShapeManagerV1>,
    fractional_scale: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    outputs: Vec<Output>,
    lock: Option<ExtSessionLockV1>,
    /// When the compositor confirmed the lock.
    locked: Option<Instant>,
    finished: bool,
    surfaces: Vec<Surface>,
    keyboard: Option<keys::Keyboard>,
    wl_keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    touch: Option<wl_touch::WlTouch>,
    contact: Option<wayland_events::Contact>,
    pointer_shape: Option<WpCursorShapeDeviceV1>,
    pointer_surface: Option<usize>,
    pointer_serial: Option<u32>,
    pointer_activity: Option<Instant>,
    // Where the pointer entered; only real movement away from it wakes the
    // prompt, not the pointer merely resting over the lock surface.
    pointer_origin: Option<(f64, f64)>,
    repeat: (i32, i32),
    held: Option<(u32, Instant)>,
    lost_focus: bool,
    keys: Vec<keys::Key>,
    input: bool,
}

fn update_surface_input(
    interface: &mut UserInterface<'_, ui::Message, iced::Theme, IcedRenderer>,
    events: &[iced::Event],
    pointer: iced::mouse::Cursor,
    renderer: &mut IcedRenderer,
    messages: &mut iced_wgpu::core::shell::Bus<ui::Message>,
    now: Instant,
) -> bool {
    // The frame event advances the controls' hover and press fades.
    let frame = iced::Event::Window(iced::window::Event::RedrawRequested(now));
    let mut moving = false;
    for event in events.iter().chain([&frame]) {
        let cursor = match event {
            iced::Event::Touch(
                iced::touch::Event::FingerPressed { position, .. }
                | iced::touch::Event::FingerMoved { position, .. }
                | iced::touch::Event::FingerLifted { position, .. }
                | iced::touch::Event::FingerLost { position, .. },
            ) => iced::mouse::Cursor::Available(*position),
            _ => pointer,
        };
        let (state, _) = interface.update(
            &iced::window::Headless,
            &iced_wgpu::core::shell::Waker::noop(),
            std::slice::from_ref(event),
            cursor,
            renderer,
            messages,
        );
        moving = matches!(
            state,
            user_interface::State::Updated {
                redraw_request: iced::window::RedrawRequest::NextFrame,
                ..
            }
        );
    }
    moving
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn wait(
    connection: &Connection,
    queue: &mut EventQueue<State>,
    state: &mut State,
    limit: Duration,
    wake: Option<&OwnedFd>,
    ready: impl Fn(&State) -> bool,
) -> Result<bool, String> {
    let deadline = Instant::now() + limit;
    while !ready(state) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        pump(
            connection,
            queue,
            state,
            left.min(Duration::from_millis(50)),
            wake.map(AsFd::as_fd),
        )?;
    }
    Ok(true)
}

/// How long a lock with nothing moving may sleep: until the clock shows a new
/// minute or the prompt's idle timeout fades it, whichever comes first.
/// Input, frames and the compositor wake it sooner.
fn rest(ui: &ui::Ui, now: Instant, refresh: Option<Instant>) -> Duration {
    use chrono::Timelike as _;
    let clock = chrono::Local::now();
    let into_minute = Duration::from_secs(u64::from(clock.second()))
        + Duration::from_nanos(u64::from(clock.nanosecond().min(999_999_999)));
    let minute = Duration::from_secs(60).saturating_sub(into_minute) + Duration::from_millis(20);
    let prompt = ui
        .last_input
        .map(|at| (at + ui::PROMPT_IDLE).saturating_duration_since(now))
        .filter(|left| !left.is_zero())
        .map_or(minute, |left| left + Duration::from_millis(20));
    let hint = refresh.map_or(minute, |due| due.saturating_duration_since(now));
    minute.min(prompt).min(hint).max(Duration::from_millis(5))
}

/// Space or Enter can wake a dismissed prompt without submitting an empty answer.
fn take_wake_key(resting: bool, keys: &mut Vec<keys::Key>) -> bool {
    let consume = resting
        && (matches!(keys.first(), Some(keys::Key::Enter))
            || matches!(keys.first(), Some(keys::Key::Text(text)) if text == " "));
    if consume {
        keys.remove(0);
    }
    consume
}

const GPU_WAIT: Duration = Duration::from_millis(600);
/// How long a see-through lock waits for its backdrops before fading in over black.
const REVEAL_WAIT: Duration = Duration::from_secs(1);
/// Input after this long without any starts another face attempt by itself.
const FACE_QUIET: Duration = Duration::from_secs(30);
/// The same wait for a lock that starts over its opaque desktop capture.
const CAPTURED_REVEAL_WAIT: Duration = Duration::from_secs(5);
/// How long a confirmed lock waits for an opaque frame on every output before reporting.
const OPAQUE_WAIT: Duration = Duration::from_secs(3);

fn lock_can_report(
    sleeping: bool,
    acknowledged: Option<Duration>,
    outputs: impl IntoIterator<Item = (bool, bool)>,
) -> bool {
    acknowledged.is_some_and(|elapsed| {
        (!sleeping && elapsed >= OPAQUE_WAIT)
            || outputs
                .into_iter()
                .all(|(configured, opaque)| opaque || (!sleeping && !configured))
    })
}

struct SurfaceReveal {
    removed: bool,
    configured: bool,
    backdrop: bool,
}

// A removed output never configures its surface, and a surface configured
// late gets its backdrop late, so neither holds back the fade-in.
fn reveal_due(
    surfaces: impl IntoIterator<Item = SurfaceReveal>,
    waited: Duration,
    limit: Duration,
) -> bool {
    waited >= limit
        || surfaces
            .into_iter()
            .all(|s| s.removed || !s.configured || s.backdrop)
}

/// How long a surface waits for its frame callback before drawing anyway.
const FRAME_FALLBACK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    /// The surface waits for the compositor (its frame callback, or a
    /// software buffer it still holds).
    Wait,
    /// Nothing changed and the clock still shows the current minute.
    Skip,
    Draw,
}

// Retain consumed redraw requests while waiting for a frame callback.
fn frame_pass(stale: &mut bool, waiting: bool, changed: bool, current: bool) -> Pass {
    if waiting {
        *stale |= changed;
        Pass::Wait
    } else if changed || *stale || !current {
        Pass::Draw
    } else {
        Pass::Skip
    }
}

/// The local wall-clock minute: a new one changes what the clock and date
/// show, including across a time-zone change.
fn clock_minute() -> i64 {
    chrono::Local::now()
        .naive_local()
        .and_utc()
        .timestamp()
        .div_euclid(60)
}

/// Empties a nonblocking wake pipe; false once its writer has closed it.
fn drain_open(wake: &OwnedFd) -> bool {
    let mut drained = [0_u8; 64];
    loop {
        match rustix::io::read(wake, &mut drained) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(_) => return true,
        }
    }
}

/// Dispatches compositor events, waiting up to `timeout` for them or for
/// any of `also` to become readable.
fn pump<'a>(
    connection: &Connection,
    queue: &mut EventQueue<State>,
    state: &mut State,
    timeout: Duration,
    also: impl IntoIterator<Item = std::os::fd::BorrowedFd<'a>>,
) -> Result<(), String> {
    queue
        .dispatch_pending(state)
        .map_err(|_| tr("shell-lost-the-compositor"))?;
    connection
        .flush()
        .map_err(|_| tr("shell-lost-the-compositor"))?;
    if let Some(guard) = connection.prepare_read() {
        let fd = guard.connection_fd();
        let mut fds = vec![rustix::event::PollFd::new(
            &fd,
            rustix::event::PollFlags::IN,
        )];
        let also: Vec<_> = also.into_iter().collect();
        for also in &also {
            fds.push(rustix::event::PollFd::new(
                also,
                rustix::event::PollFlags::IN,
            ));
        }
        let timeout = rustix::event::Timespec {
            tv_sec: timeout.as_secs() as i64,
            tv_nsec: i64::from(timeout.subsec_nanos()),
        };
        if rustix::event::poll(&mut fds, Some(&timeout)).is_ok_and(|n| n > 0)
            && fds[0].revents().contains(rustix::event::PollFlags::IN)
        {
            guard.read().map_err(|_| tr("shell-lost-the-compositor"))?;
        }
    }
    queue
        .dispatch_pending(state)
        .map_err(|_| tr("shell-lost-the-compositor"))?;
    Ok(())
}

use gpu::{configure, raw_surface};

fn handle(picture: background::Picture) -> iced::widget::image::Handle {
    iced::widget::image::Handle::from_rgba(picture.width, picture.height, picture.rgba)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Chooses an existing-session lock or a greetd-backed login.
pub enum Mode {
    /// Locks the current Wayland session until PAM authenticates its owner.
    Lock,
    /// Authenticates through greetd and launches a selected desktop session.
    Greeter,
}

fn add_lock_surface(
    state: &mut State,
    compositor: &wl_compositor::WlCompositor,
    lock: &ExtSessionLockV1,
    qh: &QueueHandle<State>,
) {
    let index = state.surfaces.len();
    let surface = compositor.create_surface(qh, ());
    let output = &state.outputs[index];
    let scale = output.scale;
    // Requested before the lock surface, so a compositor that knows the
    // output's scale can send it with the first configure.
    let fractional = match (&state.fractional_scale, &state.viewporter, output.removed) {
        (Some(manager), Some(viewporter), false) => Some(Fractional {
            scale: manager.get_fractional_scale(&surface, qh, index),
            viewport: viewporter.get_viewport(&surface, qh, ()),
            preferred: None,
            destination: None,
        }),
        _ => None,
    };
    let lock_surface = if output.removed {
        surface.destroy();
        None
    } else {
        surface.set_buffer_scale(scale);
        Some(lock.get_lock_surface(&surface, &output.output, qh, index))
    };
    state.surfaces.push(Surface {
        output: index,
        surface,
        lock_surface,
        size: (0, 0),
        configured: false,
        gpu: None,
        images: None,
        fade: None,
        backdrop_ready: false,
        cursor: iced::mouse::Cursor::Unavailable,
        events: Vec::new(),
        cache: user_interface::Cache::new(),
        drawn: None,
        buffer_scale: scale,
        fractional,
        backdrop: None,
        software_pending: 0,
        frame_pending: None,
        stale: false,
        opaque: false,
    });
}

/// The renderer's defaults: the desktop's own UI family, so the lock screen's
/// text (name, password field, hints) matches the shell instead of falling
/// back to the generic sans-serif alias.
pub(crate) fn renderer_settings() -> iced::advanced::renderer::Settings {
    iced::advanced::renderer::Settings {
        font: iced::Font {
            family: iced::font::Family::Name(enzimos_shell::font_settings::default_sans()),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Runs until unlocking, login completion or a display/protocol failure.
///
/// # Errors
/// Returns a diagnostic if display setup, authentication transport or rendering fails.
pub fn run(mode: Mode) -> Result<(), String> {
    let connection =
        Connection::connect_to_env().map_err(|_| tr("shell-no-display-server-connection"))?;
    let mut queue = connection.new_event_queue();
    let qh = queue.handle();
    connection.display().get_registry(&qh, ());
    let mut state = State {
        compositor: None,
        shm: None,
        seat: None,
        lock_manager: None,
        lock_focus: None,
        screencopy: None,
        cursor_shape: None,
        fractional_scale: None,
        viewporter: None,
        outputs: Vec::new(),
        lock: None,
        locked: None,
        finished: false,
        surfaces: Vec::new(),
        keyboard: None,
        wl_keyboard: None,
        pointer: None,
        touch: None,
        contact: None,
        pointer_shape: None,
        pointer_surface: None,
        pointer_serial: None,
        pointer_activity: None,
        pointer_origin: None,
        repeat: (25, 600),
        held: None,
        lost_focus: false,
        keys: Vec::new(),
        input: false,
    };
    queue
        .roundtrip(&mut state)
        .map_err(|_| tr("shell-lost-the-compositor"))?;
    queue
        .roundtrip(&mut state)
        .map_err(|_| tr("shell-lost-the-compositor"))?;
    let (Some(compositor), Some(manager)) = (state.compositor.clone(), state.lock_manager.clone())
    else {
        return Err(tr("shell-the-compositor-does-not-support-secure-session-locking").into());
    };

    // The supervisor asks for software drawing after a lock client crashed,
    // so a graphics driver that kills the process cannot keep the lock blank.
    let software = std::env::var("ENZUI_LOCK_SOFTWARE").as_deref() == Ok("1");
    let (gpu_sender, gpu_started) = mpsc::channel();
    // Closing the writer wakes the Wayland poll as soon as the result is queued.
    let (mut gpu_wake, gpu_done) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
        .map(|(read, write)| (Some(read), Some(write)))
        .unwrap_or_default();
    let gpu_thread = (!software).then(|| {
        std::thread::spawn(move || {
            let _ = gpu_sender.send(
                std::panic::catch_unwind(Gpu::new)
                    .unwrap_or_else(|_| Err(tr("shell-graphics-initialization-panicked").into())),
            );
            drop(gpu_done);
        })
    });

    // Session-lock xray fades over the live desktop instead of a captured frame.
    let managed = mode == Mode::Lock && std::env::var("ENZUI_MANAGED_LOCK").as_deref() == Ok("1");
    let sleeping =
        mode == Mode::Lock && std::env::var("ENZUI_LOCK_FOR_SLEEP").as_deref() == Ok("1");
    let opaque = managed || sleeping;
    let xray = mode == Mode::Lock
        && !opaque
        && (std::env::var("ENZUI_LOCK_XRAY").as_deref() == Ok("1") || hyprland_xray());

    // Remote-session outputs are locked too, but not shown the capture.
    // The greeter has no desktop to capture; it starts from black.
    if mode == Mode::Lock
        && !opaque
        && !xray
        && let Some(screencopy) = state.screencopy.clone()
    {
        for (index, output) in state.outputs.iter_mut().enumerate() {
            if output.removed {
                continue;
            }
            output.capture = Some(Capture {
                frame: Some(screencopy.capture_output(0, &output.output, &qh, index)),
                format: None,
                memfd: None,
                buffer: None,
                y_invert: false,
                done: None,
            });
        }
        wait(
            &connection,
            &mut queue,
            &mut state,
            Duration::from_millis(900),
            None,
            |s| {
                s.outputs
                    .iter()
                    .all(|o| o.capture.as_ref().is_none_or(|c| c.done.is_some()))
            },
        )?;
    }

    // The compositor confirms the lock only once every output shows a lock
    // surface, so surfaces are created and drawn before waiting for it.
    let lock = manager.lock(&qh, ());
    let locking = Instant::now();
    enzimos_shell::power_boost::request();
    state.lock = Some(lock.clone());
    while state.surfaces.len() < state.outputs.len() {
        add_lock_surface(&mut state, &compositor, &lock, &qh);
    }
    wait(
        &connection,
        &mut queue,
        &mut state,
        Duration::from_secs(2),
        None,
        |s| {
            s.finished
                || s.surfaces
                    .iter()
                    .all(|x| x.configured || s.outputs[x.output].removed)
        },
    )?;
    if state.finished {
        say("rejected");
        // Let graphics initialization finish before process teardown unloads the driver.
        if let Some(thread) = gpu_thread {
            let _ = thread.join();
        }
        return Ok(());
    }

    // The compositor shows its lock-missing screen if no lock surface is drawn
    // within a second, so slow graphics give way to software drawing.
    // On wake, draw the opaque clock via shared memory while the driver starts.
    // Keep that buffer on screen until the compositor confirms the lock.
    let early_clock = sleeping && !software && state.shm.is_some();
    let gpu_ready = std::cell::OnceCell::new();
    if !software && !early_clock {
        wait(
            &connection,
            &mut queue,
            &mut state,
            GPU_WAIT.saturating_sub(locking.elapsed()),
            gpu_wake.as_ref(),
            |_| {
                if let Ok(gpu) = gpu_started.try_recv() {
                    let _ = gpu_ready.set(gpu);
                }
                gpu_ready.get().is_some()
            },
        )?;
    }
    // A late device is released by its thread rather than kept unused.
    let mut pending_gpu = early_clock.then_some(gpu_started);
    if !early_clock {
        gpu_wake = None;
    }
    let mut gpu = match gpu_ready.into_inner() {
        None if early_clock => None,
        Some(Ok(gpu)) => Some(gpu),
        Some(Err(error)) => {
            eprintln!("enzimos-lock: {error}; using tiny-skia software rendering");
            None
        }
        None if software => {
            eprintln!("enzimos-lock: using tiny-skia software rendering after a crash");
            None
        }
        None => {
            eprintln!(
                "enzimos-lock: graphics are still starting; using tiny-skia software rendering"
            );
            None
        }
    };

    let settings_store = enzimos_shell::settings::Store::from_environment();
    let settings = settings_store
        .as_ref()
        .and_then(|s| s.load().ok())
        .unwrap_or_default();
    let mut display_preference = if mode == Mode::Lock {
        settings_store.map(primary_display::Preference::new)
    } else {
        None
    };
    let mut ui = ui::Ui::new(auth::display_name(), settings.session.clock_24h);
    let (theme, palettes, reduced) = appearance::theme();
    ui.palettes = palettes;
    let look = look::Look::new(&settings, reduced, mode == Mode::Greeter);
    ui.clock = look.clock.clone();
    ui.reduced_motion = look.reduced_motion;
    ui.light = look.light;
    ui.high_contrast = appearance::high_contrast(&settings);
    let mut access = access::Access::new();
    ui.xray = xray;
    let greeter = (mode == Mode::Greeter).then(|| start_greeter(&mut ui));
    let mut live_wallpaper = look.live.clone();
    // The first frame shows these defaults; an account's look follows as the next generation.
    let mut source = look::Source {
        defaults: look,
        account: None,
        generation: 0,
    };
    // User switching is optional. Its bus queries must not delay the lock frame.
    let mut switching = greeter.is_none().then(|| {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(switch::available());
        });
        receive
    });
    let mut launching = false;
    // A control's hover or press fade asked for another frame.
    let mut controls_moving = false;
    // Until then the loop keeps polling for answers that arrive without a
    // wake of their own (a user switch's failure).
    let mut busy_until = Instant::now();

    // Backdrops are prepared off the main thread while the captured
    // desktop is already on screen.
    let startup_color = if mode == Mode::Greeter
        && std::env::var("ENZUI_KEEP_INITIAL_SCANOUT").as_deref() == Ok("1")
    {
        [0x20, 0x22, 0x24]
    } else {
        [0, 0, 0]
    };
    let [red, green, blue] = startup_color;
    let surface_clear = if xray {
        iced::Color::TRANSPARENT
    } else {
        iced::Color::from_rgb8(red, green, blue)
    };
    let (backdrops_tx, backdrops) = mpsc::channel();
    let (backdrops, backdrop_wake) = greeter_session::ringing(backdrops);
    let mut sizes = Vec::new();
    for (index, surface) in state.surfaces.iter_mut().enumerate() {
        if surface.configured && !state.outputs[surface.output].removed {
            let physical = surface.physical(&state.outputs);
            surface.backdrop = Some(physical);
            sizes.push((index, physical));
        }
    }
    let prepare = |source: &look::Source, batches: Vec<Vec<(usize, (u32, u32))>>| {
        let (source, sender) = (source.clone(), backdrops_tx.clone());
        std::thread::spawn(move || {
            for surfaces in batches {
                if sender.send(source.prepare(&surfaces)).is_err() {
                    break;
                }
            }
        });
    };
    prepare(&source, sizes.into_iter().map(|size| vec![size]).collect());

    for surface in state.surfaces.iter_mut().filter(|s| s.configured) {
        let (width, height) = surface.physical(&state.outputs);
        let desktop = state.outputs[surface.output]
            .capture
            .as_mut()
            .and_then(|c| c.done.take())
            .flatten();
        let placeholder = handle(
            desktop.unwrap_or_else(|| background::Picture::solid(width, height, startup_color)),
        );
        surface.images = Some(ui::Images {
            desktop: (mode == Mode::Lock && !xray && !opaque).then(|| placeholder.clone()),
            wallpaper: placeholder.clone(),
            soft: placeholder,
            has_clock: !sleeping,
            has_date: !sleeping,
            light: false,
            tone: legibility::Tone::uniform(startup_color),
        });
    }
    let reveal_from = Instant::now();
    ui.started = if sleeping {
        reveal_from - ui::FOCUS_PULL
    } else {
        reveal_from + Duration::from_secs(3600)
    };
    let (auth_tx, auth_rx) = mpsc::channel::<auth::Check>();
    if mode == Mode::Lock {
        let tx = auth_tx.clone();
        std::thread::spawn(move || {
            if let Some(lockout) = auth::lockout() {
                let _ = tx.send(auth::Check::InitialLockout(lockout));
            }
        });
    }
    let (auth_rx, auth_wake) = greeter_session::ringing(auth_rx);
    let mut refresh = None;
    let (finger_tx, finger_rx) = mpsc::channel::<fingerprint::Report>();
    let waiting_for_password = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut finger_wake = (mode == Mode::Lock
        && auth::fingerprint_offered()
        && enzimos_shell::fingerprint::unlock_enabled())
    .then(|| {
        rustix::pipe::pipe_with(
            rustix::pipe::PipeFlags::NONBLOCK | rustix::pipe::PipeFlags::CLOEXEC,
        )
        .ok()
    })
    .flatten()
    .map(|(read, write)| {
        let waiting = Arc::clone(&waiting_for_password);
        std::thread::spawn(move || {
            let report = |event: fingerprint::Report| {
                let _ = finger_tx.send(event);
                let _ = rustix::io::write(&write, &[1]);
            };
            fingerprint::run(&report, &waiting);
        });
        read
    });
    let (face_tx, face_rx) = mpsc::channel::<face::Report>();
    let (face_trigger, face_triggers) = mpsc::channel::<()>();
    let mut face_wake =
        (mode == Mode::Lock && auth::face_offered() && enzimos_shell::face_unlock::uses().lock)
            .then(|| {
                rustix::pipe::pipe_with(
                    rustix::pipe::PipeFlags::NONBLOCK | rustix::pipe::PipeFlags::CLOEXEC,
                )
                .ok()
            })
            .flatten()
            .map(|(read, write)| {
                let waiting = Arc::clone(&waiting_for_password);
                std::thread::spawn(move || {
                    let report = |event: face::Report| {
                        let _ = face_tx.send(event);
                        let _ = rustix::io::write(&write, &[1]);
                    };
                    face::run(&report, &face_triggers, &waiting);
                });
                read
            });
    if face_wake.is_some() {
        ui.face = Some(ui::FaceGlyph::Ready);
    }
    // The first input after a quiet spell starts a face attempt; typing a password does not
    // start one after another.
    let mut face_last_input: Option<Instant> = None;
    let (media_tx, media_rx) = mpsc::channel::<Option<media::NowPlaying>>();
    let mut media_wake = (mode == Mode::Lock && settings.session.lock_clock.show_media)
        .then(|| {
            rustix::pipe::pipe_with(
                rustix::pipe::PipeFlags::NONBLOCK | rustix::pipe::PipeFlags::CLOEXEC,
            )
            .ok()
        })
        .flatten()
        .map(|(read, write)| {
            std::thread::spawn(move || {
                media::run(&|playing| {
                    let _ = media_tx.send(playing);
                    let _ = rustix::io::write(&write, &[1]);
                });
            });
            read
        });
    let (alarm_tx, alarm_rx) = mpsc::channel();
    let mut alarm_wake = (mode == Mode::Lock)
        .then(|| {
            rustix::pipe::pipe_with(
                rustix::pipe::PipeFlags::NONBLOCK | rustix::pipe::PipeFlags::CLOEXEC,
            )
            .ok()
        })
        .flatten()
        .map(|(read, write)| {
            std::thread::spawn(move || {
                alarms::run(&|ringing| {
                    let _ = alarm_tx.send(ringing);
                    let _ = rustix::io::write(&write, &[1]);
                });
            });
            read
        });
    let mut revealed = sleeping;
    let mut reported = false;
    let mut last = Instant::now();
    let mut initial = 0;
    let mut primary = None;
    let mut live_size = None;
    let mut live = None;
    let mut redraw = false;
    let mut shown_generation = 0;
    loop {
        // Outputs that arrive while locked get their own lock surface; until
        // it is drawn the compositor shows nothing of the desktop there.
        while state.surfaces.len() < state.outputs.len() {
            add_lock_surface(&mut state, &compositor, &lock, &qh);
        }
        for (index, surface) in state.surfaces.iter_mut().enumerate().skip(initial) {
            if surface.images.is_some() || !surface.configured {
                continue;
            }
            let (width, height) = surface.physical(&state.outputs);
            surface.backdrop = Some((width, height));
            let placeholder = handle(background::Picture::solid(width, height, startup_color));
            surface.images = Some(ui::Images {
                desktop: None,
                wallpaper: placeholder.clone(),
                soft: placeholder,
                has_clock: true,
                has_date: true,
                light: false,
                tone: legibility::Tone::uniform(startup_color),
            });
            prepare(&source, vec![vec![(index, (width, height))]]);
        }
        // A backdrop requested before a scale or size change is loaded again
        // at the surface's new size.
        for (index, surface) in state.surfaces.iter_mut().enumerate() {
            let physical = surface.physical(&state.outputs);
            if surface
                .backdrop
                .is_none_or(|requested| requested == physical)
                || state.outputs[surface.output].removed
            {
                continue;
            }
            surface.backdrop = Some(physical);
            prepare(&source, vec![vec![(index, physical)]]);
        }
        if state.surfaces[initial..]
            .iter()
            .all(|s| s.images.is_some() || state.outputs[s.output].removed)
        {
            initial = state.surfaces.len();
        }
        let preferred = match mode {
            Mode::Lock => display_preference
                .as_mut()
                .and_then(primary_display::Preference::current),
            Mode::Greeter => ui
                .greeter
                .as_ref()
                .and_then(|state| state.primary_display.as_deref()),
        };
        let selected = primary_display::select(
            state
                .surfaces
                .iter()
                .enumerate()
                .filter_map(|(index, surface)| {
                    let output = &state.outputs[surface.output];
                    (surface.configured && !output.removed).then_some((index, output.name.as_str()))
                }),
            preferred,
        );
        if selected != primary {
            if primary.is_some() {
                ui.discard_answer();
            }
            state.contact = None;
            for index in primary.into_iter().chain(selected) {
                let surface: &mut Surface = &mut state.surfaces[index];
                surface.events.clear();
                surface.cache = user_interface::Cache::new();
            }
            if let Some(index) = selected
                && let Some(focus) = &state.lock_focus
            {
                focus.set_keyboard_surface(&state.surfaces[index].surface);
            }
            primary = selected;
            redraw = true;
        }
        if reported && let Some(pending) = &pending_gpu {
            match pending.try_recv() {
                Ok(Ok(device)) => {
                    gpu = Some(device);
                    for surface in &mut state.surfaces {
                        surface.gpu = None;
                        surface.drawn = None;
                    }
                    redraw = true;
                    pending_gpu = None;
                }
                Ok(Err(error)) => {
                    eprintln!("enzimos-lock: {error}; keeping software rendering");
                    pending_gpu = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => pending_gpu = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if pending_gpu.is_none() {
                gpu_wake = None;
            }
        }
        if let Some(probe) = &switching {
            match probe.try_recv() {
                Ok(available) => {
                    ui.can_switch = available;
                    redraw |= available;
                    switching = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => switching = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(wake) = &backdrop_wake {
            let mut drained = [0_u8; 64];
            while (&*wake).read(&mut drained).is_ok_and(|n| n > 0) {}
        }
        while let Ok(prepared) = backdrops.try_recv() {
            let current = prepared.generation == source.generation;
            // Clock, layout and motion change with the picture, on every display at once.
            let entering = current && shown_generation != prepared.generation;
            let mut last_frame = None;
            if entering {
                shown_generation = prepared.generation;
                ui.clock = prepared.look.clock;
                ui.clock_24h = prepared.look.clock_24h;
                ui.reduced_motion = prepared.look.reduced_motion;
                ui.light = prepared.look.light;
                live_wallpaper = prepared.look.live;
                last_frame = live
                    .take()
                    .as_ref()
                    .and_then(live_background::Live::shown)
                    .cloned();
                live_size = None;
                redraw = true;
            }
            for (index, size, backdrop) in prepared.backdrops {
                let Some(surface) = state
                    .surfaces
                    .get_mut(index)
                    .filter(|s| s.backdrop == Some(size))
                else {
                    continue;
                };
                // The defaults stand in until the account's own picture is ready.
                if !current && (prepared.generation != 0 || surface.backdrop_ready) {
                    continue;
                }
                let images = ui::Images {
                    desktop: surface.images.as_ref().and_then(|i| i.desktop.clone()),
                    has_clock: backdrop.has_clock,
                    has_date: false,
                    light: backdrop.light,
                    tone: backdrop.tone,
                    wallpaper: handle(backdrop.sharp),
                    soft: handle(backdrop.soft),
                };
                let previous = surface.images.replace(images);
                if entering {
                    surface.fade = last_frame
                        .clone()
                        .filter(|frame| {
                            primary == Some(index) || !(frame.has_clock || frame.has_date)
                        })
                        .or(previous)
                        .filter(|_| !ui.reduced_motion)
                        .map(|previous| WallpaperFade {
                            previous,
                            last: Instant::now(),
                            elapsed: Duration::ZERO,
                        });
                }
                surface.backdrop_ready = true;
                redraw = true;
            }
        }
        let selected_size = primary.map(|index| state.surfaces[index].size);
        if selected_size != live_size {
            live_size = selected_size;
            drop(live.take());
            live = live_size
                .zip(live_wallpaper.as_ref())
                .and_then(|(size, wallpaper)| {
                    live_background::Live::start(wallpaper, &ui.clock, size, ui.reduced_motion)
                });
            redraw = true;
        }
        if let Some(feed) = &mut live {
            redraw |= feed.frame().is_some();
            if !feed.healthy() {
                drop(live.take());
                redraw = true;
            }
        }
        if !revealed
            && reveal_due(
                state.surfaces.iter().map(|s| SurfaceReveal {
                    removed: state.outputs[s.output].removed,
                    configured: s.configured,
                    backdrop: s.backdrop_ready,
                }),
                reveal_from.elapsed(),
                if xray {
                    REVEAL_WAIT
                } else {
                    CAPTURED_REVEAL_WAIT
                },
            )
        {
            revealed = true;
            ui.started = Instant::now();
        }
        let mut actions: Vec<ui::Message> = Vec::new();
        for request in access.requests(&ui) {
            match request {
                access::Request::Focus(target) => ui.target = target,
                access::Request::Press(target) => {
                    ui.target = target;
                    actions.push(target.message());
                }
            }
            ui.focus_visible = true;
            redraw = true;
        }
        let mut changed = false;
        if let Some((requests, events, wake)) = &greeter {
            if let Some(wake) = wake {
                let mut drained = [0_u8; 64];
                while (&*wake).read(&mut drained).is_ok_and(|n| n > 0) {}
            }
            while let Ok(event) = events.try_recv() {
                changed = true;
                if greeter_event(&mut ui, event, requests, &mut launching) {
                    if std::env::var("AQ_DRM_RETAIN_SCANOUT").as_deref() != Ok("1")
                        || !hyprland_request(b"/dispatch hl.dsp.exit()")
                            .is_some_and(|reply| reply == b"ok")
                    {
                        lock.unlock_and_destroy();
                        let _ = queue.roundtrip(&mut state);
                    }
                    return Ok(());
                }
            }
        }
        if media_wake.as_ref().is_some_and(|wake| !drain_open(wake)) {
            media_wake = None;
        }
        if alarm_wake.as_ref().is_some_and(|wake| !drain_open(wake)) {
            alarm_wake = None;
        }
        while let Ok(ringing) = alarm_rx.try_recv() {
            ui.alarm = ringing;
            if !ui.targets().contains(&ui.target) {
                ui.target = ui::Target::Field;
            }
            redraw = true;
        }
        while let Ok(playing) = media_rx.try_recv() {
            ui.media = playing;
            if !ui.targets().contains(&ui.target) {
                ui.target = ui::Target::Field;
            }
            redraw = true;
        }
        // A finished fingerprint thread leaves its pipe readable for good.
        if finger_wake.as_ref().is_some_and(|wake| !drain_open(wake)) {
            finger_wake = None;
        }
        while let Ok(event) = finger_rx.try_recv() {
            if matches!(ui.phase, ui::Phase::Leaving(_)) {
                break;
            }
            match event {
                // The reason for a mismatch stays until the next scan result replaces it.
                fingerprint::Report::Ready => {
                    if ui.reader != Some(ui::Reader::Mismatch) {
                        ui.fingerprint = None;
                    }
                    ui.reader = Some(ui::Reader::Ready);
                }
                fingerprint::Report::Retry(text) => {
                    ui.reader = Some(ui::Reader::Retry);
                    ui.fingerprint = Some(text);
                }
                fingerprint::Report::Paused(text) => {
                    ui.reader = Some(ui::Reader::Off);
                    ui.fingerprint = text;
                }
                fingerprint::Report::Gone => {
                    ui.reader = None;
                    ui.fingerprint = None;
                }
                fingerprint::Report::NeedsPassword(text) => {
                    ui.reader = Some(ui::Reader::Off);
                    ui.fingerprint = Some(text);
                }
                // A rejected finger reveals the prompt so the reason and the field are visible.
                fingerprint::Report::Mismatch => {
                    ui.reader = Some(ui::Reader::Mismatch);
                    ui.fingerprint = Some(tr("shell-fingerprint-try-again").into());
                    ui.fingerprint_mismatch = Some(Instant::now());
                    ui.reveal_prompt(Instant::now());
                }
                fingerprint::Report::Matched => {
                    ui.reader = Some(ui::Reader::Matched);
                    enzimos_shell::power_boost::request();
                    ui.phase = ui::Phase::Leaving(Instant::now());
                }
                fingerprint::Report::LockedOut => {
                    ui.reader = Some(ui::Reader::Off);
                    ui.fingerprint = Some(tr("shell-fingerprint-not-recognized").into());
                    ui.fingerprint_mismatch = Some(Instant::now());
                    ui.reveal_prompt(Instant::now());
                }
            }
            changed = true;
        }
        if face_wake.as_ref().is_some_and(|wake| !drain_open(wake)) {
            face_wake = None;
        }
        while let Ok(event) = face_rx.try_recv() {
            if matches!(ui.phase, ui::Phase::Leaving(_)) {
                break;
            }
            let now = Instant::now();
            match event {
                face::Report::Looking => {
                    ui.face = Some(ui::FaceGlyph::Looking);
                    ui.face_text = Some(tr("shell-face-looking").into());
                }
                face::Report::Matched => {
                    ui.face = Some(ui::FaceGlyph::Matched);
                    ui.face_text = None;
                    enzimos_shell::power_boost::request();
                    ui.phase = ui::Phase::Leaving(now);
                }
                face::Report::NotRecognized => {
                    ui.face = Some(ui::FaceGlyph::Retry);
                    ui.face_text = Some(tr("shell-face-lock-try-again").into());
                    ui.reveal_prompt(now);
                }
                face::Report::Dark => {
                    ui.face = Some(ui::FaceGlyph::Retry);
                    ui.face_text = Some(tr("shell-face-lock-dark").into());
                    ui.reveal_prompt(now);
                }
                face::Report::NeedsPassword(text) => {
                    ui.face = Some(ui::FaceGlyph::Off);
                    ui.face_text = Some(text);
                }
                face::Report::LockedOut => {
                    ui.face = Some(ui::FaceGlyph::Off);
                    ui.face_text = Some(tr("shell-face-locked-out").into());
                    ui.reveal_prompt(now);
                }
                face::Report::Gone(text) => {
                    ui.face = None;
                    ui.face_text = text;
                    if ui.target == ui::Target::Face {
                        ui.target = ui::Target::Field;
                    }
                }
            }
            changed = true;
        }
        if std::mem::take(&mut state.lost_focus) {
            ui.discard_answer();
            redraw = true;
        }
        if let Some(wake) = &auth_wake {
            let mut drained = [0_u8; 64];
            while (&*wake).read(&mut drained).is_ok_and(|n| n > 0) {}
        }
        // Refresh only an existing notice. The status-only PAM service reads the
        // tally without submitting a password or extending the lockout.
        if ui.password_locked && ui.error.is_none() {
            ui.password_locked = false;
            refresh = None;
        }
        if refresh.is_some_and(|due| Instant::now() >= due) {
            refresh = None;
            if let Some((_, at)) = ui.error.as_ref() {
                let at = *at;
                let tx = auth_tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(auth::Check::LockoutRefresh(at, auth::lockout()));
                });
            }
        }
        while let Ok(checked) = auth_rx.try_recv() {
            redraw = true;
            if let auth::Check::LockoutRefresh(at, status) = checked {
                // A reply for an earlier attempt must never replace a new error.
                if !ui.password_locked || ui.error.as_ref().map(|(_, t)| *t) != Some(at) {
                    continue;
                }
                if let Some(lockout) = status {
                    ui.error = Some((faillock::message(lockout), at));
                } else {
                    ui.error = None;
                    ui.password_locked = false;
                }
            } else if let auth::Check::InitialLockout(lockout) = checked {
                if ui.phase == ui::Phase::Idle && ui.password.is_empty() && ui.error.is_none() {
                    ui.error = Some((faillock::message(lockout), Instant::now()));
                    ui.password_locked = true;
                }
            } else if checked == auth::Check::Accepted {
                if waiting_for_password.load(std::sync::atomic::Ordering::Acquire) {
                    fingerprint::password_used_for_keyring();
                }
                enzimos_shell::power_boost::request();
                ui.phase = ui::Phase::Leaving(Instant::now());
            } else if !matches!(ui.phase, ui::Phase::Leaving(_)) {
                let message = match checked {
                    auth::Check::LockedOut(lockout) => faillock::message(lockout),
                    _ => tr("shell-incorrect-password-try-again").into(),
                };
                ui.fail(message);
                ui.password_locked = matches!(checked, auth::Check::LockedOut(_));
            }
            refresh = ui.password_locked.then(|| Instant::now() + Duration::from_secs(10));
        }
        let now = Instant::now();
        if let Some((code, due)) = state.held
            && now >= due
            && let Some(keyboard) = state.keyboard.as_ref()
        {
            state.keys.push(keyboard.key(code));
            let rate = state.repeat.0.max(1) as u64;
            state.held = Some((code, now + Duration::from_millis(1000 / rate)));
        }
        if state.input && matches!(ui.face, Some(ui::FaceGlyph::Ready | ui::FaceGlyph::Retry)) {
            let now = Instant::now();
            if face_last_input.is_none_or(|at| now.saturating_duration_since(at) >= FACE_QUIET) {
                let _ = face_trigger.send(());
            }
            face_last_input = Some(now);
        }
        if std::mem::take(&mut state.input) && matches!(ui.phase, ui::Phase::Idle) {
            let resting = !ui.prompt_wanted(now);
            let dismissing =
                mode == Mode::Lock && matches!(state.keys.first(), Some(keys::Key::Escape));
            if !dismissing {
                if resting || !state.keys.is_empty() {
                    enzimos_shell::power_boost::request();
                }
                if take_wake_key(resting, &mut state.keys) && state.keys.is_empty() {
                    state.held = None;
                    if let Some(keyboard) = &mut state.keyboard {
                        keyboard.reset_compose();
                    }
                }
                ui.reveal_prompt(now);
            }
        }
        let caps_lock = state
            .keyboard
            .as_ref()
            .is_some_and(keys::Keyboard::caps_lock);
        redraw |= caps_lock != ui.caps_lock;
        ui.caps_lock = caps_lock;
        let can_switch_layout = state
            .keyboard
            .as_ref()
            .is_some_and(keys::Keyboard::can_switch_layout);
        redraw |= can_switch_layout != ui.can_switch_layout;
        ui.can_switch_layout = can_switch_layout;
        if !can_switch_layout && ui.target == ui::Target::Layout {
            ui.target = ui::Target::Field;
        }
        if let Some(keyboard) = state.keyboard.as_ref()
            && ui
                .layout_badge
                .as_ref()
                .map(|(code, name)| (code.as_str(), name.as_str()))
                != keyboard.layout_badge()
        {
            ui.layout_badge = keyboard
                .layout_badge()
                .map(|(code, name)| (code.to_owned(), name.to_owned()));
            redraw = true;
        }
        ui.letters = state.keyboard.as_ref().and_then(keys::Keyboard::letters);
        let mut submit = false;
        let mut dirty = std::mem::take(&mut redraw) || !state.keys.is_empty();
        for key in std::mem::take(&mut state.keys) {
            if ui.phase != ui::Phase::Idle {
                let toggles = matches!(ui.target, ui::Target::Fingerprint | ui::Target::Face)
                    && (matches!(&key, keys::Key::Enter)
                        || matches!(&key, keys::Key::Text(text) if text == " "));
                if (matches!(key, keys::Key::Escape) || toggles)
                    && ui
                        .greeter
                        .as_ref()
                        .is_some_and(ui::Greeter::biometric_waiting)
                {
                    actions.push(ui::Message::CancelFingerprint);
                }
                continue;
            }
            // Away from the password field, Enter and Space press the focused
            // control; typing goes back to the field.
            let on_field = ui.target == ui::Target::Field;
            match key {
                keys::Key::Tab => ui.move_focus(true),
                keys::Key::BackTab => ui.move_focus(false),
                keys::Key::Enter if matches!(ui.target, ui::Target::Account(_)) => {
                    // Later keys in this dispatch already belong to the selected account.
                    if let Some(action) = ui.local(ui.target.message())
                        && let Some((requests, ..)) = &greeter
                    {
                        greeter_action(&mut ui, action, requests);
                    }
                }
                keys::Key::Enter if !on_field => actions.push(ui.target.message()),
                keys::Key::Text(text) if !on_field && text == " " => {
                    actions.push(ui.target.message());
                }
                keys::Key::Text(_) | keys::Key::Backspace | keys::Key::DeleteWord
                    if ui.power_menu || ui.choosing() => {}
                keys::Key::Text(text) if ui.password.chars().count() < 256 => {
                    ui.target = ui::Target::Field;
                    ui.password.push_str(&text);
                    ui.error = None;
                }
                keys::Key::Backspace => {
                    ui.password.pop();
                }
                keys::Key::DeleteWord => ui.password.clear(),
                keys::Key::Escape if ui.power_menu => {
                    ui.power_menu = false;
                    ui.target = ui::Target::PowerMenu;
                }
                keys::Key::Escape => {
                    if ui
                        .greeter
                        .as_ref()
                        .is_some_and(|g| g.choosing || g.users.len() > 1)
                    {
                        actions.push(ui::Message::Accounts);
                    } else {
                        ui.dismiss_prompt();
                    }
                    state.pointer_origin = state
                        .pointer_surface
                        .and_then(|index| state.surfaces.get(index))
                        .and_then(|surface| surface.cursor.position())
                        .map(|point| (f64::from(point.x), f64::from(point.y)));
                    state.held = None;
                    if let Some(keyboard) = &mut state.keyboard {
                        keyboard.reset_compose();
                    }
                }
                keys::Key::Enter => submit = true,
                keys::Key::Up | keys::Key::Left if ui.power_menu => ui.move_focus(false),
                keys::Key::Down | keys::Key::Right if ui.power_menu => ui.move_focus(true),
                keys::Key::Up | keys::Key::Left if ui.choosing() => {
                    ui.local(ui::Message::MoveAccount(false));
                }
                keys::Key::Down | keys::Key::Right if ui.choosing() => {
                    ui.local(ui::Message::MoveAccount(true));
                }
                _ => {}
            }
        }

        let dt = now.saturating_duration_since(last).as_secs_f32().min(0.1);
        last = now;
        dirty |= changed;
        let animating = ui.tick(now, dt)
            || std::mem::take(&mut controls_moving)
            || !revealed
            || dirty
            || state
                .surfaces
                .iter()
                .any(|surface| surface.fade.is_some() && !state.outputs[surface.output].removed);
        let covering = ui.covers(now);
        for index in 0..state.surfaces.len() {
            let surface = &mut state.surfaces[index];
            if state.outputs[surface.output].removed {
                continue;
            }
            // Pace animations with frame callbacks and fall back to a slow tick when outputs are
            // hidden.
            let waiting = surface.software_pending >= 2
                || surface
                    .frame_pending
                    .is_some_and(|t| now.saturating_duration_since(t) < FRAME_FALLBACK);
            let is_primary = primary == Some(index);
            let minute = clock_minute();
            let current = surface.events.is_empty()
                && surface
                    .drawn
                    .is_some_and(|drawn| !is_primary || drawn == minute);
            let pass = frame_pass(&mut surface.stale, waiting, animating, current);
            if pass == Pass::Wait {
                continue;
            }
            if surface.images.is_none() {
                continue;
            }
            let scale = surface.scale(&state.outputs);
            let rescaled = surface.apply_scale(scale);
            let physical = scale.physical(surface.size);
            if surface.gpu.is_none() {
                let hardware = gpu.as_ref().and_then(|gpu| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let target =
                            raw_surface(&gpu.instance, &connection, &surface.surface).ok()?;
                        let caps = target.get_capabilities(&gpu.adapter);
                        if caps.formats.is_empty() || caps.alpha_modes.is_empty() {
                            return None;
                        }
                        let format = configure(gpu, &target, physical, xray);
                        let engine = Engine::new(
                            &gpu.adapter,
                            gpu.device.clone(),
                            gpu.queue.clone(),
                            format,
                            None,
                            GraphicsShell::headless(),
                        );
                        Some(SurfaceGpu {
                            surface: Some(target),
                            renderer: iced::Renderer::Primary({
                                let mut renderer = WgpuRenderer::new(engine, renderer_settings());
                                // Sample glass from the retained canvas to avoid redrawing the full
                                // backdrop.
                                renderer.track_frame_damage(true);
                                renderer
                            }),
                            format,
                            physical,
                        })
                    }))
                    .ok()
                    .flatten()
                });
                let target = hardware.unwrap_or_else(|| SurfaceGpu::software(physical));
                surface.gpu = Some(target);
            }
            let target = surface
                .gpu
                .as_mut()
                .ok_or_else(|| tr("shell-lock-surface-renderer-was-not-prepared"))?;
            let resized = target.physical != physical;
            if resized {
                if let (Some(gpu), Some(surface)) = (&gpu, &target.surface) {
                    target.format = configure(gpu, surface, physical, xray);
                }
                target.physical = physical;
            }
            if pass == Pass::Skip && !resized && !rescaled {
                continue;
            }
            surface.drawn = Some(minute);
            surface.stale = false;
            let viewport = Viewport::with_physical_size(
                iced::Size::new(physical.0, physical.1),
                iced_wgpu::core::renderer::Scale {
                    window: scale.factor(),
                    application: 1.0,
                },
            );
            let logical = viewport.logical_size();
            let events = std::mem::take(&mut surface.events);
            let mut messages = iced_wgpu::core::shell::Bus::new();
            let Some(images) = surface.images.as_ref() else {
                continue;
            };
            let live_images = live
                .as_ref()
                .and_then(live_background::Live::shown)
                .filter(|frame| is_primary || !(frame.has_clock || frame.has_date))
                .map(|frame| ui::Images {
                    desktop: images.desktop.clone(),
                    ..frame.clone()
                });
            let progress = surface.fade.as_mut().map_or(1.0, |fade| fade.advance(now));
            if progress >= 1.0 || ui.reduced_motion {
                surface.fade = None;
            }
            let view = ui.view(
                live_images.as_ref().unwrap_or(images),
                surface.fade.as_ref().map(|fade| (&fade.previous, progress)),
                is_primary,
                logical,
                now,
            );
            let mut interface = UserInterface::build(
                view,
                logical,
                std::mem::take(&mut surface.cache),
                &mut target.renderer,
            );
            if is_primary {
                controls_moving = update_surface_input(
                    &mut interface,
                    &events,
                    surface.cursor,
                    &mut target.renderer,
                    &mut messages,
                    now,
                );
            }
            interface.draw(
                &mut target.renderer,
                &theme,
                &Default::default(),
                surface.cursor,
            );
            surface.cache = interface.into_cache();
            for message in messages.drain_messages() {
                match message {
                    ui::Message::Submit => submit = true,
                    other => actions.push(other),
                }
            }
            surface.surface.frame(&qh, index);
            surface.frame_pending = Some(now);
            if let (Some(gpu), Some(output)) = (&gpu, &target.surface) {
                match output.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(frame)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                        let view = frame
                            .texture
                            .create_view(&wgpu::TextureViewDescriptor::default());
                        if let iced::Renderer::Primary(renderer) = &mut target.renderer {
                            if frame
                                .texture
                                .usage()
                                .contains(wgpu::TextureUsages::COPY_DST)
                            {
                                let _ = renderer.present_damaged(
                                    surface_clear,
                                    &frame.texture,
                                    &viewport,
                                    false,
                                );
                            } else {
                                renderer.present(
                                    Some(surface_clear),
                                    target.format,
                                    &view,
                                    &viewport,
                                );
                            }
                        }
                        gpu.queue.present(frame);
                        surface.opaque |= covering;
                    }
                    wgpu::CurrentSurfaceTexture::Outdated => {
                        target.format = configure(gpu, output, physical, xray);
                        surface.drawn = None;
                    }
                    wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                        eprintln!(
                            "enzimos-lock: falling back to software after a lock surface error"
                        );
                        surface.gpu = Some(SurfaceGpu::software(physical));
                        surface.drawn = None;
                    }
                    wgpu::CurrentSurfaceTexture::Timeout
                    | wgpu::CurrentSurfaceTexture::Occluded => {
                        surface.drawn = None;
                    }
                }
            } else if let iced::Renderer::Secondary(renderer) = &mut target.renderer {
                software::present(
                    renderer,
                    state
                        .shm
                        .as_ref()
                        .ok_or_else(|| tr("shell-no-shared-memory-rendering-support"))?,
                    &surface.surface,
                    &qh,
                    &viewport,
                    surface_clear,
                    index,
                )?;
                surface.software_pending += 1;
                surface.opaque |= covering;
            }
        }
        if !reported
            && lock_can_report(
                sleeping,
                state.locked.map(|at| at.elapsed()),
                state.surfaces.iter().filter_map(|surface| {
                    (!state.outputs[surface.output].removed)
                        .then_some((surface.configured, surface.opaque))
                }),
            )
        {
            connection
                .flush()
                .map_err(|_| tr("shell-lost-the-compositor"))?;
            reported = true;
            say("locked");
        }
        let mut forwarded = Vec::new();
        if !actions.is_empty() || submit {
            busy_until = Instant::now() + Duration::from_secs(10);
        }
        for action in actions {
            redraw = true;
            match ui.local(action) {
                Some(ui::Message::Submit) => submit = true,
                Some(other) => forwarded.push(other),
                None => {}
            }
        }
        forwarded.retain(|action| {
            let ui::Message::Alarm { snooze } = *action else {
                return true;
            };
            if let Some(id) = ui.alarm.take().map(|ringing| ringing.id) {
                std::thread::spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build();
                    if let Ok(runtime) = runtime
                        && let Err(error) =
                            runtime.block_on(enzimos_shell::alarms::reply(id, snooze))
                    {
                        eprintln!("enzimos-lock: {error}");
                    }
                });
                ui.target = ui::Target::Field;
            }
            false
        });
        forwarded.retain(|action| {
            let ui::Message::Media(control) = action else {
                return true;
            };
            if let Some(now) = ui.media.as_ref() {
                let (bus, control) = (now.player.bus.clone(), control.clone());
                std::thread::spawn(move || {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return;
                    };
                    if let Err(error) =
                        runtime.block_on(enzimos_shell::media::control(bus, control))
                    {
                        eprintln!("enzimos-lock: {error}");
                    }
                });
            }
            false
        });
        if forwarded.contains(&ui::Message::NextLayout) {
            forwarded.retain(|action| *action != ui::Message::NextLayout);
            keys::next_layout();
        }
        if greeter.is_none() && forwarded.contains(&ui::Message::Face) {
            forwarded.retain(|action| *action != ui::Message::Face);
            if matches!(ui.face, Some(ui::FaceGlyph::Ready | ui::FaceGlyph::Retry)) {
                let _ = face_trigger.send(());
            }
        }
        if let Some((requests, ..)) = &greeter {
            for action in forwarded {
                greeter_action(&mut ui, action, requests);
            }
            let account = ui
                .greeter
                .as_ref()
                .and_then(ui::Greeter::background_user)
                .map(|user| (user.uid, user.name.clone()));
            if account != source.account {
                source.account = account;
                source.generation += 1;
                let surfaces = state
                    .surfaces
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.configured && !state.outputs[s.output].removed)
                    .map(|(index, surface)| (index, surface.physical(&state.outputs)))
                    .collect();
                prepare(&source, vec![surfaces]);
            }
        } else if forwarded.contains(&ui::Message::SwitchUser) {
            state.held = None;
            if let Some(keyboard) = &mut state.keyboard {
                keyboard.reset_compose();
            }
            std::thread::spawn(|| {
                if let Err(error) = switch::open_greeter() {
                    eprintln!("enzimos-lock: {error}");
                    *SWITCH_FAILED
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
                }
            });
        }
        let switch_error = SWITCH_FAILED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(error) = switch_error {
            ui.error = Some((error, Instant::now()));
            redraw = true;
        }
        submit &= !ui.choosing();
        if submit || ui.phase != ui::Phase::Idle {
            ui.visible_until = None;
        }
        if let (Some((requests, ..)), true) = (
            &greeter,
            submit && ui.phase == ui::Phase::Idle && ui.answer_ready(),
        ) {
            ui.phase = ui::Phase::Checking;
            let _ = requests.send(greetd::Request::Answer(std::mem::take(&mut ui.password)));
        } else if greeter.is_none()
            && submit
            && ui.phase == ui::Phase::Idle
            && !ui.password.is_empty()
        {
            ui.phase = ui::Phase::Checking;
            let password = std::mem::take(&mut ui.password);
            let tx = auth_tx.clone();
            std::thread::spawn(move || {
                // A failed attempt answers no sooner than 0.8 s, like login.
                let started = Instant::now();
                let checked = auth::check(&password);
                let ok = checked == auth::Check::Accepted;
                if ok && auth::fingerprint_offered() {
                    enzimos_shell::fingerprint::record_password(&password);
                }
                drop(password);
                if !ok {
                    std::thread::sleep(
                        Duration::from_millis(800).saturating_sub(started.elapsed()),
                    );
                }
                let _ = tx.send(checked);
            });
        }
        if ui.outro_done(Instant::now())
            && let Some((requests, ..)) = &greeter
        {
            if !launching {
                launching = true;
                launch(&mut ui, requests);
            }
        } else if ui.outro_done(Instant::now()) {
            lock.unlock_and_destroy();
            queue
                .roundtrip(&mut state)
                .map_err(|error| error.to_string())?;
            say(if managed { "authenticated" } else { "unlocked" });
            return Ok(());
        }
        if state.finished {
            return Err(if state.locked.is_some() {
                tr("shell-the-compositor-ended-the-lock")
            } else {
                tr("shell-another-lock-screen-is-already-running")
            }
            .into());
        }
        access.update(&ui);
        let frame = if redraw || state.held.is_some() {
            Duration::from_millis(8)
        } else if animating
            || controls_moving
            || state
                .surfaces
                .iter()
                .any(|s| s.gpu.is_some() && s.drawn.is_none())
        {
            if state.surfaces.iter().any(|s| s.frame_pending.is_some()) {
                FRAME_FALLBACK
            } else {
                Duration::from_millis(8)
            }
        } else if switching.is_some()
            || (reported && pending_gpu.is_some() && gpu_wake.is_none())
            || Instant::now() < busy_until
            || greeter.as_ref().is_some_and(|(_, _, wake)| wake.is_none())
            || backdrop_wake.is_none()
                && state
                    .surfaces
                    .iter()
                    .any(|s| s.configured && !s.backdrop_ready)
        {
            Duration::from_millis(250)
        } else {
            rest(&ui, Instant::now(), refresh)
        };
        let wakes = live
            .as_ref()
            .map(live_background::Live::wakes)
            .into_iter()
            .chain(
                greeter
                    .as_ref()
                    .and_then(|(_, _, wake)| wake.as_ref().map(AsFd::as_fd)),
            )
            .chain(gpu_wake.as_ref().filter(|_| reported).map(AsFd::as_fd))
            .chain(auth_wake.as_ref().map(AsFd::as_fd))
            .chain(finger_wake.as_ref().map(AsFd::as_fd))
            .chain(face_wake.as_ref().map(AsFd::as_fd))
            .chain(media_wake.as_ref().map(AsFd::as_fd))
            .chain(alarm_wake.as_ref().map(AsFd::as_fd))
            .chain(backdrop_wake.as_ref().map(AsFd::as_fd))
            .chain(
                display_preference
                    .as_ref()
                    .and_then(primary_display::Preference::wake),
            );
        let frame = display_preference
            .as_ref()
            .and_then(primary_display::Preference::timeout)
            .map_or(frame, |retry| frame.min(retry));
        let frame = ui.visible_until.map_or(frame, |until| {
            frame.min(until.saturating_duration_since(Instant::now()))
        });
        pump(&connection, &mut queue, &mut state, frame, wakes)?;
    }
}

use greeter_session::{greeter_action, greeter_event, launch, start_greeter};

fn hyprland_request(request: &[u8]) -> Option<Vec<u8>> {
    use std::io::{Read, Write};

    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let instance = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    if instance.is_empty() || instance.contains('/') {
        return None;
    }
    let path = std::path::Path::new(&runtime)
        .join("hypr")
        .join(instance)
        .join(".socket.sock");
    let mut socket = std::os::unix::net::UnixStream::connect(path).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    socket.write_all(request).ok()?;
    let mut reply = Vec::new();
    socket.take(256 * 1024).read_to_end(&mut reply).ok()?;
    Some(reply)
}

fn hyprland_xray() -> bool {
    let Some(reply) = hyprland_request(b"j/getoption misc:session_lock_xray") else {
        return false;
    };
    serde_json::from_slice::<serde_json::Value>(&reply).is_ok_and(|v| {
        v.get("bool") == Some(&serde_json::Value::Bool(true))
            || v.get("int").and_then(serde_json::Value::as_i64) == Some(1)
    })
}

#[cfg(test)]
mod wake_tests {
    #[test]
    fn wallpaper_fade_survives_a_slow_upload_and_finishes_at_normal_frame_rate() {
        use super::{Duration, Instant, WallpaperFade, legibility, ui};
        let now = Instant::now();
        let image = iced::widget::image::Handle::from_rgba(1, 1, vec![0; 4]);
        let mut fade = WallpaperFade {
            previous: ui::Images {
                desktop: None,
                wallpaper: image.clone(),
                soft: image,
                has_clock: false,
                has_date: false,
                light: false,
                tone: legibility::Tone::uniform([0; 3]),
            },
            last: now,
            elapsed: Duration::ZERO,
        };
        let after_upload = now + Duration::from_secs(1);
        assert_eq!(fade.advance(after_upload), 0.25);
        for frame in 1..=6 {
            fade.advance(after_upload + Duration::from_millis(frame * 25));
        }
        assert_eq!(fade.elapsed, WallpaperFade::DURATION);
    }

    #[test]
    fn dismissed_prompt_keeps_the_first_character_and_consumes_only_wake_actions() {
        use super::{keys::Key, take_wake_key};
        for wake in [Key::Enter, Key::Text(" ".into())] {
            let mut keys = vec![wake, Key::Text("ő".into())];
            assert!(!take_wake_key(false, &mut keys));
            assert!(take_wake_key(true, &mut keys));
            assert!(!take_wake_key(true, &mut keys));
            assert_eq!(keys, [Key::Text("ő".into())]);
        }
    }

    #[test]
    fn sleep_lock_needs_an_opaque_frame_for_every_remaining_output() {
        use super::{OPAQUE_WAIT, lock_can_report};
        let elapsed = Some(OPAQUE_WAIT);
        assert!(!lock_can_report(true, None, [(true, true)]));
        assert!(!lock_can_report(
            true,
            elapsed,
            [(true, true), (false, false)]
        ));
        assert!(!lock_can_report(
            true,
            elapsed,
            [(true, true), (true, false)]
        ));
        assert!(lock_can_report(true, elapsed, [(true, true)]));
        assert!(lock_can_report(false, elapsed, [(true, false)]));
    }
}

#[cfg(test)]
mod touch_tests {
    use super::*;

    #[test]
    fn touch_activates_a_lock_control_only_on_a_tap() {
        use iced::touch::{Event, Finger};
        let mut renderer = iced::futures::executor::block_on(
            <IcedRenderer as iced::advanced::renderer::Headless>::new(
                renderer_settings(),
                Some("tiny-skia"),
            ),
        )
        .unwrap();
        let control = iced::widget::button::<ui::Message, iced::Theme, IcedRenderer>("Keyboard")
            .width(80)
            .height(32)
            .on_press(ui::Message::ToggleKeyboard);
        let mut interface = UserInterface::build(
            control,
            iced::Size::new(320.0, 200.0),
            user_interface::Cache::new(),
            &mut renderer,
        );
        let mut messages = iced_wgpu::core::shell::Bus::new();
        let id = Finger(7);
        let position = iced::Point::new(40.0, 16.0);
        let press = Event::FingerPressed { id, position };
        let release = Event::FingerLifted { id, position };
        for finish in [
            Event::FingerLost { id, position },
            Event::FingerLifted {
                id,
                position: iced::Point::new(100.0, 40.0),
            },
        ] {
            update_surface_input(
                &mut interface,
                &[iced::Event::Touch(press), iced::Event::Touch(finish)],
                iced::mouse::Cursor::Unavailable,
                &mut renderer,
                &mut messages,
                Instant::now(),
            );
            assert_eq!(messages.drain_messages().count(), 0);
        }
        update_surface_input(
            &mut interface,
            &[iced::Event::Touch(press), iced::Event::Touch(release)],
            iced::mouse::Cursor::Unavailable,
            &mut renderer,
            &mut messages,
            Instant::now(),
        );
        assert!(matches!(
            messages.drain_messages().collect::<Vec<_>>().as_slice(),
            [ui::Message::ToggleKeyboard]
        ));
    }
}
