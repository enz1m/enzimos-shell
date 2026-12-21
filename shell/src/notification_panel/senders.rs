//! Who wrote, beside the bell, until the message has been seen.

use super::{model::Message, state::message};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::{bar_layout::Section, notifications::model::Notification, tr};
use enzui_widgets::{clickable::enz_clickable, text::enz_text};
use iced::{Alignment, Element, widget::row};
use std::{collections::BTreeSet, time::Instant};

const SENDERS: usize = 4;
/// How many fit on a bar narrower than [`NARROW`].
const NARROW_SENDERS: usize = 2;
const NARROW: f32 = 1100.0;

impl Shell {
    /// The newest unseen message of each sender. A picture tells people apart
    /// who write through the same app. A message that is popped up is not
    /// waiting yet, and quiet mode keeps the bar calm.
    fn unseen_senders(&self) -> Vec<&Notification> {
        let Some(snapshot) = &self.notification.snapshot else {
            return Vec::new();
        };
        let now = Instant::now();
        let images = self.desired_settings.notifications.images;
        let mut seen = BTreeSet::new();
        snapshot
            .active
            .iter()
            .map(AsRef::as_ref)
            .filter(|entry: &&Notification| {
                entry.unread
                    && !entry.is_ringing()
                    && !entry.toast.visible(now)
                    && snapshot
                        .policy
                        .toast(&entry.origin.principal, entry.draft.urgency)
            })
            .filter(|entry| {
                let person = entry
                    .draft
                    .image
                    .as_ref()
                    .filter(|image| images && !image.preview())
                    .map(|_| entry.draft.summary.as_str());
                seen.insert((entry.origin.group(), person))
            })
            .collect()
    }

    pub(super) fn with_senders<'a>(
        &'a self,
        bell: Element<'a, ShellMessage>,
    ) -> Element<'a, ShellMessage> {
        if !self.desired_settings.notifications.bar_senders {
            return bell;
        }
        let senders = self.unseen_senders();
        if senders.is_empty() {
            return bell;
        }
        let room = if self.bar_size.width < NARROW {
            NARROW_SENDERS
        } else {
            SENDERS
        };
        let size = f32::from(self.metrics.icon) + 4.0;
        let place = |content, press| {
            enzimos_shell::bar_item::trigger(enz_clickable(content, press), self.metrics)
                .padding([0.0, 5.0])
                .align_y(Alignment::Center)
        };
        let mut waiting: Vec<Element<'a, ShellMessage>> = senders
            .iter()
            .take(room)
            .map(|entry| {
                let name = Self::entry_name(entry);
                place(
                    self.row_picture(
                        &name,
                        entry.draft.image.as_ref(),
                        entry.origin.app_icon.as_deref(),
                        &entry.origin.icon,
                        size,
                        false,
                    ),
                    message(Message::OpenAt(entry.key)),
                )
                .aria_label(tr!("shell-notifications-sender", "name" => name))
                .id(format!("bar-sender:{}", entry.key.id).into())
                .into_element()
            })
            .collect();
        let more = senders.len().saturating_sub(room);
        if more > 0 {
            waiting.push(
                place(
                    enz_text(format!("+{more}"))
                        .size_px(f32::from(self.metrics.text))
                        .color(self.tokens().palette.text_muted)
                        .into_element(),
                    message(Message::Toggle),
                )
                .aria_label(tr!("shell-notifications-senders-more", "count" => more))
                .id("bar-senders-more".into())
                .into_element(),
            );
        }
        // The bell keeps its place; newcomers appear on its far side.
        let leading = self
            .desired_settings
            .layout
            .items(Section::Start)
            .iter()
            .any(|item| item.enabled() && item.id() == "builtin.notifications");
        if leading {
            waiting.insert(0, bell);
        } else {
            waiting.push(bell);
        }
        row(waiting).align_y(Alignment::Center).into()
    }
}
