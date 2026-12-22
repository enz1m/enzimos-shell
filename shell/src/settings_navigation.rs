use super::row_form::{FIELDS, FORM};
use super::{Message, SettingsApp};
use enzimos_shell::settings_catalog::{Category, SECTIONS, Section};
use iced::{
    Rectangle, Subscription, Task, Vector,
    advanced::widget::{
        Id, Operation,
        operation::{Focusable, Outcome, Scrollable},
    },
    window,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

// The route also keeps conditional controls visible after the decoration disappears.
#[derive(Clone, Copy, Debug)]
pub(super) enum Highlight {
    Pending,
    Holding(Instant),
    Fading(Instant, f32),
    Hidden,
}

impl Highlight {
    pub(super) fn start(&mut self, now: Instant, reduced: bool) {
        if matches!(self, Self::Pending) {
            let hold = if reduced { 1500 } else { 1000 };
            *self = Self::Holding(now + Duration::from_millis(hold));
        }
    }

    pub(super) fn advance(&mut self, now: Instant, reduced: bool) {
        let (Self::Holding(until) | Self::Fading(until, _)) = *self else {
            return;
        };
        let Some(elapsed) = now.checked_duration_since(until) else {
            return;
        };
        let fade = Duration::from_millis(400);
        *self = if reduced || elapsed >= fade {
            Self::Hidden
        } else {
            Self::Fading(until, 1.0 - elapsed.div_duration_f32(fade))
        };
    }

    pub(super) fn opacity(self) -> f32 {
        match self {
            Self::Pending | Self::Holding(_) => 1.0,
            Self::Fading(_, opacity) => opacity,
            Self::Hidden => 0.0,
        }
    }

    pub(super) fn subscription(self) -> Subscription<Message> {
        match self {
            Self::Holding(until) => Subscription::run_with(until, |until| {
                let deadline = *until;
                iced::futures::stream::once(async move {
                    tokio::time::sleep_until(deadline.into()).await;
                    Message::HighlightFrame
                })
            }),
            Self::Fading(..) => window::frames().map(|_| Message::HighlightFrame),
            Self::Pending | Self::Hidden => Subscription::none(),
        }
    }
}

const MAX_HISTORY: usize = 64;
pub(super) const BACK_BUTTON: &str = "settings-navigation-back";
pub(super) const FORWARD_BUTTON: &str = "settings-navigation-forward";

/// The titlebar button that should take focus after one of the pair spends
/// its last entry and disables under focus.
fn partner_focus(forward: bool, can_go_back: bool, can_go_forward: bool) -> Option<&'static str> {
    match forward {
        false if !can_go_back && can_go_forward => Some(FORWARD_BUTTON),
        true if !can_go_forward && can_go_back => Some(BACK_BUTTON),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HistoryEntry {
    pub page: Category,
    pub section: Option<&'static str>,
    pub scroll_y: f32,
}

impl SettingsApp {
    pub(super) fn traverse_focus(
        &self,
        direction: enzui_core::focus::Traversal,
        window: window::Id,
    ) -> Task<Message> {
        use enzui_core::{app_runtime::window_operation_task, focus::traversal_operation};

        let operation = self.first_search_destination().map_or_else(
            || traversal_operation(direction),
            |destination| {
                Box::new(SearchFocusOrder {
                    direction,
                    first_result: format!("find-group-{}", destination.route()).into(),
                    search: None,
                    result: None,
                    focused: None,
                    total: 0,
                })
            },
        );
        window_operation_task(window, operation)
    }

    pub(super) fn sections(&self, category: Category) -> Vec<Section> {
        SECTIONS
            .iter()
            .copied()
            .filter(|s| s.category == category)
            .filter(|s| {
                self.layout_preview
                    || !matches!(
                        s.route,
                        "bar-layout/items"
                            | "notifications/dnd"
                            | "notifications/position"
                            | "notifications/history"
                            | "notifications/applications"
                            | "plugins/installed"
                    )
            })
            .filter(|s| s.route != "dock/enabled" || self.dock_route_shown("enabled"))
            .filter(|s| s.route != "wallpaper/source" || self.wallpaper.supported)
            .filter(|s| {
                s.route != "sizing/frame_width"
                    || self.settings.shell_style == enzimos_shell::shell_style::ShellStyle::Frame
            })
            .filter(|s| {
                s.route != "appearance/islands_height"
                    || self.settings.shell_style == enzimos_shell::shell_style::ShellStyle::Islands
            })
            .collect()
    }
    pub(super) fn section_available(&self, section: Section) -> bool {
        if !self.category_available(section.category) || self.route_refused(section.route) {
            return false;
        }
        if SECTIONS.iter().any(|known| known.route == section.route) {
            self.sections(section.category)
                .iter()
                .any(|known| known.route == section.route)
        } else {
            true
        }
    }
    pub(super) fn section(&mut self, route: &'static str) -> Task<Message> {
        let Some(section) = enzimos_shell::settings_catalog::find_section(route) else {
            return Task::none();
        };
        if !self.section_available(section) {
            return Task::none();
        }
        self.record_history(section.category, Some(section.route));
        self.file_chooser_leave();
        self.startup.close();
        self.backup_setup_leave();
        if section.category != Category::Phone {
            self.phone_leave();
        }
        if section.category != Category::Users {
            self.users_leave();
        }
        if section.category != Category::PrivacySecurity {
            self.disk_unlock_leave();
        }
        self.controls.navigation();
        self.numeric.cancel();
        self.nav.dismiss_overlay();
        self.menu = None;
        self.filter.clear();
        self.highlighted = None;
        self.reveal_pending = false;
        self.restore_view = None;
        let entering = self.page != section.category;
        if entering {
            self.navigation.reset_scroll();
        }
        self.leave_page_error(section.category);
        self.page = section.category;
        self.navigation.expanded = Some(section.category);
        self.navigation.request(route);
        let ai = if section.category == Category::Ai {
            self.local_ai_read()
        } else {
            Task::none()
        };
        Task::batch([
            self.read_controls(),
            self.read_wallpaper_gallery(),
            self.warm_wallpaper_preview(),
            if entering {
                self.read_system(true)
            } else {
                Task::none()
            },
            self.read_users(),
            ai,
        ])
    }
    pub(super) fn observe_scrolled_section(&mut self) -> Task<Message> {
        let Some(window) = self.window else {
            return Task::none();
        };
        if !self.filter.trim().is_empty() || self.navigation.moving() {
            return Task::none();
        }
        let sections = self.sections(self.page);
        if sections.is_empty() {
            return Task::none();
        }
        self.navigation.spy_revision = self.navigation.spy_revision.wrapping_add(1);
        let revision = self.navigation.spy_revision;
        iced_runtime::task::widget_in(window, ViewportSections::new(sections))
            .map(move |route| Message::SectionObserved(revision, route))
    }

    /// Brings the open form into view and puts the cursor in its first field.
    pub(super) fn show_form(&mut self) -> Task<Message> {
        let Some(window) = self.window else {
            return Task::none();
        };
        self.navigation.cancel();
        self.navigation.locating = true;
        let epoch = self.navigation.epoch;
        Task::batch([
            iced_runtime::task::widget_in(window, Locate::form())
                .map(move |position| Message::SectionLocated(epoch, position)),
            enzui_core::app_runtime::window_operation_task(window, Box::new(FormFocus::default())),
        ])
    }

    /// Focuses the control that opened a form, unless the focus is elsewhere.
    pub(super) fn focus_after_form(&self, opener: &str) -> Task<Message> {
        self.window.map_or_else(Task::none, |window| {
            enzui_core::app_runtime::window_operation_task(
                window,
                Box::new(FocusUnless {
                    target: opener.to_owned().into(),
                    focused: false,
                }),
            )
        })
    }

    pub(super) fn reveal_route(&mut self, route: &'static str) -> Task<Message> {
        self.navigation.request(route);
        self.navigation_frame()
    }

    pub(super) fn navigation_frame(&mut self) -> Task<Message> {
        let Some(window) = self.window else {
            return Task::none();
        };
        if !self.navigation_ready() {
            return Task::none();
        }
        if let Some(route) = self.navigation.pending.take() {
            self.navigation.locating = true;
            let epoch = self.navigation.epoch;
            return iced_runtime::task::widget_in(window, Locate::new(route))
                .map(move |position| Message::SectionLocated(epoch, position));
        }
        if let Some(y) = self.navigation.sample(Instant::now()) {
            return iced::widget::operation::scroll_to(
                "settings-scroll",
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
                iced::widget::operation::Animation::Instant,
            );
        }
        Task::none()
    }

    pub(super) fn navigation_ready(&self) -> bool {
        self.navigation
            .pending
            .is_none_or(|route| self.route_ready(route))
    }

    pub(super) fn current_location(&self) -> HistoryEntry {
        HistoryEntry {
            page: self.page,
            section: self.navigation.selected,
            scroll_y: self.navigation.scroll.get().y,
        }
    }

    pub(super) fn record_history(
        &mut self,
        target_page: Category,
        target_section: Option<&'static str>,
    ) {
        let from = self
            .navigation
            .pre_filter
            .take()
            .unwrap_or_else(|| self.current_location());
        if from.page == target_page
            && (target_section.is_none() || from.section == target_section)
            && from.scroll_y <= 2.0
        {
            return;
        }
        self.navigation.push_back(from);
    }

    /// A failed change is reported on the page it was made on.
    pub(super) fn leave_page_error(&mut self, target: Category) {
        if target != self.page {
            self.error = None;
        }
    }

    /// Activates a titlebar history button. Keyboard traversal continues from
    /// its partner when the pressed button disables itself.
    pub(super) fn history_button(&mut self, forward: bool) -> Task<Message> {
        let task = self.navigate_history(forward);
        match partner_focus(
            forward,
            self.navigation.can_go_back(),
            self.navigation.can_go_forward(),
        ) {
            Some(partner) => Task::batch([task, iced::widget::operation::focus(partner)]),
            None => task,
        }
    }
    pub(super) fn navigate_history(&mut self, forward: bool) -> Task<Message> {
        if self.closing || self.shortcuts.capturing() {
            return Task::none();
        }
        let target = loop {
            let next = if forward {
                self.navigation.forward.pop()
            } else {
                self.navigation.back.pop_back()
            };
            let Some(entry) = next else {
                return Task::none();
            };
            if self.category_available(entry.page) && !self.route_refused(entry.page.page()) {
                break entry;
            }
        };
        let current = self
            .navigation
            .pre_filter
            .take()
            .unwrap_or_else(|| self.current_location());
        if forward {
            if self.navigation.back.len() >= MAX_HISTORY {
                self.navigation.back.pop_front();
            }
            self.navigation.back.push_back(current);
        } else {
            if self.navigation.forward.len() >= MAX_HISTORY {
                self.navigation.forward.remove(0);
            }
            self.navigation.forward.push(current);
        }
        self.leave_page_error(target.page);
        self.prewarm = None;
        self.file_chooser_leave();
        self.startup.close();
        self.sandbox_leave();
        self.removal = None;
        self.developer_leave();
        self.remote_leave();
        self.phone_leave();
        self.dev_tools_launch.cancel(false);
        if target.page != Category::Backups {
            self.backup_setup_leave();
        }
        self.navigation.reset_scroll();
        self.navigation.cancel();
        self.controls.navigation();
        self.numeric.cancel();
        self.nav.dismiss_overlay();
        if !self.wallpaper.busy {
            self.image_purpose = super::ImagePurpose::Desktop;
        }
        self.system.layout_query = None;
        if target.page != Category::Users {
            self.users_leave();
        }
        if target.page != Category::PrivacySecurity {
            self.disk_unlock_leave();
        }
        self.page = target.page;
        self.navigation.expanded = Some(target.page);
        self.filter.clear();
        self.menu = None;
        self.highlighted = None;
        self.controls.focus_pending = None;
        let selected = target
            .section
            .filter(|route| {
                enzimos_shell::settings_catalog::find_section(route)
                    .is_some_and(|section| section.category == target.page && self.section_available(section))
            })
            .or_else(|| self.sections(target.page).first().map(|section| section.route));
        self.navigation.selected = selected;
        if target.scroll_y.is_finite() && target.scroll_y > 0.0 {
            self.restore_view = Some((selected, target.scroll_y));
            self.reveal_pending = true;
        } else {
            self.restore_view = None;
            self.reveal_pending = false;
        }
        let ai = if target.page == Category::Ai {
            self.local_ai_read()
        } else {
            Task::none()
        };
        Task::batch([
            self.read_controls(),
            self.read_wallpaper_gallery(),
            self.warm_wallpaper_preview(),
            self.read_system(true),
            self.read_users(),
            ai,
        ])
    }

    pub(super) fn take_restored_scroll(&mut self) -> Option<f32> {
        // Some sections are only visible after their data loads.
        let (route, offset) = self.restore_view.take()?;
        if let Some(route) = route {
            let section = enzimos_shell::settings_catalog::find_section(route)?;
            if section.category != self.page || !self.section_available(section) {
                return None;
            }
            self.navigation.selected = Some(route);
        }
        Some(offset)
    }
}
#[derive(Default)]
pub(super) struct Navigation {
    pub scroll: enzui_widgets::scroll_view::ScrollTranslation,
    pub scroll_generation: u64,
    pub expanded: Option<Category>,
    pub selected: Option<&'static str>,
    pending: Option<&'static str>,
    locating: bool,
    reanchoring: bool,
    search_jump: bool,
    pub epoch: u64,
    pub spy_revision: u64,
    motion: Option<ScrollMotion>,
    // Hold a jump target until scrolling moves away; short final sections cannot reach the
    // viewport top.
    held: Option<(&'static str, Option<f32>)>,
    pub(super) back: VecDeque<HistoryEntry>,
    pub(super) forward: Vec<HistoryEntry>,
    pub(super) pre_filter: Option<HistoryEntry>,
}
impl Navigation {
    pub(super) fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub(super) fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }
    pub(super) fn push_back(&mut self, entry: HistoryEntry) {
        if self.back.len() >= MAX_HISTORY {
            self.back.pop_front();
        }
        self.back.push_back(entry);
        self.forward.clear();
    }
    pub(super) fn reset_scroll(&mut self) {
        self.scroll = Default::default();
        self.scroll_generation = self.scroll_generation.wrapping_add(1);
    }
    /// Still resting where a jump left it: no scroll has moved away since.
    pub(super) fn resting(&self) -> bool {
        self.held.is_some()
    }
    pub(super) fn interrupt(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.pending = None;
        self.locating = false;
        self.reanchoring = false;
        self.search_jump = false;
        self.motion = None;
        self.held = None;
    }
    pub(super) fn observed(&mut self, route: &'static str, offset: f32) -> Option<&'static str> {
        match self.held {
            Some((held, None)) => {
                self.held = Some((held, Some(offset)));
                None
            }
            Some((_, Some(at))) if (offset - at).abs() <= 2.0 => None,
            _ => {
                self.held = None;
                Some(route)
            }
        }
    }
    pub(super) fn cancel(&mut self) {
        self.interrupt();
        self.spy_revision = self.spy_revision.wrapping_add(1);
    }
    fn request(&mut self, route: &'static str) {
        self.cancel();
        self.selected = Some(route);
        self.pending = Some(route);
    }
    pub(super) fn reanchor_text_size(&mut self) {
        if self.selected == Some("sizing/text_size") && !self.moving() {
            self.request("sizing/text_size");
            self.reanchoring = true;
        }
    }
    pub(super) fn request_search_section(&mut self, route: &'static str) {
        self.request(route);
        self.search_jump = true;
    }
    /// Lets a pending jump outlast resizes and focus changes.
    pub(super) fn keep_jump(&mut self) {
        self.search_jump = self.pending.is_some();
    }
    pub(super) fn interrupt_scroll(&mut self, reason: Interruption) {
        let relocate = self.search_jump
            && match reason {
                Interruption::User => false,
                Interruption::Resize => self.moving() || self.resting(),
                Interruption::Unfocused => self.moving(),
            };
        if relocate && let Some(route) = self.selected {
            self.request_search_section(route);
        } else {
            self.interrupt();
        }
    }
    pub(super) fn moving(&self) -> bool {
        self.pending.is_some() || self.locating || self.motion.is_some()
    }
    pub(super) fn located(&mut self, epoch: u64, position: Option<Position>, duration: Duration) {
        if epoch != self.epoch {
            return;
        }
        self.locating = false;
        let duration = if std::mem::take(&mut self.reanchoring) {
            Duration::ZERO
        } else {
            duration
        };
        self.motion = position.map(|position| ScrollMotion {
            position,
            began: Instant::now(),
            duration,
        });
    }
    fn sample(&mut self, at: Instant) -> Option<f32> {
        let motion = self.motion.as_ref()?;
        let (y, done) = motion.sample(at);
        if done {
            self.motion = None;
            self.held = self.selected.map(|route| (route, None));
        }
        Some(y)
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Position {
    from: f32,
    to: f32,
}
struct ScrollMotion {
    position: Position,
    began: Instant,
    duration: Duration,
}
impl ScrollMotion {
    fn sample(&self, at: Instant) -> (f32, bool) {
        let t = if self.duration.is_zero() {
            1.0
        } else {
            (at.saturating_duration_since(self.began).as_secs_f32() / self.duration.as_secs_f32())
                .clamp(0.0, 1.0)
        };
        let eased = 1.0 - (1.0 - t).powi(3);
        (
            self.position.from + (self.position.to - self.position.from) * eased,
            t == 1.0,
        )
    }
}
type Anchor = (&'static str, Id, Id, Option<f32>, Option<f32>);
struct ViewportSections {
    anchors: Vec<Anchor>,
    scroll: Option<(Rectangle, iced::Size, Vector)>,
    ambiguous: bool,
}
impl ViewportSections {
    fn new(sections: Vec<Section>) -> Self {
        Self {
            anchors: sections
                .into_iter()
                .map(|section| {
                    (
                        section.route,
                        format!("section-{}", section.route).into(),
                        format!("setting-{}", section.route).into(),
                        None,
                        None,
                    )
                })
                .collect(),
            scroll: None,
            ambiguous: false,
        }
    }
}
impl Operation<Option<(&'static str, f32)>> for ViewportSections {
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle, _: &Rectangle) {
        if !bounds.height.is_finite() || bounds.height <= 0.0 {
            return;
        }
        for (_, section, setting, anchor, fallback) in &mut self.anchors {
            let target = if id == Some(section) {
                anchor
            } else if id == Some(setting) {
                fallback
            } else {
                continue;
            };
            self.ambiguous |= target.replace(bounds.y).is_some();
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: iced::Size,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if id == Some(&Id::new("settings-scroll")) {
            self.ambiguous |= self
                .scroll
                .replace((bounds, content, translation))
                .is_some();
        }
    }
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<Option<(&'static str, f32)>>)) {
        visit(self);
    }
    fn finish(&self) -> Outcome<Option<(&'static str, f32)>> {
        let selected =
            self.scroll
                .filter(|_| !self.ambiguous)
                .and_then(|(view, content, translation)| {
                    let maximum = (content.height - view.height).max(0.0);
                    if ![view.height, view.y, maximum, translation.y]
                        .into_iter()
                        .all(f32::is_finite)
                    {
                        return None;
                    }
                    let available: Vec<_> = self
                        .anchors
                        .iter()
                        .filter_map(|(route, _, _, anchor, fallback)| {
                            anchor
                                .or(fallback.map(|y| y - 64.0))
                                .filter(|y| y.is_finite())
                                .map(|y| (*route, y - view.y))
                        })
                        .collect();
                    if available.is_empty() {
                        return None;
                    }
                    let offset = translation.y.clamp(0.0, maximum);
                    let focus = offset + view.height * 0.25;
                    if maximum > 0.0 && offset >= maximum - 2.0 {
                        return available.last().map(|(route, _)| (*route, offset));
                    }
                    let mut current = available[0].0;
                    for (route, position) in available {
                        if position > focus {
                            break;
                        }
                        current = route;
                    }
                    Some((current, offset))
                });
        Outcome::Some(selected)
    }
}

struct Locate {
    /// Move no further than needed to show the whole target.
    whole: bool,
    target: Id,
    section: Id,
    anchor: Option<Rectangle>,
    scroll: Option<(Rectangle, iced::Size, Vector)>,
    found: Option<Rectangle>,
    ambiguous: bool,
}
impl Locate {
    fn form() -> Self {
        Self {
            whole: true,
            target: FORM.into(),
            ..Self::new(FORM)
        }
    }
    fn new(route: &str) -> Self {
        Self {
            whole: false,
            target: format!("setting-{route}").into(),
            section: format!("section-{route}").into(),
            anchor: None,
            scroll: None,
            found: None,
            ambiguous: false,
        }
    }
}
impl Operation<Option<Position>> for Locate {
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle, _: &Rectangle) {
        if id == Some(&self.section) {
            self.ambiguous |= self.anchor.is_some();
            self.anchor = Some(bounds);
        } else if id == Some(&self.target) {
            self.ambiguous |= self.found.is_some();
            self.found = Some(bounds);
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: iced::Size,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if id == Some(&Id::new("settings-scroll")) {
            self.ambiguous |= self.scroll.is_some();
            self.scroll = Some((bounds, content, translation));
        }
    }
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation<Option<Position>>)) {
        f(self);
    }
    fn finish(&self) -> Outcome<Option<Position>> {
        let position = self
            .scroll
            .zip(self.anchor.or(self.found))
            .filter(|_| !self.ambiguous)
            .and_then(|((view, content, translation), target)| {
                let maximum = (content.height - view.height).max(0.0);
                let top = target.y - view.y - 16.0;
                let bottom = top + target.height + 32.0 - view.height;
                let to = if self.whole {
                    translation.y.max(bottom).min(top)
                } else {
                    top
                }
                .clamp(0.0, maximum);
                [to, translation.y, maximum]
                    .into_iter()
                    .all(f32::is_finite)
                    .then_some(Position {
                        from: translation.y.clamp(0.0, maximum),
                        to,
                    })
            });
        Outcome::Some(position)
    }
}
fn manual_scroll_interrupt(event: &iced::Event) -> bool {
    match event {
        iced::Event::Mouse(iced::mouse::Event::WheelScrolled { .. })
        | iced::Event::Touch(iced::touch::Event::FingerMoved { .. })
        | iced::Event::Window(window::Event::Resized(_) | window::Event::Unfocused) => true,
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(key),
            ..
        }) => matches!(
            key,
            iced::keyboard::key::Named::ArrowUp
                | iced::keyboard::key::Named::ArrowDown
                | iced::keyboard::key::Named::PageUp
                | iced::keyboard::key::Named::PageDown
                | iced::keyboard::key::Named::Home
                | iced::keyboard::key::Named::End
        ),
        _ => false,
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) enum Interruption {
    User,
    Resize,
    Unfocused,
}

pub(super) fn interrupt_subscription() -> Subscription<Message> {
    iced::event::listen_with(|event, _, _| {
        let reason = match &event {
            iced::Event::Window(window::Event::Resized(_)) => Interruption::Resize,
            iced::Event::Window(window::Event::Unfocused) => Interruption::Unfocused,
            _ => Interruption::User,
        };
        manual_scroll_interrupt(&event).then_some(Message::InterruptScroll(reason))
    })
}

struct SearchFocusOrder {
    direction: enzui_core::focus::Traversal,
    first_result: Id,
    search: Option<usize>,
    result: Option<usize>,
    focused: Option<usize>,
    total: usize,
}

impl Operation for SearchFocusOrder {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if id.is_some_and(|id| *id == Id::from(super::SEARCH_FIELD)) {
            self.search = Some(self.total);
        }
        if id == Some(&self.first_result) {
            self.result = Some(self.total);
        }
        if state.is_focused() {
            self.focused = Some(self.total);
        }
        self.total += 1;
    }

    fn finish(&self) -> Outcome<()> {
        use enzui_core::focus::{Traversal, traversal_operation, wrap_target};

        let (Some(search), Some(result)) = (self.search, self.result) else {
            return Outcome::Chain(traversal_operation(self.direction));
        };
        let mut order: Vec<_> = (0..self.total).collect();
        order.remove(search);
        order.insert(result - usize::from(search < result), search);
        let current = self
            .focused
            .and_then(|focused| order.iter().position(|&index| index == focused));
        let Some(target) = wrap_target(current, order.len(), self.direction == Traversal::Next)
        else {
            return Outcome::None;
        };
        Outcome::Chain(Box::new(FocusAt {
            target: order[target],
            index: 0,
            reveal: true,
        }))
    }
}

/// Finds the open form's first text field, or its first control without one.
#[derive(Default)]
struct FormFocus {
    entering: bool,
    inside: bool,
    total: usize,
    control: Option<usize>,
    text: Option<usize>,
}

impl Operation for FormFocus {
    fn container(&mut self, id: Option<&Id>, _: Rectangle, _: &Rectangle) {
        self.entering = id == Some(&Id::new(FIELDS));
    }
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        let outside = self.inside;
        self.inside |= std::mem::take(&mut self.entering);
        visit(self);
        self.inside = outside;
    }
    fn text_input(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: &mut dyn iced::advanced::widget::operation::TextInput,
    ) {
        // A text input reports itself here just before it does as focusable.
        if self.inside {
            self.text.get_or_insert(self.total);
        }
    }
    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, _: &mut dyn Focusable) {
        if self.inside {
            self.control.get_or_insert(self.total);
        }
        self.total += 1;
    }
    fn finish(&self) -> Outcome<()> {
        self.text.or(self.control).map_or(Outcome::None, |target| {
            Outcome::Chain(Box::new(FocusAt {
                target,
                index: 0,
                reveal: false,
            }))
        })
    }
}

struct FocusUnless {
    target: Id,
    focused: bool,
}

impl Operation for FocusUnless {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }
    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.focused |= state.is_focused();
    }
    fn finish(&self) -> Outcome<()> {
        if self.focused {
            Outcome::None
        } else {
            Outcome::Chain(Box::new(
                iced::advanced::widget::operation::focusable::focus(self.target.clone()),
            ))
        }
    }
}

struct FocusAt {
    target: usize,
    index: usize,
    reveal: bool,
}

impl Operation for FocusAt {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if self.index == self.target {
            if !state.is_focused() {
                state.focus();
            }
        } else if state.is_focused() {
            state.unfocus();
        }
        self.index += 1;
    }

    fn finish(&self) -> Outcome<()> {
        if self.reveal {
            Outcome::Chain(enzui_core::focus::reveal_focused_all())
        } else {
            Outcome::None
        }
    }
}

fn state_file(name: &str) -> Option<std::path::PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/state"))
        })?;
    Some(state.join("enzimos").join(name))
}

fn last_view_path() -> Option<std::path::PathBuf> {
    state_file("settings-last-view")
}

fn window_size_path() -> Option<std::path::PathBuf> {
    state_file("settings-window-size")
}

/// Parses the section route and page scroll offset saved when Settings last closed.
pub(super) fn parse_last_view(text: &str) -> Option<(&'static str, f32)> {
    let mut lines = text.lines();
    let route = lines.next()?;
    let offset = lines.next()?.parse::<f32>().ok()?;
    let section = enzimos_shell::settings_catalog::find_section(route)?;
    (offset.is_finite() && offset >= 0.0).then_some((section.route, offset))
}

pub(super) fn read_last_view() -> Option<(&'static str, f32)> {
    if cfg!(test) {
        return None;
    }
    let text = std::fs::read_to_string(last_view_path()?).ok()?;
    parse_last_view(&text)
}

pub(super) fn save_last_view(route: &str, offset: f32) {
    let Some(path) = last_view_path() else {
        return;
    };
    let Some(folder) = path.parent() else {
        return;
    };
    let offset = if offset.is_finite() {
        offset.max(0.0)
    } else {
        0.0
    };
    let staged = path.with_extension("tmp");
    let saved = std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&staged, format!("{route}\n{offset}\n")))
        .and_then(|()| std::fs::rename(&staged, &path));
    if let Err(error) = saved {
        eprintln!("enzimos-settings: could not remember the open page: {error}");
    }
}

/// Parses the normal window size saved when Settings last closed.
pub(super) fn parse_window_size(text: &str) -> Option<iced::Size> {
    let mut lines = text.lines();
    let width = lines
        .next()?
        .parse::<u16>()
        .ok()
        .filter(|value| (240..=16384).contains(value))?;
    let height = lines
        .next()?
        .parse::<u16>()
        .ok()
        .filter(|value| (240..=16384).contains(value))?;
    Some(iced::Size::new(f32::from(width), f32::from(height)))
}

pub(super) fn read_window_size() -> Option<iced::Size> {
    if cfg!(test) {
        return None;
    }
    let text = std::fs::read_to_string(window_size_path()?).ok()?;
    parse_window_size(&text)
}

pub(super) fn save_window_size(size: iced::Size) {
    if cfg!(test) || !size.width.is_finite() || !size.height.is_finite() {
        return;
    }
    let width = size.width.round();
    let height = size.height.round();
    if !(240.0..=16384.0).contains(&width) || !(240.0..=16384.0).contains(&height) {
        return;
    }
    let Some(path) = window_size_path() else {
        return;
    };
    let Some(folder) = path.parent() else {
        return;
    };
    let staged = path.with_extension("tmp");
    let saved = std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&staged, format!("{}\n{}\n", width as u16, height as u16)))
        .and_then(|()| std::fs::rename(&staged, &path));
    if let Err(error) = saved {
        eprintln!("enzimos-settings: could not remember the window size: {error}");
    }
}

#[cfg(test)]
fn operate_rendered(app: &SettingsApp, operation: &mut dyn Operation) {
    let mut renderer = iced::futures::executor::block_on(
        <iced::Renderer as iced::advanced::renderer::Headless>::new(
            iced::advanced::renderer::Settings::default(),
            Some("tiny-skia"),
        ),
    )
    .expect("a headless renderer");
    iced_runtime::user_interface::UserInterface::build(
        app.view(),
        iced::Size::new(1024.0, 768.0),
        iced_runtime::user_interface::Cache::default(),
        &mut renderer,
    )
    .operate(&renderer, operation);
}

#[cfg(test)]
pub(super) fn locate_rendered(app: &SettingsApp, route: &str) -> Option<Position> {
    struct Forward(Locate);
    impl Operation for Forward {
        fn container(&mut self, id: Option<&Id>, bounds: Rectangle, viewport: &Rectangle) {
            self.0.container(id, bounds, viewport);
        }
        fn scrollable(
            &mut self,
            id: Option<&Id>,
            bounds: Rectangle,
            content: iced::Size,
            translation: Vector,
            state: &mut dyn Scrollable,
        ) {
            self.0.scrollable(id, bounds, content, translation, state);
        }
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
    }
    let mut locate = Forward(Locate::new(route));
    operate_rendered(app, &mut locate);
    match locate.0.finish() {
        Outcome::Some(position) => position,
        _ => None,
    }
}

#[cfg(test)]
mod reflow_tests {
    use super::*;

    #[test]
    fn text_reflow_relocates_only_the_active_section_and_respects_scroll_input() {
        let mut nav = Navigation {
            selected: Some("wallpaper/source"),
            ..Default::default()
        };
        nav.reanchor_text_size();
        assert!(!nav.moving());
        nav.selected = Some("sizing/text_size");
        nav.reanchor_text_size();
        assert_eq!(nav.pending.take(), nav.selected);
        let epoch = nav.epoch;
        let position = Some(Position {
            from: 50.,
            to: 150.,
        });
        nav.located(epoch, position, Duration::from_secs(1));
        assert_eq!(nav.sample(Instant::now()), Some(150.));
        nav.reanchor_text_size();
        let epoch = nav.epoch;
        nav.interrupt_scroll(Interruption::User);
        nav.located(epoch, position, Duration::ZERO);
        assert!(!nav.moving());
    }
}
