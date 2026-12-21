//! Copied content shown in the bar lives in a window of its own, which the compositor leaves out
//! of every screen capture (screencopy, image copy, portal screencasts and screenshots, remote
//! desktop). The bar only reserves the room; this window draws the preview over it.

use super::{Message, Shell, window_settings};
use enzimos_shell::plugins::view;
use iced::{Element, Length, Rectangle, Subscription, Task, widget::container, window};

pub(crate) const CLASS: &str = "dev.enzim.ClipboardPreview";

#[derive(Debug, Default)]
pub(crate) struct State {
    window: Option<window::Id>,
    /// The bar element whose preview it draws, and that preview's room on the primary bar.
    slot: Option<(String, Rectangle)>,
    /// Where the window was placed last, in bar coordinates.
    placed: Option<Rectangle>,
    preparing: bool,
    /// A placement the compositor refused, kept until the room changes so it is not retried
    /// on every update.
    refused: Option<Rectangle>,
    /// Whether a fullscreen window hides the desktop's chrome.
    fullscreen: bool,
}

/// Room around the preview inside its window. Captures blank the window as a box with the
/// window's rounded corners, so the preview stays clear of those corners.
const MARGIN: f32 = 4.0;

/// Whole logical pixels covering `rect` and its margin, so the window covers every pixel of the
/// room.
fn covering(rect: Rectangle) -> Rectangle {
    let x = (rect.x - MARGIN).floor();
    let y = (rect.y - MARGIN).floor();
    Rectangle {
        x,
        y,
        width: (rect.x + rect.width + MARGIN).ceil() - x,
        height: (rect.y + rect.height + MARGIN).ceil() - y,
    }
}

fn preview_window_settings(room: Rectangle) -> window::Settings {
    // Keep the toplevel resizable so Wayland does not lock xdg_toplevel min/max size to the
    // first preview's width when a longer entry arrives later; the compositor rule prevents
    // interactive focus and resizing.
    let mut settings = window_settings(CLASS, room.width, room.height);
    settings.resizable = true;
    settings
}

impl Shell {
    pub(crate) fn owns_private_preview(&self, id: window::Id) -> bool {
        self.private_preview.window == Some(id)
    }

    pub(crate) fn private_preview_active(&self) -> bool {
        self.private_preview.window.is_some() || self.private_preview.preparing
    }

    /// The room on the primary bar the window should cover now.
    fn private_preview_wanted(&self) -> Option<Rectangle> {
        let state = &self.private_preview;
        let (owner, room) = state.slot.as_ref()?;
        should_show_private_preview(
            self.chrome_shown(),
            state.fullscreen,
            self.capture_active(),
            self.plugin_bar_preview(owner).is_some(),
        )
        .then(|| covering(*room))
        .filter(|room| room.width >= 1.0 && room.height >= 1.0)
    }

    pub(crate) fn private_preview_slot(&mut self, owner: String, room: Rectangle) -> Task<Message> {
        if self
            .private_preview
            .refused
            .is_some_and(|refused| refused != covering(room))
        {
            self.private_preview.refused = None;
        }
        self.private_preview.slot = Some((owner, room));
        Task::none()
    }

    /// Opens, moves or closes the window to match the bar.
    pub(crate) fn private_preview_sync(&mut self) -> Task<Message> {
        let wanted = self.private_preview_wanted();
        let state = &mut self.private_preview;
        match (wanted, state.window) {
            (Some(room), None) if !state.preparing && state.refused != Some(room) => {
                state.preparing = true;
                let compositor = self.compositor.clone();
                Task::perform(
                    async move {
                        compositor
                            .prepare_private_preview(room)
                            .await
                            .map(|()| room)
                    },
                    Message::PrivatePreviewPrepared,
                )
            }
            (Some(room), Some(id)) if state.placed != Some(room) => {
                state.placed = Some(room);
                let compositor = self.compositor.clone();
                // The compositor keeps a resize within the window's own size limits, so those
                // are lifted before it moves and resizes the window over the new room.
                window::set_min_size(id, None)
                    .chain(window::set_max_size(id, None))
                    .chain(window::resize(id, room.size()))
                    .chain(
                        Task::future(async move { compositor.move_private_preview(room).await })
                            .discard(),
                    )
            }
            (None, Some(id)) => {
                state.window = None;
                state.placed = None;
                window::close(id)
            }
            _ => Task::none(),
        }
    }

    pub(crate) fn private_preview_prepared(
        &mut self,
        result: Result<Rectangle, String>,
    ) -> Task<Message> {
        self.private_preview.preparing = false;
        let room = match result {
            Ok(room) => room,
            Err(error) => {
                eprintln!("enzimos-shell: clipboard preview placement: {error}");
                self.private_preview.refused = self.private_preview_wanted();
                return Task::none();
            }
        };
        if self.private_preview.window.is_some() || self.private_preview_wanted().is_none() {
            return Task::none();
        }
        let (id, open) = window::open(preview_window_settings(room));
        self.private_preview.window = Some(id);
        self.private_preview.placed = Some(room);
        open.map(Message::Opened)
    }

    pub(crate) fn private_preview_fullscreen(&mut self, fullscreen: bool) -> Task<Message> {
        self.private_preview.fullscreen = fullscreen;
        Task::none()
    }

    pub(crate) fn private_preview_compositor_reloaded(&mut self) {
        self.private_preview.placed = None;
    }

    pub(crate) fn private_preview_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        if !self.owns_private_preview(id) {
            return None;
        }
        let Some((owner, room)) = self.private_preview.slot.as_ref() else {
            return Some(iced::widget::space().into());
        };
        let preview = self.plugin_bar_preview(owner);
        // The window starts on a whole pixel; the preview keeps the bar's sub-pixel offset.
        let covered = covering(*room);
        Some(match preview {
            Some((text, visual, budget)) => {
                container(view::bar_preview(text, visual, budget, self.metrics, true))
                    .padding(iced::Padding {
                        top: room.y - covered.y,
                        left: room.x - covered.x,
                        ..iced::Padding::ZERO
                    })
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            }
            None => iced::widget::space().into(),
        })
    }

    /// Compositor window events while the bar shows a preview, to follow fullscreen windows,
    /// which hide the desktop's chrome, and pointer presses that can raise the bar over it.
    pub(crate) fn private_preview_subscription(&self) -> Subscription<Message> {
        if self.private_preview.slot.is_none() {
            return Subscription::none();
        }
        let events = iced::Subscription::run_with(self.compositor.event_socket(), |socket| {
            enzimos_shell::workspaces::dock_events(socket.clone())
        })
        .map(|()| Message::PrivatePreviewCheckFullscreen);
        if self.private_preview.window.is_none() {
            return events;
        }
        let presses = iced::event::listen_raw(|event, _, id| match event {
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => {
                Some(Message::PrivatePreviewPressed(id))
            }
            _ => None,
        });
        Subscription::batch([events, presses])
    }

    /// A pointer press raises the floating bar after the focus change that the compositor
    /// configuration re-raises the preview on, and a press on an already focused bar changes no
    /// focus at all, so the preview is raised again once the bar has the press.
    pub(crate) fn private_preview_pressed(&self, id: window::Id) -> Task<Message> {
        if !raise_after_press(self.private_preview.window, self.panel, id) {
            return Task::none();
        }
        let compositor = self.compositor.clone();
        Task::future(async move { compositor.raise_private_preview().await }).discard()
    }

    pub(crate) fn private_preview_check_fullscreen(&self) -> Task<Message> {
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.desktop_fullscreen().await },
            Message::PrivatePreviewFullscreen,
        )
    }
}

/// Whether a pointer press in `pressed` may have raised the bar over an open preview window.
fn raise_after_press(preview: Option<window::Id>, bar: window::Id, pressed: window::Id) -> bool {
    preview.is_some() && pressed == bar
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_on_the_bar_raises_the_open_preview_again() {
        let bar = window::Id::unique();
        let preview = window::Id::unique();
        let other = window::Id::unique();
        assert!(raise_after_press(Some(preview), bar, bar));
        assert!(!raise_after_press(Some(preview), bar, other));
        assert!(!raise_after_press(Some(preview), bar, preview));
        assert!(!raise_after_press(None, bar, bar));
    }

    #[test]
    fn preview_window_starts_resizable_so_longer_entries_can_grow() {
        let room = Rectangle {
            x: 1329.0,
            y: 3.0,
            width: 123.0,
            height: 26.0,
        };
        let settings = preview_window_settings(room);
        assert!(settings.resizable);
        assert_eq!(settings.size, room.size());
    }
}


fn should_show_private_preview(
    chrome_shown: bool,
    fullscreen: bool,
    capture_active: bool,
    has_preview: bool,
) -> bool {
    chrome_shown && !fullscreen && !capture_active && has_preview
}

#[cfg(test)]
mod private_preview_tests {
    use super::should_show_private_preview;

    #[test]
    fn private_preview_hides_while_capture_overlay_is_active() {
        assert!(should_show_private_preview(true, false, false, true));
        assert!(!should_show_private_preview(true, false, true, true));
        assert!(!should_show_private_preview(false, false, false, true));
        assert!(!should_show_private_preview(true, true, false, true));
        assert!(!should_show_private_preview(true, false, false, false));
    }
}
