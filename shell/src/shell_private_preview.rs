//! Copied content shown in the bar lives in a window of its own, which the compositor leaves out
//! of every screen capture (screencopy, image copy, portal screencasts and screenshots, remote
//! desktop). The bar only reserves the room; this window draws the preview over it.

use super::{Message, Shell, resize_chrome, window_settings};
use enzui_shell::plugins::view;
use iced::{Element, Length, Rectangle, Subscription, Task, widget::container, window};

pub(crate) const CLASS: &str = "dev.enzui.ClipboardPreview";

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

impl Shell {
    pub(crate) fn owns_private_preview(&self, id: window::Id) -> bool {
        self.private_preview.window == Some(id)
    }

    /// The room on the primary bar the window should cover now.
    fn private_preview_wanted(&self) -> Option<Rectangle> {
        let state = &self.private_preview;
        let (owner, room) = state.slot.as_ref()?;
        (self.chrome_shown() && !state.fullscreen && self.plugin_bar_preview(owner).is_some())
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
                Task::batch([
                    resize_chrome(id, room.size()),
                    Task::future(async move { compositor.move_private_preview(room).await })
                        .discard(),
                ])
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
                eprintln!("enzui-shell: clipboard preview placement: {error}");
                self.private_preview.refused = self.private_preview_wanted();
                return Task::none();
            }
        };
        if self.private_preview.window.is_some() || self.private_preview_wanted().is_none() {
            return Task::none();
        }
        let (id, open) = window::open(window_settings(CLASS, room.width, room.height));
        self.private_preview.window = Some(id);
        self.private_preview.placed = Some(room);
        open.map(Message::Opened)
    }

    pub(crate) fn private_preview_fullscreen(&mut self, fullscreen: bool) -> Task<Message> {
        self.private_preview.fullscreen = fullscreen;
        Task::none()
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
    /// which hide the desktop's chrome.
    pub(crate) fn private_preview_subscription(&self) -> Subscription<Message> {
        if self.private_preview.slot.is_none() {
            return Subscription::none();
        }
        iced::Subscription::run_with(self.compositor.event_socket(), |socket| {
            enzui_shell::workspaces::dock_events(socket.clone())
        })
        .map(|()| Message::PrivatePreviewCheckFullscreen)
    }

    pub(crate) fn private_preview_check_fullscreen(&self) -> Task<Message> {
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.desktop_fullscreen().await },
            Message::PrivatePreviewFullscreen,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::covering;
    use iced::Rectangle;

    #[test]
    fn the_window_covers_every_pixel_of_the_room_and_its_margin() {
        let room = covering(Rectangle {
            x: 10.4,
            y: 7.5,
            width: 100.2,
            height: 19.0,
        });
        assert_eq!(
            room,
            Rectangle {
                x: 6.0,
                y: 3.0,
                width: 109.0,
                height: 28.0
            }
        );
    }
}
