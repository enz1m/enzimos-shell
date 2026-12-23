//! The one question asked before Settings forgets or removes something.
use super::{Message as Parent, SettingsApp};
use enzimos_shell::{i18n::tr, tr};
use enzui_core::{
    confirm::{ConfirmDecision, ConfirmState},
    identity::derive_id,
};
use enzui_widgets::confirm_dialog::{ConfirmDialogEvent, EnzConfirmDialog, enz_confirm_dialog};
use iced::{Task, advanced::widget::Id};

const DIALOG: &str = "settings-removal";

#[derive(Clone, Debug)]
pub(super) struct Removal {
    question: String,
    loss: String,
    action: &'static str,
    destructive: bool,
    opener: Id,
    then: Box<Parent>,
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Ask(Removal),
    Dialog(ConfirmDialogEvent),
}

pub(super) struct State {
    removal: Removal,
    confirm: ConfirmState,
}

/// Asks "Forget “name”?" and sends `then` if the answer is yes.
pub(super) fn forget(
    name: &str,
    loss: &'static str,
    opener: impl Into<Id>,
    then: Parent,
) -> Parent {
    ask(
        tr!("shell-forget-question", "arg0" => name.to_owned()),
        loss,
        tr("shell-forget"),
        opener,
        then,
    )
}

/// Asks "Remove “name”?" and sends `then` if the answer is yes.
pub(super) fn remove(
    name: &str,
    loss: &'static str,
    opener: impl Into<Id>,
    then: Parent,
) -> Parent {
    ask(
        tr!("shell-remove-question", "arg0" => name.to_owned()),
        loss,
        tr("shell-remove"),
        opener,
        then,
    )
}

pub(super) fn ask(
    question: String,
    loss: impl Into<String>,
    action: &'static str,
    opener: impl Into<Id>,
    then: Parent,
) -> Parent {
    question_of(true, question, loss, action, opener, then)
}

/// Asks about a change that erases nothing. Cancel has the focus here too.
pub(super) fn ask_change(
    question: String,
    effect: impl Into<String>,
    action: &'static str,
    opener: impl Into<Id>,
    then: Parent,
) -> Parent {
    question_of(false, question, effect, action, opener, then)
}

fn question_of(
    destructive: bool,
    question: String,
    loss: impl Into<String>,
    action: &'static str,
    opener: impl Into<Id>,
    then: Parent,
) -> Parent {
    Parent::Removal(Message::Ask(Removal {
        question,
        loss: loss.into(),
        action,
        destructive,
        opener: opener.into(),
        then: Box::new(then),
    }))
}

impl SettingsApp {
    pub(super) fn removal_message(&mut self, message: Message) -> Task<Parent> {
        match message {
            Message::Ask(removal) => {
                if self.closing {
                    return Task::none();
                }
                self.menu = None;
                self.removal = Some(State {
                    removal,
                    confirm: ConfirmState::new(None),
                });
                iced::widget::operation::focus(derive_id(DIALOG, "cancel"))
            }
            Message::Dialog(ConfirmDialogEvent::Resolved(cause)) => {
                let Some(State { removal, .. }) = self.removal.take() else {
                    return Task::none();
                };
                if ConfirmDecision::from_cause(cause).is_confirmed() {
                    self.update(*removal.then)
                } else {
                    iced::widget::operation::focus(removal.opener)
                }
            }
            Message::Dialog(event) => event
                .focus_operation(self.removal.is_some())
                .map_or_else(Task::none, iced::advanced::widget::operate),
        }
    }

    pub(super) fn removal_dialog(&self) -> Option<EnzConfirmDialog<'_, Parent>> {
        let State { removal, confirm } = self.removal.as_ref()?;
        Some(
            enz_confirm_dialog(
                removal.question.clone(),
                removal.loss.clone(),
                confirm,
                |event| Parent::Removal(Message::Dialog(event)),
            )
            .confirm_label(removal.action)
            .cancel_label(tr("shell-cancel"))
            .destructive(removal.destructive)
            .id_prefix(DIALOG),
        )
    }
}
