use super::model::Message;
use crate::Message as ShellMessage;
use enzimos_shell::i18n::tr;
use enzimos_shell::search::Category;
use iced::Task;

pub(super) const FIELD_SIZE: enzui_widgets::suggestion_list::SuggestionSize =
    enzui_widgets::suggestion_list::SuggestionSize::Lg;
pub(super) const CARD_OUTER_PADDING: f32 = 8.0;
pub(super) const CARD_PADDING: iced::Padding = iced::Padding {
    top: 8.0,
    right: 8.0,
    bottom: 4.0,
    left: 8.0,
};

pub(crate) fn message(value: Message) -> ShellMessage {
    ShellMessage::QuickSearch(value)
}
pub(super) fn perform<T: Send + 'static>(
    future: impl std::future::Future<Output = T> + Send + 'static,
    map: impl Fn(T) -> Message + Send + 'static,
) -> Task<ShellMessage> {
    Task::perform(future, move |value| message(map(value)))
}
pub(super) fn clipboard_connection(epoch: u64) -> Task<ShellMessage> {
    perform(
        async move {
            tokio::task::spawn_blocking(enzimos_shell::clipboard::session::Target::from_environment)
                .await
                .map_err(|_| tr("shell-clipboard-scope-check-stopped").to_owned())
                .and_then(|value| value)
        },
        move |value| Message::ClipboardTarget(epoch, value),
    )
}

pub(crate) fn source_chord(
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
) -> Option<Option<Category>> {
    if !modifiers.control() || modifiers.alt() || modifiers.logo() || modifiers.shift() {
        return None;
    }
    let iced::keyboard::Key::Character(value) = key else {
        return None;
    };
    if value.len() != 1 {
        return None;
    }
    let digit = value.as_bytes()[0];
    (b'0'..=b'8')
        .contains(&digit)
        .then(|| (digit != b'0').then(|| Category::ALL[usize::from(digit - b'1')]))
}

/// The keys that take what is typed elsewhere: to the Assistant or the web.
pub(super) fn elsewhere_chord(
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
) -> Option<Message> {
    use iced::keyboard::{Key, Modifiers, key::Named};
    if *key != Key::Named(Named::Enter) {
        None
    } else if modifiers == Modifiers::CTRL {
        Some(Message::Ask)
    } else if modifiers == Modifiers::SHIFT {
        Some(Message::Web)
    } else {
        None
    }
}

pub(super) fn focus_if_unfocused<T: Send + 'static>(
    target: iced::advanced::widget::Id,
) -> impl iced::advanced::widget::Operation<T> {
    use iced::advanced::widget::{
        Id, Operation,
        operation::{Focusable, Outcome, focusable},
    };
    struct FocusIfUnfocused {
        target: Id,
        focused: Option<bool>,
    }
    impl<T: Send + 'static> Operation<T> for FocusIfUnfocused {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: iced::Rectangle, state: &mut dyn Focusable) {
            if id == Some(&self.target) {
                self.focused = Some(self.focused.unwrap_or(false) || state.is_focused());
            }
        }
        fn finish(&self) -> Outcome<T> {
            if self.focused == Some(false) {
                Outcome::Chain(Box::new(focusable::focus(self.target.clone())))
            } else {
                Outcome::None
            }
        }
    }
    FocusIfUnfocused {
        target,
        focused: None,
    }
}
