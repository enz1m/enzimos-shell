#[path = "ui_controls.rs"]
mod controls;
use controls::*;

use enzimos_shell::i18n::{self, tr};
use enzimos_shell::session_preferences::{LockLayout, LockMaterial};
use iced::{
    Alignment, Border, Color, Element, Length, Rectangle, Shadow, Vector,
    widget::{Space, button, column, container, image, row, stack, text},
};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Message {
    Noop,
    MoveAccount(bool),
    Submit,
    Fingerprint,
    CancelFingerprint,
    /// Starts a face attempt, or retries one.
    Face,
    Account(usize),
    Accounts,
    Visibility,
    NextSession,
    PowerOff,
    Restart,
    Sleep,
    TogglePower,
    ToggleKeyboard,
    Osk(Osk),
    SwitchUser,
    NextLayout,
    Media(enzimos_shell::media::Control),
    Alarm {
        snooze: bool,
    },
}

/// A key of the on-screen keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Osk {
    Text(String),
    Backspace,
    Shift,
    Symbols,
}

/// What keyboard focus can rest on, in Tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Field,
    Fingerprint,
    Face,
    Layout,
    Account(usize),
    Accounts,
    Visibility,
    Keyboard,
    Session,
    Restart,
    PowerOff,
    Sleep,
    PowerMenu,
    SwitchUser,
    MediaPrevious,
    MediaPlayPause,
    MediaNext,
    AlarmSnooze,
    AlarmDismiss,
}

impl Target {
    pub(crate) fn message(self) -> Message {
        match self {
            Self::Field => Message::Submit,
            Self::Fingerprint => Message::Fingerprint,
            Self::Face => Message::Face,
            Self::Layout => Message::NextLayout,
            Self::Account(index) => Message::Account(index),
            Self::Accounts => Message::Accounts,
            Self::Visibility => Message::Visibility,
            Self::Keyboard => Message::ToggleKeyboard,
            Self::Session => Message::NextSession,
            Self::Restart => Message::Restart,
            Self::Sleep => Message::Sleep,
            Self::PowerMenu => Message::TogglePower,
            Self::PowerOff => Message::PowerOff,
            Self::SwitchUser => Message::SwitchUser,
            Self::MediaPrevious => Message::Media(enzimos_shell::media::Control::Previous),
            Self::MediaPlayPause => Message::Media(enzimos_shell::media::Control::PlayPause),
            Self::MediaNext => Message::Media(enzimos_shell::media::Control::Next),
            Self::AlarmSnooze => Message::Alarm { snooze: true },
            Self::AlarmDismiss => Message::Alarm { snooze: false },
        }
    }
}

/// The fingerprint reader's state, drawn as a glyph inside the password field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reader {
    Ready,
    Retry,
    Mismatch,
    /// Waiting for the password before fingerprints count again.
    Off,
    Matched,
}

/// Face unlock's state, drawn as a second glyph inside the password field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FaceGlyph {
    /// Offered; the next key, click or the glyph starts an attempt.
    Ready,
    Looking,
    /// The last attempt failed or the camera was dark; the glyph tries again.
    Retry,
    /// Waiting for the password before faces count again.
    Off,
    Matched,
}

/// What the greeter adds to the lock screen.
pub(crate) struct Greeter {
    pub choosing: bool,
    pub users: Vec<crate::accounts::User>,
    pub user: usize,
    pub primary_display: Option<String>,
    pub sessions: Vec<crate::accounts::Session>,
    pub session: usize,
    pub session_picked: bool,
    /// The question PAM asked, and whether the answer is secret; `None`
    /// while greetd has not asked yet.
    pub prompt: Option<(String, bool)>,
    pub notice: Option<String>,
    pub fingerprint: bool,
    pub fingerprint_waiting: bool,
    /// What the reader last said during a fingerprint attempt.
    pub scan: crate::fingerprint::Scan,
    /// `notice` reports on the fingerprint attempt.
    pub fingerprint_notice: bool,
    /// Face sign-in is offered for the chosen account.
    pub face: bool,
    pub face_waiting: bool,
    pub power: bool,
    pub pending_users: Option<Vec<crate::accounts::User>>,
}

impl Greeter {
    pub(crate) fn background_user(&self) -> Option<&crate::accounts::User> {
        self.users.get(if self.choosing { 0 } else { self.user })
    }

    pub(crate) fn offers_fingerprint(&self) -> bool {
        self.fingerprint && !self.choosing && !self.users.is_empty() && self.prompt.is_none()
    }
    pub(crate) fn offers_face(&self) -> bool {
        self.face && !self.choosing && !self.users.is_empty() && self.prompt.is_none()
    }
    /// A fingerprint or face attempt holds the greetd conversation.
    pub(crate) fn biometric_waiting(&self) -> bool {
        self.fingerprint_waiting || self.face_waiting
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Checking,
    Leaving(Instant),
}

pub(crate) struct Ui {
    pub started: Instant,
    pub phase: Phase,
    pub visible_until: Option<Instant>,
    pub password: String,
    pub password_locked: bool,
    pub error: Option<(String, Instant)>,
    /// What the fingerprint reader asks for, while it waits beside the password.
    pub fingerprint: Option<String>,
    /// When the reader last rejected a finger; the prompt shakes as for a wrong password.
    pub fingerprint_mismatch: Option<Instant>,
    /// The lock's reader; `None` when fingerprint unlock is not offered.
    pub reader: Option<Reader>,
    /// The lock's face unlock; `None` when it is not offered.
    pub face: Option<FaceGlyph>,
    /// What face unlock says, while it works beside the password.
    pub face_text: Option<String>,
    pub caps_lock: bool,
    focus: f32,
    pub last_input: Option<Instant>,
    prompt_dismissed: bool,
    pub name: String,
    pub clock_24h: bool,
    pub reduced_motion: bool,
    /// The desktop's high-contrast palette is on: backdrop text is solid.
    pub high_contrast: bool,
    pub greeter: Option<Greeter>,
    /// The desktop stays live under the lock, which fades itself instead.
    pub xray: bool,
    pub target: Target,
    /// The focus ring shows once the keyboard moved focus, not for pointers.
    pub focus_visible: bool,
    /// The on-screen keyboard, and its shift and symbol layers.
    pub keyboard: bool,
    pub power_menu: bool,
    power_reveal: f32,
    keyboard_reveal: f32,
    /// How far the field shows that it holds an answer.
    filled: f32,
    motion_targets: (f32, f32, f32),
    pub clock: enzimos_shell::session_preferences::LockClock,
    pub shift: bool,
    pub symbols: bool,
    pub can_switch_layout: bool,
    pub layout_badge: Option<(String, String)>,
    /// The active layout's letter keys for the on-screen keyboard.
    pub letters: Option<std::sync::Arc<enzimos_shell::osk_letters::OskLetters>>,
    /// The OS can open a greeter for another user (lock screen only).
    pub can_switch: bool,
    /// Light glass, as in the desktop's light mode; a published look without
    /// one follows the backdrop.
    pub light: Option<bool>,
    /// The dark and the light palette, whose accent and status colours the glass takes.
    pub palettes: [enzui_theme::Palette; 2],
    /// What plays in the session, while the lock screen may show it.
    pub media: Option<crate::media::NowPlaying>,
    /// What rings. Its card takes the place of the media card.
    pub alarm: Option<enzimos_shell::alarms::Ringing>,
}

const INTRO: Duration = Duration::from_millis(520);
// Delay wallpaper sharpening until the desktop crossfade finishes.
pub(crate) const FOCUS_PULL: Duration = Duration::from_millis(1100);
const OUTRO: Duration = Duration::from_millis(520);
const SHAKE: Duration = Duration::from_millis(420);
const STATUS_HEIGHT: f32 = 27.0;
const NAME_LINE: f32 = 22.0;
/// From the top of the name to the bottom of the prompt: the name, the field, the status line
/// and the gaps between them.
const NAME_FOOT: f32 = NAME_LINE + 14.0 + 42.0 + 10.0 + STATUS_HEIGHT;
/// Room for the prompt column beside the clock, wide enough that the line under the field
/// stays on one line in every language.
const PROMPT_WIDTH: f32 = 440.0;
pub(crate) const PROMPT_IDLE: Duration = Duration::from_secs(20);

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}
fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}
fn fraction(since: Instant, length: Duration, now: Instant) -> f32 {
    (now.saturating_duration_since(since).as_secs_f32() / length.as_secs_f32()).clamp(0.0, 1.0)
}

/// The room under the prompt, which a side layout lifts as it opens.
fn bottom_gap(
    clock: &enzimos_shell::session_preferences::LockClock,
    size: iced::Size,
    bottom: f32,
    side: bool,
    focus: f32,
) -> f32 {
    if side && matches!(clock.layout, LockLayout::Split | LockLayout::Corner) {
        bottom + (size.height * 0.26 - bottom) * focus
    } else {
        bottom
    }
}

/// Per-output images, uploaded once.
#[derive(Clone, Debug)]
pub(crate) struct Images {
    pub desktop: Option<image::Handle>,
    pub wallpaper: image::Handle,
    pub soft: image::Handle,
    pub has_clock: bool,
    pub has_date: bool,
    pub light: bool,
    /// Where the backdrop is light or dark, for the text drawn onto it.
    pub tone: std::sync::Arc<crate::legibility::Tone>,
}

/// The dim, dark or for a light backdrop white: opaque, and as an alpha
/// ramp from top to bottom.
fn shade(white: bool) -> &'static (image::Handle, image::Handle) {
    static SHADE: [std::sync::OnceLock<(image::Handle, image::Handle)>; 2] =
        [std::sync::OnceLock::new(), std::sync::OnceLock::new()];
    SHADE[usize::from(white)].get_or_init(|| {
        const STEPS: u32 = 256;
        // Night blue rather than black, which turns a bright sky to plain grey.
        let [r, g, b] = if white { [255; 3] } else { [10, 18, 48] };
        let ramp = (0..STEPS)
            .flat_map(|row| [r, g, b, (((row * 2 + 1) * 255 + STEPS) / (STEPS * 2)) as u8])
            .collect::<Vec<_>>();
        (
            image::Handle::from_rgba(1, 1, vec![r, g, b, 255]),
            image::Handle::from_rgba(1, STEPS, ramp),
        )
    })
}

impl Ui {
    #[cfg(feature = "greeter-preview")]
    pub(crate) fn preview_focus(&self) -> f32 {
        self.focus
    }
    pub(crate) fn new(name: String, clock_24h: bool) -> Self {
        Self {
            started: Instant::now(),
            phase: Phase::Idle,
            visible_until: None,
            password: String::new(),
            password_locked: false,
            error: None,
            fingerprint: None,
            fingerprint_mismatch: None,
            reader: None,
            face: None,
            face_text: None,
            caps_lock: false,
            focus: 0.0,
            last_input: None,
            prompt_dismissed: false,
            name,
            clock_24h,
            reduced_motion: false,
            high_contrast: false,
            greeter: None,
            xray: false,
            target: Target::Field,
            focus_visible: false,
            keyboard: false,
            power_menu: false,
            power_reveal: 0.0,
            keyboard_reveal: 0.0,
            filled: 0.0,
            motion_targets: (0.0, 0.0, 0.0),
            clock: Default::default(),
            shift: false,
            symbols: false,
            can_switch_layout: false,
            layout_badge: None,
            letters: None,
            can_switch: false,
            light: None,
            palettes: [enzui_theme::Palette::dark(), enzui_theme::Palette::light()],
            media: None,
            alarm: None,
        }
    }
    pub(crate) fn targets(&self) -> Vec<Target> {
        if self.power_menu {
            return vec![
                Target::PowerMenu,
                Target::Sleep,
                Target::Restart,
                Target::PowerOff,
            ];
        }
        if let Some(g) = self.greeter.as_ref().filter(|g| g.choosing) {
            let mut targets: Vec<_> = (0..g.users.len()).map(Target::Account).collect();
            if g.sessions.len() > 1 {
                targets.push(Target::Session);
            }
            if g.power {
                targets.push(Target::PowerMenu);
            }
            return targets;
        }
        let mut targets = vec![Target::Field];
        if self.question().1 && self.phase == Phase::Idle && !self.showing_lockout() {
            targets.push(Target::Visibility);
        }
        if self
            .greeter
            .as_ref()
            .is_some_and(Greeter::offers_fingerprint)
        {
            targets.push(Target::Fingerprint);
        }
        if self.offers_face_glyph() {
            targets.push(Target::Face);
        }
        if self.can_switch_layout && self.layout_badge.is_some() {
            targets.push(Target::Layout);
        }
        if let Some(alarm) = &self.alarm {
            if alarm.id != 0 {
                targets.push(Target::AlarmSnooze);
            }
            targets.push(Target::AlarmDismiss);
        } else if let Some(now) = self.media.as_ref().filter(|_| self.greeter.is_none()) {
            let player = &now.player;
            for (target, enabled) in [
                (Target::MediaPrevious, player.can_previous),
                (Target::MediaPlayPause, player.can_play_pause),
                (Target::MediaNext, player.can_next),
            ] {
                if enabled {
                    targets.push(target);
                }
            }
        }
        if self.greeter.as_ref().is_some_and(|g| g.users.len() > 1) {
            targets.push(Target::Accounts);
        }
        targets.push(Target::Keyboard);
        if let Some(greeter) = &self.greeter {
            if greeter.sessions.len() > 1 {
                targets.push(Target::Session);
            }
            if greeter.power {
                targets.push(Target::PowerMenu);
            }
        } else if self.can_switch {
            targets.push(Target::SwitchUser);
        }
        targets
    }
    pub(crate) fn move_focus(&mut self, forward: bool) {
        let targets = self.targets();
        let at = targets.iter().position(|t| *t == self.target).unwrap_or(0);
        let next = if forward {
            (at + 1) % targets.len()
        } else {
            (at + targets.len() - 1) % targets.len()
        };
        self.target = targets[next];
        self.focus_visible = true;
    }
    pub(crate) fn choosing(&self) -> bool {
        self.greeter.as_ref().is_some_and(|g| g.choosing)
    }

    pub(crate) fn discard_answer(&mut self) {
        self.visible_until = None;
        let mut bytes = std::mem::take(&mut self.password).into_bytes();
        // Backspace can leave earlier characters beyond the current length.
        bytes.resize(bytes.capacity(), 0);
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }

    pub(crate) fn fail(&mut self, message: String) {
        self.phase = Phase::Idle;
        self.power_menu = false;
        self.discard_answer();
        self.target = Target::Field;
        let now = Instant::now();
        self.reveal_prompt(now);
        self.error = Some((message, now));
    }

    pub(crate) fn local(&mut self, message: Message) -> Option<Message> {
        match message {
            Message::Noop => return None,
            Message::SwitchUser => {
                self.discard_answer();
                self.reveal_prompt(Instant::now());
                self.target = Target::Field;
                return Some(message);
            }
            Message::MoveAccount(forward) => {
                if let Some(g) = self.greeter.as_ref().filter(|g| g.choosing) {
                    let n = g.users.len();
                    let at = match self.target {
                        Target::Account(i) => i,
                        _ => g.user,
                    };
                    self.target = Target::Account((at + if forward { 1 } else { n - 1 }) % n);
                    self.focus_visible = true;
                }
            }
            Message::Visibility => {
                if self.phase == Phase::Idle
                    && !self.choosing()
                    && self.question().1
                    && !self.showing_lockout()
                {
                    self.visible_until = self
                        .visible_until
                        .is_none()
                        .then(|| Instant::now() + Duration::from_secs(8));
                    self.target = Target::Field;
                }
            }
            Message::Accounts | Message::Account(_) => {
                if self.phase != Phase::Idle {
                    return None;
                }
                let g = self.greeter.as_mut()?;
                if g.users.is_empty() {
                    return None;
                }
                if let Message::Account(index) = message {
                    if !g.choosing || index >= g.users.len() {
                        return None;
                    }
                    g.user = index;
                    g.choosing = false;
                    self.target = Target::Field;
                } else {
                    g.choosing = true;
                    self.target = Target::Account(g.user);
                }
                g.notice = None;
                g.prompt = None;
                self.discard_answer();
                self.error = None;
                self.keyboard = false;
                self.shift = false;
                self.symbols = false;
                self.focus_visible = true;
                self.reveal_prompt(Instant::now());
                return Some(message);
            }
            Message::ToggleKeyboard | Message::Osk(_) | Message::Submit if self.choosing() => {
                return None;
            }
            Message::TogglePower => {
                self.visible_until = None;
                self.power_menu = !self.power_menu;
                self.target = if self.power_menu {
                    Target::Sleep
                } else {
                    Target::PowerMenu
                };
            }
            Message::PowerOff | Message::Restart | Message::Sleep => {
                self.discard_answer();
                self.power_menu = false;
                self.target = Target::PowerMenu;
                return Some(message);
            }
            Message::ToggleKeyboard => {
                self.keyboard = !self.keyboard;
                self.shift = false;
                self.symbols = false;
            }
            Message::Osk(key) if self.phase == Phase::Idle => match key {
                Osk::Text(text) if self.password.chars().count() < 256 => {
                    self.password.push_str(&text);
                    self.error = None;
                    self.shift = false;
                }
                Osk::Text(_) => {}
                Osk::Backspace => {
                    self.password.pop();
                }
                Osk::Shift => self.shift = !self.shift,
                Osk::Symbols => {
                    self.symbols = !self.symbols;
                    self.shift = false;
                }
            },
            Message::Osk(_) => {}
            other => return Some(other),
        }
        self.last_input = Some(Instant::now());
        None
    }
    fn shake_started(&self) -> Option<Instant> {
        let error = self.error.as_ref().map(|(_, at)| *at);
        error.max(self.fingerprint_mismatch)
    }
    pub(crate) fn status(&self) -> String {
        self.status_line()
    }
    /// The line under the field.
    fn status_line(&self) -> String {
        let notice = self.greeter.as_ref().and_then(|g| g.notice.clone());
        match (&self.error, self.caps_lock, notice) {
            (Some((message, _)), _, _) => message.clone(),
            (None, _, Some(notice)) => notice,
            (None, true, None) => tr("shell-caps-lock-is-on").to_owned(),
            // A running face attempt says so; otherwise the reader's guidance comes first.
            _ if self.face == Some(FaceGlyph::Looking) => {
                self.face_text.clone().unwrap_or_default()
            }
            _ => self
                .fingerprint
                .clone()
                .or_else(|| self.face_text.clone())
                .unwrap_or_default(),
        }
    }
    /// Whether the face glyph shows: on the lock while face unlock is offered, and on the
    /// greeter for an account that signs in with its face.
    pub(crate) fn offers_face_glyph(&self) -> bool {
        match &self.greeter {
            Some(greeter) => greeter.face_waiting || greeter.offers_face(),
            None => self.face.is_some(),
        }
    }
    /// The face glyph's state; on the greeter, whether a face attempt runs.
    fn face_glyph(&self) -> Option<FaceGlyph> {
        match &self.greeter {
            Some(greeter) if greeter.face_waiting => Some(FaceGlyph::Looking),
            Some(greeter) if greeter.offers_face() => Some(FaceGlyph::Ready),
            Some(_) => None,
            None => self.face,
        }
    }
    /// Provides a reader hint to assistive technology while the icon is ready.
    pub(crate) fn accessible_status(&self) -> String {
        let status = self.status();
        if status.is_empty() && self.reader == Some(Reader::Ready) {
            tr("shell-fingerprint-use-sign-in-action").to_owned()
        } else {
            status
        }
    }
    /// The glyph inside the field, and whether a greeter scan is running.
    fn reader_glyph(&self) -> Option<(Reader, bool)> {
        use crate::fingerprint::Scan;
        let Some(greeter) = &self.greeter else {
            return self.reader.map(|reader| (reader, false));
        };
        let waiting = greeter.fingerprint_waiting;
        if !waiting && !greeter.offers_fingerprint() {
            return None;
        }
        let reader = match greeter.scan {
            Scan::Retry if waiting => Reader::Retry,
            Scan::NoMatch if !waiting && greeter.fingerprint_notice => Reader::Mismatch,
            _ => Reader::Ready,
        };
        Some((reader, waiting))
    }
    fn showing_lockout(&self) -> bool {
        self.password_locked && self.error.is_some() && self.password.is_empty()
    }

    pub(crate) fn question(&self) -> (String, bool) {
        if self.showing_lockout() {
            return (tr("shell-password-locked").to_owned(), true);
        }
        match &self.greeter {
            Some(Greeter {
                fingerprint_waiting: true,
                ..
            }) => (tr("shell-fingerprint-waiting").to_owned(), true),
            Some(Greeter {
                face_waiting: true, ..
            }) => (tr("shell-face-looking").to_owned(), true),
            Some(Greeter {
                prompt: Some((question, secret)),
                ..
            }) => (placeholder(question), *secret),
            Some(Greeter { prompt: None, .. }) => (tr("shell-enter-password").to_owned(), true),
            None => (tr("shell-enter-password").to_owned(), true),
        }
    }
    pub(crate) fn answer_ready(&self) -> bool {
        match &self.greeter {
            Some(g) => !g.choosing && g.users.get(g.user).is_some(),
            None => !self.password.is_empty(),
        }
    }
    pub(crate) fn session_name(&self) -> Option<&str> {
        let greeter = self.greeter.as_ref()?;
        greeter
            .sessions
            .get(greeter.session)
            .map(|s| s.name.as_str())
    }
    pub(crate) fn display_name(&self) -> &str {
        self.greeter
            .as_ref()
            .and_then(|g| g.users.get(g.user))
            .map_or(self.name.as_str(), |u| u.display.as_str())
    }
    pub(crate) fn reveal_prompt(&mut self, now: Instant) {
        self.last_input = Some(now);
        self.prompt_dismissed = false;
    }

    pub(crate) fn dismiss_prompt(&mut self) {
        self.discard_answer();
        self.prompt_dismissed = true;
        self.error = None;
        self.last_input = None;
        self.target = Target::Field;
        self.focus_visible = false;
        self.keyboard = false;
    }

    pub(crate) fn prompt_wanted(&self, now: Instant) -> bool {
        !self.prompt_dismissed
            || self.greeter.is_some()
            || !self.password.is_empty()
            || self.keyboard
            || self.power_menu
            || (self.focus_visible && self.target != Target::Field)
            || self.phase == Phase::Checking
            || self
                .last_input
                .is_some_and(|t| now.saturating_duration_since(t) < PROMPT_IDLE)
    }
    pub(crate) fn tick(&mut self, now: Instant, dt: f32) -> bool {
        let mask = self.visible_until.is_some_and(|until| now >= until);
        if mask {
            self.visible_until = None;
        }
        let before = (
            self.focus,
            self.power_reveal,
            self.keyboard_reveal,
            self.filled,
        );
        let target = if self.prompt_wanted(now) { 1.0 } else { 0.0 };
        let step = if target != self.motion_targets.0 {
            dt.min(1.0 / 60.0)
        } else {
            dt
        } / 0.64;
        self.focus = if self.focus < target {
            (self.focus + step).min(target)
        } else {
            (self.focus - step).max(target)
        };
        let power_target = if self.power_menu { 1.0 } else { 0.0 };
        let keyboard_target = if self.keyboard { 1.0 } else { 0.0 };
        let power_dt = if power_target != self.motion_targets.1 {
            dt.min(1.0 / 60.0)
        } else {
            dt
        };
        let keyboard_dt = if keyboard_target != self.motion_targets.2 {
            dt.min(1.0 / 60.0)
        } else {
            dt
        };
        self.power_reveal +=
            (power_target - self.power_reveal).clamp(-power_dt / 0.22, power_dt / 0.22);
        self.keyboard_reveal +=
            (keyboard_target - self.keyboard_reveal).clamp(-keyboard_dt / 0.35, keyboard_dt / 0.35);
        let filled = if self.password.is_empty() { 0.0 } else { 1.0 };
        let step = dt.min(1.0 / 60.0) / 0.16;
        self.filled += (filled - self.filled).clamp(-step, step);
        if self.reduced_motion {
            self.filled = filled;
            self.focus = target;
            self.power_reveal = power_target;
            self.keyboard_reveal = keyboard_target;
        }
        self.motion_targets = (target, power_target, keyboard_target);
        let controls_moving = (power_target - self.power_reveal).abs() > f32::EPSILON
            || (keyboard_target - self.keyboard_reveal).abs() > f32::EPSILON
            || (filled - self.filled).abs() > f32::EPSILON;
        let intro = now.saturating_duration_since(self.started) < FOCUS_PULL;
        let shaking = self
            .shake_started()
            .is_some_and(|at| now.saturating_duration_since(at) < SHAKE);
        let leaving = matches!(self.phase, Phase::Leaving(_));
        mask || before
            != (
                self.focus,
                self.power_reveal,
                self.keyboard_reveal,
                self.filled,
            )
            || intro
            || controls_moving
            || shaking
            || leaving
            || (self.focus - target).abs() > f32::EPSILON
            || self.phase == Phase::Checking
    }
    fn outro_duration(&self) -> Duration {
        if self.greeter.is_some() {
            Duration::from_millis(180)
        } else {
            OUTRO
        }
    }
    pub(crate) fn outro_done(&self, now: Instant) -> bool {
        matches!(self.phase, Phase::Leaving(at) if now.saturating_duration_since(at) >= self.outro_duration())
    }

    /// Whether frames drawn at `now` hide the desktop completely.
    pub(crate) fn covers(&self, now: Instant) -> bool {
        !self.xray || now.saturating_duration_since(self.started) >= INTRO
    }

    pub(crate) fn view<'a>(
        &'a self,
        images: &'a Images,
        previous: Option<(&Images, f32)>,
        primary: bool,
        size: iced::Size,
        now: Instant,
    ) -> Element<'a, Message> {
        i18n::localizer().view(|| self.localized_view(images, previous, primary, size, now))
    }
    fn localized_view<'a>(
        &'a self,
        images: &'a Images,
        previous: Option<(&Images, f32)>,
        primary: bool,
        size: iced::Size,
        now: Instant,
    ) -> Element<'a, Message> {
        // Generic sans-serif at Medium weight otherwise matches an arbitrary face.
        enzui_widgets::sans_serif_fallback::ensure_sans_serif_fallback();
        let intro = ease_out(fraction(self.started, INTRO, now));
        let outro = match self.phase {
            Phase::Leaving(at) => ease_in_out(fraction(at, self.outro_duration(), now)),
            _ => 0.0,
        };
        let focus = ease_in_out(self.focus) * (1.0 - outro);
        let content = intro * (1.0 - outro);
        let pull = ease_in_out(fraction(self.started, FOCUS_PULL, now));
        let softness = (0.60 * focus)
            .max(1.0 - pull)
            .max(outro.min(1.0) * 1.6)
            .min(1.0);

        let cover = (1.0 - intro).max(((outro - 0.35) / 0.65).clamp(0.0, 1.0));
        let presence = if self.xray { 1.0 - cover } else { 1.0 };
        // The big glass clock is clear and needs no help from the backdrop. Solid digits do.
        let lens = !self.high_contrast
            && self.clock.material().style()
                == enzimos_shell::session_preferences::ClockStyle::Glass
            && !enzui_core::material::policy_with_theme_motion(self.reduced_motion)
                .forbids_material();
        let help = |focus: f32| if lens { focus } else { 1.0 };
        // Light glass takes a white veil over a bright backdrop, which a black one would only
        // muddy. Dark glass brings a bright backdrop down to its own tone.
        let veil = |images: &Images, content: f32, focus: f32| {
            let help = help(focus);
            let light = self.light.unwrap_or(images.light);
            let white = light && images.light;
            let glare = ((images.tone.brightness() - 0.40) / 0.40).clamp(0.0, 1.0);
            let (rest, awake, bottom) = match (white, light) {
                (true, _) => (0.05, 0.07, 0.10),
                (false, true) => (0.05 + 0.05 * glare * help, 0.07, 0.12),
                (false, false) => (0.06 + 0.24 * glare * help, 0.10, 0.16),
            };
            let content = content * if self.xray { presence } else { 1.0 };
            (
                white,
                (rest * content + awake * focus) * presence,
                bottom * content,
            )
        };
        let mut layers = stack![];
        let progress = previous.map_or(1.0, |(_, t)| ease_in_out(t));
        for (images, weight) in previous
            .map(|(old, _)| (old, 1.0))
            .into_iter()
            .chain([(images, progress)])
        {
            // Sharp under soft at these opacities composites to `opacity` of
            // the blend between them.
            let opacity = presence * weight;
            let soft_alpha = opacity * softness;
            let sharp_alpha = if soft_alpha >= 0.999 {
                0.0
            } else {
                opacity * (1.0 - softness) / (1.0 - soft_alpha)
            };
            for (handle, alpha) in [(&images.wallpaper, sharp_alpha), (&images.soft, soft_alpha)] {
                layers = layers.push(
                    image(handle.clone())
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .content_fit(iced::ContentFit::Cover)
                        .opacity(alpha),
                );
            }
            let (white, dim, bottom) = veil(images, content, focus);
            let (dim, bottom) = (dim * weight, bottom * weight);
            // Use stretched textures to reduce compositing work during the animation.
            let (solid, ramp) = shade(white);
            // Over the uniform dim, the ramp composes to `dim + bottom * y`.
            let ramp_alpha = (bottom / (1.0 - dim).max(0.01)).min(1.0);
            for (handle, alpha) in [(solid, dim), (ramp, ramp_alpha)] {
                if alpha > 0.001 {
                    layers = layers.push(
                        image(handle.clone())
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .content_fit(iced::ContentFit::Fill)
                            .opacity(alpha),
                    );
                }
            }
        }
        let light = self.light.unwrap_or(images.light);
        // Dark ink needs a pale backdrop: over a dark picture it would fog the glass to grey,
        // so there light glass is clear and carries pale ink, like the name above it.
        let slate = light && (images.light || self.clock.material() == LockMaterial::Simple);
        let mut ink = Ink::new(
            &self.palettes[usize::from(slate)],
            slate,
            self.high_contrast,
        );
        ink.still = self.reduced_motion;
        let glass = Glass {
            material: self.clock.material(),
            ink,
            light,
            bright: ((images.tone.brightness() - 0.50) / 0.35).clamp(0.0, 1.0),
        };
        let over =
            |area: Rectangle, target, lean, softness, (white, dim, bottom): (bool, f32, f32)| {
                let fraction = Rectangle::new(
                    iced::Point::new(area.x / size.width, area.y / size.height),
                    iced::Size::new(area.width / size.width, area.height / size.height),
                );
                crate::legibility::Etch::over(
                    &images.tone,
                    fraction,
                    softness,
                    crate::legibility::Veil {
                        white,
                        opacity: dim + bottom * fraction.center_y().clamp(0.0, 1.0),
                    },
                    lean,
                    target,
                    self.high_contrast,
                )
            };
        let now_veil = veil(images, content, focus);
        let bare = |area, target, pale: Option<bool>| {
            // Pale ink suits every picture that is not bright; a white veil asks for slate.
            let lean = match pale {
                Some(true) => f32::INFINITY,
                Some(false) => f32::NEG_INFINITY,
                None if now_veil.0 => -0.15,
                None => 0.40,
            };
            over(area, target, lean, softness, now_veil)
        };
        let content = content * if self.xray { presence } else { 1.0 };

        let keyboard = ease_in_out(self.keyboard_reveal);
        let compact = primary && (self.keyboard_reveal > 0.001 || size.height < 420.0);
        if primary && (!images.has_clock || !images.has_date) {
            let mut clock_prefs = self.clock.clone();
            clock_prefs.show_time &= !images.has_clock;
            clock_prefs.show_date &= !images.has_date;
            let (left, top, width) =
                crate::clock_widgets::geometry(size, &self.clock, focus, keyboard);
            let alpha =
                if size.width < 680.0 && (size.height < 420.0 || self.clock.stacked(size.width)) {
                    content * (1.0 - keyboard)
                } else {
                    content
                };
            let stacked = self.clock.stacked(size.width);
            let digits = if clock_prefs.show_time {
                width
                    / enzimos_shell::lock_fonts::aspect(
                        self.clock.font_family(),
                        self.clock.weight,
                        stacked,
                    )
            } else {
                0.0
            };
            let line = if clock_prefs.show_date {
                crate::clock_widgets::date_size(width, focus, stacked) * 1.1
            } else {
                0.0
            };
            let rise = if clock_prefs.show_date {
                line - crate::clock_widgets::date_box(width, focus, stacked) * 1.1
            } else {
                0.0
            };
            let top = top - rise + 18.0 * (1.0 - intro);
            // One ink for the whole face, chosen where the digits are.
            let face = Rectangle::new(
                iced::Point::new(left, top + line),
                iced::Size::new(width, digits.max(1.0)),
            );
            let etch = bare(face, crate::legibility::LARGE, None);
            let words = Rectangle::new(
                iced::Point::new(left + (width - line * 9.0).max(0.0) * 0.5, top),
                iced::Size::new((line * 9.0).min(width), line),
            );
            let date = bare(words, crate::legibility::TEXT, Some(etch.pale));
            for (etch, area, shown) in [
                (etch, face, clock_prefs.show_time),
                (date, words, clock_prefs.show_date),
            ] {
                if shown
                    && let Some(scrim) =
                        crate::legibility::scrim(etch.faded(alpha * help(focus)), area, size)
                {
                    layers = layers.push(scrim);
                }
            }
            // Beside clear digits each line of text suits its own piece of the picture.
            let caption = Rectangle::new(
                iced::Point::new(left + width * 0.5 - 20.0, top + line + digits),
                iced::Size::new(40.0, 26.0),
            );
            let help = help(focus);
            let line_of = |area: Rectangle, awake: crate::legibility::Etch, shown: bool| {
                if help >= 1.0 {
                    return (awake.faded(alpha), None);
                }
                // Chosen for the resting screen, so that a fade never changes the ink.
                let settled = veil(images, 1.0, 0.0);
                let lean = if settled.0 { -0.15 } else { 0.20 };
                let rest = over(area, crate::legibility::TEXT, lean, 0.0, settled);
                let shadow = shown
                    .then(|| crate::legibility::shadow(rest.faded(alpha * (1.0 - help)), area))
                    .flatten();
                (rest.toward(awake, help).faded(alpha), shadow)
            };
            let (date, under_date) = line_of(words, etch, clock_prefs.show_date);
            let (caption, under_caption) =
                line_of(caption, etch, clock_prefs.show_time && !self.clock_24h);
            for shadow in [under_date, under_caption].into_iter().flatten() {
                layers = layers.push(shadow);
            }
            let clock = crate::clock_widgets::view(
                &clock_prefs,
                self,
                width,
                focus,
                alpha,
                stacked,
                crate::clock_widgets::Inks {
                    digits: etch.faded(alpha),
                    clear: 1.0 - help,
                    date,
                    caption,
                },
            );
            layers = layers.push(
                container(clock)
                    .padding(iced::Padding::ZERO.left(left).top(top.max(0.0)))
                    .width(Length::Fill)
                    .height(Length::Fill),
            );
        }
        if primary
            && !compact
            && let Some(card) = self
                .alarm_card(&glass, size, focus, keyboard, content)
                .or_else(|| self.media_card(&glass, size, focus, keyboard, content))
        {
            layers = layers.push(card);
        }
        if primary {
            let keys = OskSize::fitting(size, self.letters.as_deref());
            let bottom = if compact { 72.0 } else { size.height * 0.09 };
            let reveal = ease_out(((self.focus - 0.40) / 0.60).clamp(0.0, 1.0)) * (1.0 - outro);
            let side = size.width >= 680.0 && !compact;
            let center = match self.clock.layout {
                LockLayout::Split if side => size.width * (0.5 - 0.25 * focus),
                LockLayout::Corner if side => size.width * (0.5 + 0.22 * focus),
                _ => size.width * 0.5,
            };
            // Near a screen edge the column narrows on both sides so the prompt stays
            // centred on its layout's point.
            let column = if side {
                PROMPT_WIDTH
                    .min(2.0 * center)
                    .min(2.0 * (size.width - center))
            } else {
                size.width
            };
            let lift = bottom_gap(&self.clock, size, bottom, side, focus) + 24.0 * (1.0 - reveal);
            let keyboard_height = if self.keyboard_reveal > 0.001 {
                keys.panel() * keyboard + 8.0 * keyboard
            } else {
                0.0
            };
            let name_width = (self.display_name().chars().count() as f32 * 10.5).clamp(80.0, 320.0);
            let name = Rectangle::new(
                iced::Point::new(
                    center - name_width * 0.5,
                    size.height - lift - keyboard_height - NAME_FOOT,
                ),
                iced::Size::new(name_width, 22.0),
            );
            let etch = bare(name, crate::legibility::TEXT, None);
            if reveal > 0.001
                && !self.choosing()
                && let Some(scrim) = crate::legibility::scrim(etch.faded(reveal), name, size)
            {
                layers = layers.push(scrim);
            }
            let prompt =
                container(self.prompt(&glass, etch, reveal, now, compact, keys)).center_x(column);
            let prompt = container(prompt).padding(iced::Padding::ZERO.left(if side {
                (center - column * 0.5).max(0.0)
            } else {
                0.0
            }));
            let ui = column![
                Space::new().height(Length::Fill),
                prompt,
                Space::new().height(lift)
            ]
            .height(Length::Fill);
            if reveal > 0.001 {
                layers = layers.push(ui);
            }
        }
        if primary && let Some(corners) = self.corners(&glass, content) {
            layers = layers.push(corners);
        }

        if primary && self.power_reveal > 0.001 {
            layers = layers.push(self.power_popup(&glass, content, size));
        }

        // The desktop as it was at lock time: covers everything while the
        // lock arrives and returns while it leaves.
        if let Some(desktop) = images.desktop.clone()
            && cover > 0.001
        {
            layers = layers.push(
                image(desktop)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(iced::ContentFit::Fill)
                    .opacity(cover),
            );
        }
        layers.into()
    }

    fn prompt<'a>(
        &'a self,
        glass: &Glass,
        etch: crate::legibility::Etch,
        focus: f32,
        now: Instant,
        compact: bool,
        keys: OskSize,
    ) -> Element<'a, Message> {
        let shake = if self.reduced_motion {
            0.0
        } else {
            self.shake_started().map_or(0.0, |at| {
                let t = fraction(at, SHAKE, now);
                (t * 34.0).sin() * 10.0 * (1.0 - t)
            })
        };
        let alpha = focus;
        let ink = glass.ink;
        let white = move |a: f32| ink.text(a);
        if let Some(g) = self.greeter.as_ref().filter(|g| g.choosing) {
            let current = match self.target {
                Target::Account(i) => i,
                _ => g.user,
            };
            let first = current
                .saturating_sub(1)
                .min(g.users.len().saturating_sub(3));
            let mut list = column![].spacing(8).align_x(Alignment::Center);
            for (index, user) in g.users.iter().enumerate().skip(first).take(3) {
                let active = index == current;
                let label = if g
                    .users
                    .iter()
                    .any(|u| u.name != user.name && u.display == user.display)
                {
                    format!("{} ({})", user.display, user.name)
                } else {
                    user.display.clone()
                };
                let item = row![
                    crate::avatars::view(Some(&user.name), &user.display, glass.light, 40.0, alpha),
                    text(label)
                        .size(16)
                        .font(face(iced::font::Weight::Medium))
                        .color(white(alpha))
                        .wrapping(iced::widget::text::Wrapping::None)
                        .ellipsis(iced::widget::text::Ellipsis::End)
                ]
                .spacing(12)
                .align_y(Alignment::Center);
                let pick = account_button(ink, item.into(), Message::Account(index), active, alpha);
                list = list.push(frosted(glass, pick, 20.0, alpha));
            }
            if g.users.len() > 3 {
                list = list.push(
                    row![
                        chevron(
                            glass,
                            "chevron-up",
                            Message::MoveAccount(false),
                            alpha,
                            false
                        ),
                        chevron(
                            glass,
                            "chevron-down",
                            Message::MoveAccount(true),
                            alpha,
                            false
                        )
                    ]
                    .spacing(12),
                );
            }
            if let Some((message, _)) = &self.error {
                list = list.push(status_chip(
                    glass,
                    message.clone(),
                    ink.danger(alpha),
                    alpha,
                ));
            }
            return list.into();
        }
        let name = self.display_name();
        let avatar_side = if compact { 40.0 } else { 76.0 };
        let username = self
            .greeter
            .as_ref()
            .and_then(|g| g.users.get(g.user))
            .map(|u| u.name.as_str());
        let picture = crate::avatars::view(username, name, glass.light, avatar_side, alpha);
        // A pale rim parts the picture from any backdrop.
        let rim = if glass.light { 0.80 } else { 0.34 } * alpha;
        let avatar: Element<'a, Message> = stack![
            picture,
            container(Space::new())
                .width(avatar_side)
                .height(avatar_side)
                .style(move |_| container::Style {
                    border: Border {
                        radius: (avatar_side * 0.5).into(),
                        width: if compact { 1.0 } else { 1.5 },
                        color: Color::from_rgba(1.0, 1.0, 1.0, rim,),
                    },
                    shadow: Shadow {
                        color: Color::from_rgba(0.02, 0.03, 0.07, 0.22 * alpha),
                        offset: Vector::new(0.0, 4.0),
                        blur_radius: 16.0,
                    },
                    ..Default::default()
                })
        ]
        .into();
        let checking = self.phase == Phase::Checking;
        let (question, secret) = self.question();
        let ring = |target: Target| self.focus_visible && self.target == target;
        let field_text = if self.password.is_empty() {
            text(question).size(15).color(ink.quiet(alpha))
        } else if secret && self.visible_until.is_none() {
            let dots = "●".repeat(self.password.chars().count().min(32));
            text(dots).size(11).color(white(alpha))
        } else {
            text(self.password.clone()).size(15).color(white(alpha))
        };
        let field_text = field_text
            .wrapping(iced::widget::text::Wrapping::None)
            .ellipsis(if self.password.is_empty() {
                iced::widget::text::Ellipsis::End
            } else {
                iced::widget::text::Ellipsis::Start
            });
        let sendable = !checking && self.answer_ready();
        let filled = if checking {
            0.0
        } else {
            ease_in_out(self.filled)
        };
        let glyph_ink = {
            let (rest, lit) = (white(if checking { 1.0 } else { 0.70 }), ink.on_accent);
            let mix = |a: f32, b: f32| a + (b - a) * filled;
            Color::from_rgba(
                mix(rest.r, lit.r),
                mix(rest.g, lit.g),
                mix(rest.b, lit.b),
                mix(rest.a, lit.a) * alpha,
            )
        };
        let arrow = container(
            text(if checking { "…" } else { "→" })
                .size(17)
                .color(glyph_ink),
        )
        .center_x(30)
        .center_y(30);
        let arrow = control(
            ink,
            arrow,
            sendable.then_some(Message::Submit),
            15.0,
            0.12,
            false,
            alpha,
        )
        .style_focus(move |_, status| {
            use enzui_widgets::focus_button::FocusStatus;
            // The button lights up once there is an answer to send.
            let extra = match status {
                FocusStatus::Hovered => 0.12,
                FocusStatus::Pressed => 0.24,
                _ => 0.0,
            };
            let (rest, lit) = (ink.wash(0.12 + extra), ink.fill);
            let toward = if ink.light { 0.0 } else { 1.0 };
            let shift = |c: f32| c + (toward - c) * extra * 0.8;
            let mix = |a: f32, b: f32| a + (shift(b) - a) * filled;
            button::Style {
                background: Some(
                    Color::from_rgba(
                        mix(rest.r, lit.r),
                        mix(rest.g, lit.g),
                        mix(rest.b, lit.b),
                        (rest.a + (1.0 - rest.a) * filled) * alpha,
                    )
                    .into(),
                ),
                border: Border {
                    radius: 15.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        });
        let field_ring = ring(Target::Field);
        let glyph = self.reader_glyph().map(|(reader, active)| {
            let tint = match reader {
                Reader::Ready => white(if active { 1.0 } else { 0.78 } * alpha),
                Reader::Retry => ink.warning(alpha),
                Reader::Mismatch => ink.danger(alpha),
                Reader::Off => white(if ink.light { 0.40 } else { 0.32 } * alpha),
                Reader::Matched => ink.success(alpha),
            };
            let mark = container(
                enzui_widgets::icon::enz_icon(if active {
                    "key-round"
                } else {
                    "fingerprint-pattern"
                })
                .size(18.0)
                .tint(tint)
                .into_element::<Message>(),
            )
            .center_x(30)
            .center_y(30);
            if self.greeter.is_none() {
                return Element::from(mark);
            }
            let focused = ring(Target::Fingerprint);
            let message = if active {
                Some(Message::CancelFingerprint)
            } else {
                (!checking).then_some(Message::Fingerprint)
            };
            let rest = if active { 0.18 } else { 0.0 };
            control(ink, mark, message, 15.0, rest, focused, alpha).into()
        });
        let camera = self.face_glyph().map(|state| {
            let waiting = self.greeter.as_ref().is_some_and(|g| g.face_waiting);
            let tint = match state {
                FaceGlyph::Ready => white(0.78 * alpha),
                FaceGlyph::Looking => white(alpha),
                FaceGlyph::Retry => ink.warning(alpha),
                FaceGlyph::Off => white(if ink.light { 0.40 } else { 0.32 } * alpha),
                FaceGlyph::Matched => ink.success(alpha),
            };
            let mark = container(
                enzui_widgets::icon::enz_icon(if waiting { "key-round" } else { "scan-face" })
                    .size(18.0)
                    .tint(tint)
                    .into_element::<Message>(),
            )
            .center_x(30)
            .center_y(30);
            let focused = ring(Target::Face);
            let message = if waiting {
                Some(Message::CancelFingerprint)
            } else if self.greeter.is_some() {
                (!checking).then_some(Message::Face)
            } else {
                matches!(state, FaceGlyph::Ready | FaceGlyph::Retry).then_some(Message::Face)
            };
            let active = state == FaceGlyph::Looking;
            let rest = if active { 0.18 } else { 0.0 };
            Element::from(control(ink, mark, message, 15.0, rest, focused, alpha))
        });
        let has_glyph = glyph.is_some() || camera.is_some();
        let mut field_row = row![].align_y(Alignment::Center).spacing(6);
        if let Some(glyph) = glyph {
            field_row = field_row.push(glyph);
        }
        if let Some(camera) = camera {
            field_row = field_row.push(camera);
        }
        field_row = field_row.push(
            container(field_text)
                .clip(true)
                .padding([0, if has_glyph { 0 } else { 6 }])
                .width(Length::Fill)
                .center_y(Length::Fill),
        );
        if let Some((code, _)) = &self.layout_badge {
            field_row = field_row.push(if self.can_switch_layout {
                layout_badge(ink, code.clone(), ring(Target::Layout), alpha)
            } else {
                container(
                    text(code.clone())
                        .size(13)
                        .font(face(iced::font::Weight::Medium))
                        .color(ink.quiet(alpha)),
                )
                .center_y(30)
                .padding([0, 5])
                .into()
            });
        }
        if secret && !self.showing_lockout() {
            let focused = ring(Target::Visibility);
            let name = if self.visible_until.is_some() {
                "eye-off"
            } else {
                "eye"
            };
            field_row = field_row.push(control(
                ink,
                container(icon(ink, name, 17.0, 0.85 * alpha))
                    .center_x(30)
                    .center_y(30),
                (!checking).then_some(Message::Visibility),
                15.0,
                0.0,
                focused,
                alpha,
            ));
        }
        if !self.showing_lockout() {
            field_row = field_row.push(arrow);
        }
        let failed = self.error.is_some()
            || self
                .fingerprint_mismatch
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(2));
        // The field is lit while it holds an answer, and in the error colour after a refusal.
        let (halo, lit) = if failed && self.password.is_empty() {
            (ink.alert, 1.0)
        } else {
            (
                ink.accent,
                if field_ring {
                    1.0
                } else {
                    ease_in_out(self.filled)
                },
            )
        };
        let pill = raised(
            glass,
            container(field_row)
                .padding(iced::Padding::from([5, 5]).left(if has_glyph { 6.0 } else { 14.0 }))
                .width(350)
                .height(42)
                .style(move |_| container::Style {
                    border: Border {
                        radius: 21.0.into(),
                        width: if field_ring { 2.0 } else { 1.5 },
                        color: halo.scale_alpha(lit * alpha),
                    },
                    ..Default::default()
                }),
            21.0,
            alpha,
            {
                let base = if ink.light { 0.16 } else { 0.30 };
                let mix = |a: f32, b: f32| a + (b - a) * lit;
                Shadow {
                    color: Color::from_rgba(
                        mix(0.02, halo.r),
                        mix(0.03, halo.g),
                        mix(0.07, halo.b),
                        mix(base, 0.42) * alpha,
                    ),
                    offset: Vector::new(0.0, mix(4.0, 0.0)),
                    blur_radius: mix(18.0, 14.0),
                }
            },
        );
        let status = self.status_line();
        // A frosted backing keeps the line legible over any wallpaper tone.
        let status: Element<'a, Message> = if status.is_empty() {
            Space::new().height(STATUS_HEIGHT).into()
        } else {
            let tint = if self.error.is_some() || failed {
                ink.danger(alpha)
            } else if self.greeter.as_ref().is_none_or(|g| g.notice.is_none()) && self.caps_lock {
                ink.warning(alpha)
            } else {
                white(0.95 * alpha)
            };
            status_chip(glass, status, tint, alpha)
        };
        let many = self.greeter.as_ref().is_some_and(|g| g.users.len() > 1);
        let name_text = text(name.to_owned())
            .size(19)
            .line_height(iced::Pixels(NAME_LINE))
            .color(Color {
                a: alpha,
                ..etch.fill
            })
            .font(face(iced::font::Weight::Semibold));
        let name_row: Element<'a, Message> = if many {
            row![
                chevron(
                    glass,
                    "chevron-left",
                    Message::Accounts,
                    alpha,
                    ring(Target::Accounts)
                ),
                name_text
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into()
        } else {
            name_text.into()
        };
        let rise = 10.0 * (1.0 - focus);
        let prompt = column![Space::new().height(rise)];
        let identity: Element<'a, Message> = if compact {
            row![avatar, name_row]
                .spacing(10)
                .align_y(Alignment::Center)
                .into()
        } else {
            column![avatar, Space::new().height(12), name_row]
                .align_x(Alignment::Center)
                .into()
        };
        let mut prompt = prompt
            .push(
                column![
                    identity,
                    Space::new().height(if compact { 8 } else { 14 }),
                    row![
                        Space::new().width(shake.max(0.0)),
                        pill,
                        Space::new().width((-shake).max(0.0))
                    ],
                    Space::new().height(10),
                    status,
                ]
                .align_x(Alignment::Center),
            )
            .align_x(Alignment::Center);
        if self.keyboard_reveal > 0.001 {
            let reveal = ease_in_out(self.keyboard_reveal);
            let height = keys.panel() * reveal;
            prompt = prompt.push(Space::new().height(8.0 * reveal)).push(
                container(self.on_screen_keyboard(glass, alpha * reveal, keys))
                    .height(height)
                    .clip(true),
            );
        }
        prompt.into()
    }

    pub(crate) fn corners<'a>(
        &'a self,
        glass: &Glass,
        content: f32,
    ) -> Option<Element<'a, Message>> {
        let alpha = content;
        let ring = |target: Target| self.focus_visible && self.target == target;
        let keyboard = icon_chip(
            glass,
            &Caption {
                icon: "keyboard",
                label: if self.keyboard {
                    tr("shell-hide-keyboard")
                } else {
                    tr("shell-keyboard")
                },
                trailing: false,
                open: self.keyboard,
            },
            Message::ToggleKeyboard,
            alpha,
            ring(Target::Keyboard),
        );
        let mut left = row![].spacing(8).align_y(Alignment::Center);
        let mut power = row![].spacing(8);
        if let Some(greeter) = self.greeter.as_ref() {
            left = left.push(match greeter.sessions.get(greeter.session) {
                Some(session) if greeter.sessions.len() > 1 => icon_chip(
                    glass,
                    &Caption {
                        icon: "chevron-down",
                        label: &session.name,
                        trailing: true,
                        open: false,
                    },
                    Message::NextSession,
                    alpha,
                    ring(Target::Session),
                ),
                Some(session) => chip(glass, session.name.clone(), None, alpha, false),
                None => chip(
                    glass,
                    tr("shell-no-desktop-session-is-installed").to_owned(),
                    None,
                    alpha,
                    false,
                ),
            });
            if greeter.power {
                power = power.push(icon_button(
                    glass,
                    "power",
                    Message::TogglePower,
                    alpha,
                    ring(Target::PowerMenu),
                    self.power_menu,
                ));
            }
        }
        if !self.choosing() {
            left = left.push(keyboard);
        }
        if self.greeter.is_none() && self.can_switch {
            power = power.push(chip(
                glass,
                tr("shell-switch-user").to_owned(),
                Some(Message::SwitchUser),
                alpha,
                ring(Target::SwitchUser),
            ));
        }
        Some(
            container(
                row![left, Space::new().width(Length::Fill), power].align_y(Alignment::Center),
            )
            .padding(24)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_bottom(Length::Fill)
            .into(),
        )
    }

    // Under the clock face, so it moves with the clock as the prompt opens.
    fn card_place(&self, size: iced::Size, focus: f32, keyboard: f32, height: f32) -> (f32, f32) {
        let stacked = self.clock.stacked(size.width);
        let (left, top, width) = crate::clock_widgets::geometry(size, &self.clock, focus, keyboard);
        let digits = if self.clock.show_time {
            width
                / enzimos_shell::lock_fonts::aspect(
                    self.clock.font_family(),
                    self.clock.weight,
                    stacked,
                )
        } else {
            0.0
        };
        let date = if self.clock.show_date {
            crate::clock_widgets::date_box(width, focus, stacked) * 1.2
        } else {
            0.0
        };
        let card_width = card_width(size);
        let card_left = (left + width * 0.5 - card_width * 0.5)
            .clamp(16.0, (size.width - card_width - 16.0).max(16.0));
        let card_top = (top + digits + date + 24.0).min(size.height - height - 24.0);
        (card_left, card_top.max(0.0))
    }

    /// The title and second line of what rings.
    pub(crate) fn alarm_lines(&self) -> Option<(&str, String)> {
        use chrono::TimeZone;
        let alarm = self.alarm.as_ref()?;
        let time = chrono::Local
            .timestamp_millis_opt(alarm.at)
            .single()
            .map(|at| enzimos_shell::i18n::time(&at, self.clock_24h))
            .unwrap_or_default();
        let detail = if alarm.muted {
            format!("{time}  ·  {}", tr("shell-alarm-muted"))
        } else {
            time
        };
        Some((&alarm.label, detail))
    }

    fn alarm_card<'a>(
        &'a self,
        glass: &Glass,
        size: iced::Size,
        focus: f32,
        keyboard: f32,
        alpha: f32,
    ) -> Option<Element<'a, Message>> {
        const BUTTON: f32 = 40.0;
        const INSET: f32 = 10.0;
        const RADIUS: f32 = 18.0;
        const HEIGHT: f32 = CARD_ART + BUTTON + 3.0 * INSET;
        let alarm = self.alarm.as_ref()?;
        let (title, detail) = self.alarm_lines()?;
        if alpha <= 0.001 {
            return None;
        }
        let ink = glass.ink;
        let button = |label: &'static str, target: Target| -> Element<'a, Message> {
            let focused = self.focus_visible && self.target == target;
            let label = container(
                text(tr(label))
                    .size(14)
                    .font(face(iced::font::Weight::Medium))
                    .color(ink.text(0.95 * alpha)),
            )
            .center_x(Length::Fill)
            .center_y(BUTTON);
            control(
                ink,
                label,
                Some(target.message()),
                RADIUS - INSET,
                0.12,
                focused,
                alpha,
            )
            .width(Length::Fill)
            .into()
        };
        let snooze = (alarm.id != 0).then(|| button("shell-alarm-snooze", Target::AlarmSnooze));
        let glyph = if alarm.id == 0 {
            "hourglass"
        } else {
            "alarm-clock"
        };
        let card = frosted(
            glass,
            container(
                column![
                    row![
                        card_glyph(ink, glyph, RADIUS - INSET, alpha),
                        column![
                            card_line(ink, title, 15.0, 0.95 * alpha, iced::font::Weight::Semibold),
                            card_line(ink, &detail, 13.0, 0.72 * alpha, iced::font::Weight::Normal),
                        ]
                        .spacing(2),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                    row![]
                        .push(snooze)
                        .push(button("shell-alarm-dismiss", Target::AlarmDismiss))
                        .spacing(8),
                ]
                .spacing(INSET),
            )
            .padding(INSET)
            .width(card_width(size)),
            RADIUS,
            alpha,
        );
        let (left, top) = self.card_place(size, focus, keyboard, HEIGHT);
        Some(
            container(card)
                .padding(iced::Padding::ZERO.left(left).top(top))
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }

    fn media_card<'a>(
        &'a self,
        glass: &Glass,
        size: iced::Size,
        focus: f32,
        keyboard: f32,
        alpha: f32,
    ) -> Option<Element<'a, Message>> {
        use enzimos_shell::media::Status;
        const HEIGHT: f32 = CARD_ART + 20.0;
        const RADIUS: f32 = 18.0;
        const INSET: f32 = 10.0;
        // Concentric with the card's corner.
        const ART_RADIUS: f32 = RADIUS - INSET;
        let now = self.media.as_ref()?;
        if self.greeter.is_some() || !self.clock.show_media || alpha <= 0.001 {
            return None;
        }
        let player = &now.player;
        let ink = glass.ink;
        let (card_left, card_top) = self.card_place(size, focus, keyboard, HEIGHT);
        let art: Element<'a, Message> = match &now.art {
            Some(handle) => image(handle.clone())
                .width(CARD_ART)
                .height(CARD_ART)
                .border_radius(ART_RADIUS)
                .opacity(alpha)
                .into(),
            None => card_glyph(ink, "music", ART_RADIUS, alpha),
        };
        let line = |words: &str, size: f32, strength: f32, weight| {
            card_line(ink, words, size, strength * alpha, weight)
        };
        let (title, subtitle) = now.lines();
        let playing = player.status == Status::Playing;
        let control = |name: &'static str, target: Target, enabled: bool| -> Element<'a, Message> {
            let focused = self.focus_visible && self.target == target;
            let shown = if enabled { alpha } else { 0.35 * alpha };
            let glyph = container(icon(ink, name, 20.0, shown))
                .center_x(36)
                .center_y(36);
            let message = enabled.then(|| target.message());
            control(ink, glyph, message, 18.0, 0.0, focused, alpha).into()
        };
        let card = frosted(
            glass,
            container(
                row![
                    art,
                    column![line(title, 15.0, 0.95, iced::font::Weight::Semibold)]
                        .push(subtitle.map(|words| line(
                            words,
                            13.0,
                            0.72,
                            iced::font::Weight::Normal
                        )))
                        .spacing(2)
                        .width(Length::Fill),
                    control("skip-back", Target::MediaPrevious, player.can_previous),
                    control(
                        if playing { "pause" } else { "play" },
                        Target::MediaPlayPause,
                        player.can_play_pause
                    ),
                    control("skip-forward", Target::MediaNext, player.can_next),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            // The last control's own inset makes up the rest of the right edge.
            .padding(iced::Padding::new(INSET).right(INSET - 4.0))
            .width(card_width(size)),
            RADIUS,
            alpha,
        );
        Some(
            container(card)
                .padding(iced::Padding::ZERO.left(card_left).top(card_top))
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }
}

const CARD_ART: f32 = 56.0;

fn card_width(size: iced::Size) -> f32 {
    360f32.min(size.width - 32.0)
}

fn card_glyph<'a>(ink: Ink, name: &str, radius: f32, alpha: f32) -> Element<'a, Message> {
    container(icon(ink, name, 24.0, 0.8 * alpha))
        .center_x(CARD_ART)
        .center_y(CARD_ART)
        .style(move |_| container::Style {
            background: Some(ink.wash(0.12 * alpha).into()),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn card_line<'a>(
    ink: Ink,
    words: &str,
    size: f32,
    strength: f32,
    weight: iced::font::Weight,
) -> Element<'a, Message> {
    text(words.to_owned())
        .size(size)
        .color(ink.text(strength))
        .font(face(weight))
        .wrapping(iced::widget::text::Wrapping::None)
        .ellipsis(iced::widget::text::Ellipsis::End)
        .width(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockout_notice_keeps_password_input_private_and_ready() {
        let mut ui = Ui::new(String::new(), true);
        ui.fail(tr("shell-too-many-attempts-try-again-later").into());
        ui.password_locked = true;
        assert!(ui.question().1 && ui.showing_lockout());
        assert!(!ui.targets().contains(&Target::Visibility));
        ui.local(Message::Osk(Osk::Text("a".into())));
        assert!(ui.answer_ready() && ui.question().1);
        assert!(ui.visible_until.is_none() && !ui.showing_lockout());
    }

    #[test]
    fn switching_users_or_hiding_the_lock_discards_unsubmitted_answers() {
        let mut ui = Ui::new(String::new(), true);
        ui.can_switch = true;
        for visible in [false, true] {
            for switch in [false, true] {
                ui.password.push_str("őű");
                if visible {
                    ui.local(Message::Visibility);
                }
                if switch {
                    ui.target = Target::SwitchUser;
                    assert_eq!(ui.local(ui.target.message()), Some(Message::SwitchUser));
                } else {
                    ui.dismiss_prompt();
                }
                ui.reveal_prompt(Instant::now());
                assert!(ui.password.is_empty());
                assert!(ui.visible_until.is_none());
                assert_eq!(ui.target, Target::Field);
            }
        }
    }
}
