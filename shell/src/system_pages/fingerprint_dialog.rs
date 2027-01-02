//! The dialog that adds a finger and then offers it for administrator prompts.
//!
//! The hand stands beside the text and runs to the dialog's lower edge, so this dialog
//! sets its own insets.

use super::fingerprint::{FingerprintMessage, wrap};
use super::{Parent, SettingsApp};
use enzimos_shell::finger_hand::FingerHand;
use enzimos_shell::fingerprint::{Approval, FINGERS, Retry, finger_label};
use enzimos_shell::fingerprint_art::FingerprintArt;
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_core::form::SecretText;
use enzui_widgets::{
    button::{ButtonKind, EnzButton, enz_button},
    keyed_column::keyed_column,
    text::{TextSize, TextTone, enz_text},
    text_field::enz_text_field,
    view_switcher::{SwitcherPage, enz_view_switcher},
};
use iced::alignment::Horizontal;
use iced::widget::{column, container, row};
use iced::{Element, Length, Padding, Size};

pub(super) const PASSWORD: &str = "fingerprint-approval-password";
const INSET: f32 = 22.0;
/// From the thumb to the little finger.
const HAND: [&str; 5] = [
    "thumb",
    "index-finger",
    "middle-finger",
    "ring-finger",
    "little-finger",
];

fn on_hand(left: bool, place: usize) -> &'static str {
    let side = if left { "left-" } else { "right-" };
    FINGERS
        .into_iter()
        .find(|finger| finger.strip_prefix(side) == Some(HAND[place]))
        .unwrap_or(FINGERS[0])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Choose,
    Touch,
    Failed(String),
    Added,
    Password,
    Approved,
}

pub(super) struct Adding {
    pub(super) step: Step,
    pub(super) finger: &'static str,
    added: Vec<String>,
    pub(super) stages: Option<i32>,
    pub(super) passed: i32,
    pub(super) hint: Option<Retry>,
    pub(super) retries: u32,
    /// Administrator prompts, read once the finger is added.
    pub(super) approval: Option<Approval>,
    pub(super) error: Option<String>,
}

impl Adding {
    /// `None` when every finger is already added.
    pub(super) fn new(enrolled: &[String]) -> Option<Self> {
        let finger = FINGERS
            .into_iter()
            .find(|finger| !enrolled.iter().any(|e| e == finger))?;
        Some(Self {
            step: Step::Choose,
            finger,
            added: enrolled.to_vec(),
            stages: None,
            passed: 0,
            hint: None,
            retries: 0,
            approval: None,
            error: None,
        })
    }

    pub(super) fn is_free(&self, finger: &str) -> bool {
        !self.added.iter().any(|added| added == finger)
    }

    fn left(&self) -> bool {
        self.finger.starts_with("left-")
    }

    fn place(&self) -> usize {
        (0..HAND.len())
            .find(|place| on_hand(self.left(), *place) == self.finger)
            .unwrap_or_default()
    }

    /// Keeps the same finger on the other hand, or takes its first free one.
    pub(super) fn show_hand(&mut self, left: bool) {
        let same = on_hand(left, self.place());
        let side = if left { "left-" } else { "right-" };
        if let Some(finger) = std::iter::once(same)
            .chain(
                FINGERS
                    .into_iter()
                    .filter(|finger| finger.starts_with(side)),
            )
            .find(|finger| self.is_free(finger))
        {
            self.finger = finger;
        }
    }

    /// Starts the touches over for the chosen finger.
    pub(super) fn restart(&mut self) {
        self.step = Step::Touch;
        self.stages = None;
        self.passed = 0;
        self.hint = None;
    }

    pub(super) fn fail(&mut self, error: String) {
        self.step = Step::Failed(error);
        self.passed = 0;
        self.hint = None;
    }

    fn total(&self) -> Option<i32> {
        self.stages.filter(|total| *total > 0)
    }

    fn progress(&self) -> f32 {
        self.total()
            .map_or(0.0, |total| self.passed.min(total) as f32 / total as f32)
    }

    fn status(&self) -> String {
        let finger = finger_label(self.finger);
        match self.total() {
            _ if matches!(self.step, Step::Added | Step::Approved) => {
                tr!("shell-fingerprint-added", "arg0" => finger)
            }
            Some(total) if self.step == Step::Touch => tr!(
                "shell-fingerprint-enroll-step",
                "arg0" => finger,
                "arg1" => self.passed.min(total).to_string(),
                "arg2" => total.to_string()
            ),
            _ => finger.to_owned(),
        }
    }

    fn offers_approval(&self) -> bool {
        matches!(self.approval, Some(Approval::Ask | Approval::Disabled))
    }

    fn touch_instruction(&self, swipe: bool) -> &'static str {
        match (self.hint, self.stages) {
            (Some(hint), _) => hint.hint(swipe),
            (None, None) => tr("shell-fingerprint-approval-preparing"),
            (None, Some(_)) => tr(match (self.passed == 0, swipe) {
                (true, true) => "shell-fingerprint-swipe",
                (true, false) => "shell-fingerprint-touch",
                (false, true) => "shell-fingerprint-swipe-again",
                (false, false) => "shell-fingerprint-touch-again",
            }),
        }
    }
}

fn button<'a>(
    label: &'static str,
    kind: ButtonKind,
    id: &'static str,
    message: FingerprintMessage,
) -> EnzButton<'a, Parent> {
    enz_button(tr(label), wrap(message))
        .kind(kind)
        .id(id.into())
}

fn aside<'a>(
    text: impl Into<String>,
    size: TextSize,
    tone: Option<TextTone>,
) -> Element<'a, Parent> {
    let text = enz_text(text.into()).size(size).wrap(true);
    match tone {
        Some(tone) => text.tone(tone),
        None => text,
    }
    .into_element()
}

impl SettingsApp {
    pub(in crate::settings_app) fn fingerprint_dialog(&self) -> Option<Element<'_, Parent>> {
        let adding = self.system.fingerprint.adding.as_ref()?;
        let password = adding.step == Step::Password;
        let title = match adding.step {
            Step::Password | Step::Approved => "shell-fingerprint-use-approval",
            _ => "shell-fingerprint-add",
        };
        let content = match adding.step {
            Step::Choose => self.finger_choice(adding),
            Step::Password => self.approval_confirmation(adding),
            _ => self.touch_progress(adding),
        };
        let text = column![
            enzui_widgets::scrollable(content)
                .id("fingerprint-dialog-body")
                .height(Length::Fill),
            self.fingerprint_buttons(adding),
        ]
        .spacing(12)
        .width(Length::Fill)
        .padding(Padding {
            top: if password { 0.0 } else { 12.0 },
            right: INSET,
            bottom: INSET,
            left: if password { INSET } else { 8.0 },
        });
        let body: Element<'_, Parent> = if password {
            text.into()
        } else {
            row![self.hand(adding), text].into()
        };
        // Keyed, so the hand keeps moving from one step to the next. One height for
        // every step, so the buttons hold still.
        let body = keyed_column(vec![(
            if password { "password" } else { "hand" }.to_owned(),
            container(body).height(self.hand_size().height).into(),
        )]);
        let title =
            container(enz_text(tr(title)).size(TextSize::Title3).into_element()).padding(Padding {
                top: INSET,
                right: INSET + 24.0,
                bottom: 0.0,
                left: INSET,
            });
        let content = enzui_widgets::capped_dialog_body::enz_capped_dialog_body(
            vec![title.into()],
            body,
            Vec::new(),
            14.0,
            self.text_px(560.0),
        )
        .into_element();
        Some(
            enzui_widgets::modal_surface::enz_modal_surface(content)
                .width(self.text_px(360.0).max(480.0))
                .padding(0.0)
                .on_dismiss(|| wrap(FingerprintMessage::Close))
                .close_label(tr(match adding.step {
                    Step::Choose | Step::Touch | Step::Failed(_) => "shell-cancel",
                    _ => "shell-close",
                }))
                .into_element(),
        )
    }

    /// Large text takes some of the hand's width.
    fn hand_size(&self) -> Size {
        Size::new(
            (301.0 - self.text_px(75.0)).clamp(196.0, 226.0),
            self.text_px(236.0).max(300.0),
        )
    }

    fn hand<'a>(&self, adding: &Adding) -> Element<'a, Parent> {
        let left = adding.left();
        let done = matches!(adding.step, Step::Added | Step::Approved);
        let total = adding.total();
        let reduced_motion = self.tokens().motion.reduced_motion;
        let art = FingerprintArt {
            progress: adding.progress(),
            retries: adding.retries,
            done,
            waiting: adding.step == Step::Touch && total.is_some() && adding.passed == 0,
            reduced_motion,
        };
        FingerHand {
            left,
            chosen: adding.place(),
            added: std::array::from_fn(|place| !adding.is_free(on_hand(left, place))),
            label: tr("shell-fingerprint-choose-finger").to_owned(),
            names: std::array::from_fn(|place| {
                let finger = on_hand(left, place);
                if adding.is_free(finger) {
                    finger_label(finger).to_owned()
                } else {
                    tr!("shell-fingerprint-finger-added", "arg0" => finger_label(finger))
                }
            }),
            scan: (adding.step != Step::Choose).then(|| (art, adding.status())),
            reduced_motion,
            size: self.hand_size(),
            corner: enzui_theme::text_defaults::shape_radius(|shape| shape.dialog) - 1.0,
            on_choose: Box::new(move |place| {
                wrap(FingerprintMessage::Choose(on_hand(left, place)))
            }),
            on_submit: wrap(FingerprintMessage::Enroll),
        }
        .into()
    }

    fn finger_choice<'a>(&self, adding: &Adding) -> Element<'a, Parent> {
        let page = |left: bool, label| {
            SwitcherPage::new(label, tr(label))
                .with_enabled((0..HAND.len()).any(|place| adding.is_free(on_hand(left, place))))
        };
        let hands = enz_view_switcher(
            vec![
                page(true, "shell-fingerprint-left-hand"),
                page(false, "shell-fingerprint-right-hand"),
            ],
            usize::from(!adding.left()),
            |index| wrap(FingerprintMessage::Hand(index == 0)),
        )
        .tab_id_prefix("fingerprint-hand")
        .aria_label(tr("shell-fingerprint-choose-finger"))
        .into_element();
        let mut text = column![
            hands,
            iced::widget::Space::new().height(8),
            aside(finger_label(adding.finger), TextSize::Headline, None),
            aside(
                tr("shell-fingerprint-choose-on-hand"),
                TextSize::Callout,
                Some(TextTone::Muted)
            ),
        ]
        .spacing(8)
        .width(Length::Fill);
        if (0..HAND.len()).any(|place| !adding.is_free(on_hand(adding.left(), place))) {
            text = text.push(aside(
                tr("shell-fingerprint-fingers-added"),
                TextSize::Callout,
                Some(TextTone::Muted),
            ));
        }
        text.into()
    }

    fn touch_progress<'a>(&self, adding: &Adding) -> Element<'a, Parent> {
        let swipe = self.fingerprint_swipes();
        let (headline, detail) = match &adding.step {
            Step::Failed(error) => (error.as_str(), ""),
            Step::Added if adding.offers_approval() => (
                tr("shell-fingerprint-offer-approval"),
                tr("shell-fingerprint-offer-approval-detail"),
            ),
            Step::Added => ("", ""),
            Step::Approved => (tr("shell-fingerprint-approval-on"), ""),
            _ => (
                adding.touch_instruction(swipe),
                if !swipe && adding.progress() >= 0.5 {
                    tr("shell-fingerprint-touch-edges")
                } else {
                    ""
                },
            ),
        };
        let detail = if matches!(adding.step, Step::Failed(_)) {
            container(
                button(
                    "shell-fingerprint-other-finger",
                    ButtonKind::Secondary,
                    "fingerprint-other-finger",
                    FingerprintMessage::ChooseAgain,
                )
                .into_element(),
            )
            .padding(Padding::ZERO.top(6))
            .into()
        } else {
            aside(detail, TextSize::Callout, Some(TextTone::Muted))
        };
        column![
            aside(adding.status(), TextSize::Callout, Some(TextTone::Muted)),
            aside(headline, TextSize::Headline, None),
            detail,
        ]
        .spacing(8)
        .width(Length::Fill)
        .into()
    }

    fn approval_confirmation<'a>(&'a self, adding: &'a Adding) -> Element<'a, Parent> {
        let password = self.system.fingerprint.password.as_ref();
        let mut field = enz_text_field(
            tr("shell-fingerprint-confirm-password"),
            tr("shell-password"),
            password.map_or("", SecretText::expose_secret),
            |text| wrap(FingerprintMessage::Password(SecretText::new(text))),
        )
        .id(PASSWORD.into())
        .secure(true)
        .enabled(password.is_some())
        .on_submit(wrap(FingerprintMessage::SaveApproval));
        if let Some(error) = &adding.error {
            field = field.error(error.as_str());
        }
        column![
            enz_text(tr("shell-fingerprint-offer-approval-detail"))
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element(),
            field.into_element(),
        ]
        .spacing(18)
        .width(Length::Fill)
        .into()
    }

    fn fingerprint_buttons<'a>(&self, adding: &Adding) -> Element<'a, Parent> {
        let state = &self.system.fingerprint;
        let cancel = |label| {
            button(
                label,
                ButtonKind::Secondary,
                "fingerprint-cancel",
                FingerprintMessage::Close,
            )
            .enabled(!state.saving_approval)
        };
        let next = |label, message| button(label, ButtonKind::Accent, "fingerprint-next", message);
        let buttons = match &adding.step {
            Step::Choose => vec![
                cancel("shell-cancel"),
                next("shell-continue", FingerprintMessage::Enroll),
            ],
            Step::Touch => vec![cancel("shell-cancel")],
            Step::Failed(_) => vec![
                cancel("shell-cancel"),
                next("shell-try-again", FingerprintMessage::Enroll),
            ],
            Step::Added if adding.offers_approval() => vec![
                cancel("shell-not-now"),
                next(
                    "shell-fingerprint-use-sign-in-action",
                    FingerprintMessage::Approval(true),
                ),
            ],
            Step::Added if adding.approval.is_none() => {
                vec![cancel("shell-cancel").enabled(false)]
            }
            Step::Added | Step::Approved => {
                vec![next("shell-done", FingerprintMessage::Close)]
            }
            Step::Password => vec![
                cancel("shell-not-now"),
                next(
                    if state.saving_approval {
                        "shell-checking"
                    } else {
                        "shell-turn-on"
                    },
                    FingerprintMessage::SaveApproval,
                )
                .enabled(state.password.as_ref().is_some_and(|p| !p.is_empty())),
            ],
        };
        // Long labels stack instead of reaching into the hand.
        container(
            iced::widget::Row::with_children(buttons.into_iter().map(EnzButton::into_element))
                .spacing(8)
                .wrap()
                .vertical_spacing(8)
                .align_x(Horizontal::Right),
        )
        .width(Length::Fill)
        .align_x(Horizontal::Right)
        .into()
    }
}
