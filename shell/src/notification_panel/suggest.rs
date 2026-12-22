//! Short answers offered under the reply box. They only fill in the text.

use super::{
    model::Message,
    rows::{BUTTON, BUTTON_GAP},
    state::{key_id, message},
};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::{
    i18n::tr,
    local_ai,
    notifications::{
        card,
        model::{Key, Notification},
    },
    writing_tools::{self, Preferences},
};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    text::enz_text,
};
use iced::{
    Alignment, Element, Task,
    widget::{column, container, row},
};

#[derive(Default)]
pub(super) enum Suggested {
    #[default]
    None,
    Asking,
    Ready(Vec<String>),
}

impl Shell {
    /// Asks the model on this device, which writing help must allow.
    pub(super) fn suggest_replies(&mut self, key: Key) -> Task<ShellMessage> {
        let installed = local_ai::Service::Gateway
            .socket()
            .is_some_and(|socket| socket.exists());
        if !installed || !local_ai::enabled() || !Preferences::load().enabled {
            return Task::none();
        }
        let Some(entry) = self.notification.current(key) else {
            return Task::none();
        };
        let (from, body) = (entry.draft.summary.clone(), entry.draft.body.clone());
        if body.trim().is_empty() {
            return Task::none();
        }
        if let Some(reply) = self.notification.reply.as_mut() {
            reply.suggested = Suggested::Asking;
        }
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || writing_tools::replies(&from, &body))
                    .await
                    .unwrap_or_default()
            },
            move |replies| message(Message::Suggested(key, replies)),
        )
    }

    pub(super) fn replies_suggested(
        &mut self,
        key: Key,
        replies: Vec<String>,
    ) -> Task<ShellMessage> {
        let Some(reply) = self
            .notification
            .reply
            .as_mut()
            .filter(|reply| reply.key == key)
        else {
            return Task::none();
        };
        reply.suggested = if replies.is_empty() {
            Suggested::None
        } else {
            Suggested::Ready(replies)
        };
        if self.notification.bell {
            self.refresh_popup()
        } else {
            Task::none()
        }
    }

    fn suggestion_buttons(
        &self,
        entry: &Notification,
        width: f32,
    ) -> Vec<Vec<Element<'_, ShellMessage>>> {
        let Some(reply) = &self.notification.reply else {
            return Vec::new();
        };
        let Suggested::Ready(replies) = &reply.suggested else {
            return Vec::new();
        };
        let key = entry.key;
        // Words of the user's own are never replaced.
        let free = reply.text.is_empty() || replies.contains(&reply.text);
        let enabled = free && !self.notification.action_pending(&key);
        card::action_rows(
            self.desired_settings.notifications.style,
            width,
            replies.iter().enumerate().map(|(index, words)| {
                (
                    words.as_str(),
                    enz_button(words.clone(), message(Message::Suggest(key, words.clone())))
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id(format!("{}:suggested:{index}", key_id(key)).into())
                        .enabled(enabled)
                        .into_element(),
                )
            }),
        )
    }

    /// The height under the reply box, without the gap above it.
    pub(super) fn suggestions_height(&self, entry: &Notification, width: f32) -> f32 {
        match self.notification.reply.as_ref().map(|r| &r.suggested) {
            Some(Suggested::Asking) => BUTTON,
            Some(Suggested::Ready(_)) => {
                let rows = self.suggestion_buttons(entry, width).len();
                rows as f32 * BUTTON + rows.saturating_sub(1) as f32 * BUTTON_GAP
            }
            _ => 0.0,
        }
    }

    pub(super) fn suggestions(
        &self,
        entry: &Notification,
        width: f32,
        muted: iced::Color,
    ) -> Option<Element<'_, ShellMessage>> {
        match self.notification.reply.as_ref().map(|r| &r.suggested)? {
            Suggested::None => None,
            Suggested::Asking => Some(
                container(
                    enz_text(tr("shell-notifications-suggesting"))
                        .size_px(self.notification_text() - 1.0)
                        .color(muted)
                        .into_element(),
                )
                .height(BUTTON)
                .align_y(Alignment::Center)
                .into(),
            ),
            Suggested::Ready(_) => Some(
                column(
                    self.suggestion_buttons(entry, width)
                        .into_iter()
                        .map(|buttons| row(buttons).spacing(BUTTON_GAP).height(BUTTON).into()),
                )
                .spacing(BUTTON_GAP)
                .into(),
            ),
        }
    }
}
