//! The dialog that adds a finger and then offers it for administrator prompts.

use super::fingerprint::{FingerprintMessage, wrap};
use super::{Parent, SettingsApp};
use enzimos_shell::fingerprint::{Approval, FINGERS, Retry, finger_label};
use enzimos_shell::fingerprint_art::{FingerprintArt, fingerprint_art};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_core::form::SecretText;
use enzui_widgets::{
    button::{ButtonKind, EnzButton, enz_button},
    keyed_column::keyed_column,
    min_height::min_height,
    radio_group::{RadioChoice, enz_radio_group_keyed},
    text::{TextAlign, TextSize, TextTone, enz_text},
    text_field::enz_text_field,
};
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Element, Length};

pub(super) const PASSWORD: &str = "fingerprint-approval-password";
const ART: f32 = 120.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Choose,
    Touch,
    Failed(String),
    Added,
    Password,
    Approved,
}

type Hand = Vec<RadioChoice<'static, &'static str>>;

pub(super) struct Adding {
    pub(super) step: Step,
    pub(super) finger: &'static str,
    left: Hand,
    right: Hand,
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
        let free = |finger: &str| !enrolled.iter().any(|e| e == finger);
        let finger = FINGERS.iter().copied().find(|f| free(f))?;
        let hand = |side: &str| {
            [
                "thumb",
                "index-finger",
                "middle-finger",
                "ring-finger",
                "little-finger",
            ]
            .iter()
            .filter_map(|name| {
                FINGERS
                    .iter()
                    .copied()
                    .find(|f| f.strip_prefix(side) == Some(name))
            })
            .map(|f| {
                if free(f) {
                    RadioChoice::new(f, f, finger_label(f))
                } else {
                    let label = tr!("shell-fingerprint-finger-added", "arg0" => finger_label(f));
                    RadioChoice::with_label(f, f, label).disabled()
                }
            })
            .collect()
        };
        Some(Self {
            step: Step::Choose,
            finger,
            left: hand("left-"),
            right: hand("right-"),
            stages: None,
            passed: 0,
            hint: None,
            retries: 0,
            approval: None,
            error: None,
        })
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

fn centred<'a>(
    text: impl Into<String>,
    size: TextSize,
    tone: Option<TextTone>,
) -> Element<'a, Parent> {
    let text = enz_text(text.into())
        .size(size)
        .wrap(true)
        .align(TextAlign::Center);
    match tone {
        Some(tone) => text.tone(tone),
        None => text,
    }
    .into_element()
}

impl SettingsApp {
    pub(in crate::settings_app) fn fingerprint_dialog(&self) -> Option<Element<'_, Parent>> {
        let adding = self.system.fingerprint.adding.as_ref()?;
        let title = match adding.step {
            Step::Password | Step::Approved => "shell-fingerprint-use-approval",
            _ => "shell-fingerprint-add",
        };
        let body = match &adding.step {
            Step::Choose => self.finger_choice(adding),
            Step::Password => self.approval_confirmation(adding),
            _ => self.touch_progress(adding),
        };
        // One height for every step, so the drawing and the buttons hold still.
        let body = min_height(body, ART + 16.0 + self.text_px(120.0));
        // Keyed, so each view starts at the top while the drawing keeps moving.
        let view = match adding.step {
            Step::Choose => "choose",
            Step::Password => "password",
            _ => "touch",
        };
        let body = keyed_column(vec![(
            view.to_owned(),
            enzui_widgets::scrollable(body)
                .id("fingerprint-dialog-body")
                .into(),
        )]);
        let content = enzui_widgets::capped_dialog_body::enz_capped_dialog_body(
            vec![enz_text(tr(title)).size(TextSize::Title3).into_element()],
            body,
            vec![self.fingerprint_buttons(adding)],
            14.0,
            self.text_px(560.0),
        )
        .into_element();
        Some(
            enzui_widgets::modal_surface::enz_modal_surface(content)
                .width(480.0)
                .padding(22.0)
                .on_dismiss(|| wrap(FingerprintMessage::Close))
                .close_label(tr(match adding.step {
                    Step::Choose | Step::Touch | Step::Failed(_) => "shell-cancel",
                    _ => "shell-close",
                }))
                .into_element(),
        )
    }

    fn finger_choice<'a>(&self, adding: &'a Adding) -> Element<'a, Parent> {
        let hand = |label: &'static str, choices: &'a Hand| {
            container(
                enz_radio_group_keyed("", choices, Some(&adding.finger), |finger| {
                    wrap(FingerprintMessage::Choose(finger))
                })
                .aria_label(tr(label))
                .spacing(12.0)
                .into_element(),
            )
            .width(Length::Fill)
        };
        column![
            enz_text(tr("shell-fingerprint-choose-finger"))
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element(),
            row![
                hand("shell-fingerprint-left-hand", &adding.left),
                hand("shell-fingerprint-right-hand", &adding.right),
            ]
            .spacing(12),
        ]
        .spacing(18)
        .width(Length::Fill)
        .into()
    }

    fn touch_progress<'a>(&self, adding: &Adding) -> Element<'a, Parent> {
        let finger = finger_label(adding.finger).to_owned();
        let swipe = self.fingerprint_swipes();
        let done = matches!(adding.step, Step::Added | Step::Approved);
        let total = adding.total();
        let progress = total.map_or(0.0, |total| adding.passed.min(total) as f32 / total as f32);
        let added = tr!("shell-fingerprint-added", "arg0" => finger.clone());
        let status = match (done, total) {
            (true, _) => added,
            (false, Some(total)) if adding.step == Step::Touch => tr!(
                "shell-fingerprint-enroll-step",
                "arg0" => finger,
                "arg1" => adding.passed.min(total).to_string(),
                "arg2" => total.to_string()
            ),
            _ => finger,
        };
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
                if !swipe && progress >= 0.5 {
                    tr("shell-fingerprint-touch-edges")
                } else {
                    ""
                },
            ),
        };
        let art = fingerprint_art(
            FingerprintArt {
                progress,
                retries: adding.retries,
                done,
                waiting: adding.step == Step::Touch && total.is_some() && adding.passed == 0,
                reduced_motion: self.tokens().motion.reduced_motion,
            },
            ART,
            status.clone(),
        );
        let detail = if matches!(adding.step, Step::Failed(_)) {
            button(
                "shell-fingerprint-other-finger",
                ButtonKind::Ghost,
                "fingerprint-other-finger",
                FingerprintMessage::ChooseAgain,
            )
            .into_element()
        } else {
            centred(detail, TextSize::Callout, Some(TextTone::Muted))
        };
        column![
            art,
            centred(status, TextSize::Callout, Some(TextTone::Muted)),
            centred(headline, TextSize::Headline, None),
            detail,
        ]
        .spacing(10)
        .align_x(Alignment::Center)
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
        let space = Space::new().width(Length::Fill);
        match &adding.step {
            Step::Choose => row![
                space,
                cancel("shell-cancel"),
                next("shell-continue", FingerprintMessage::Enroll),
            ],
            Step::Touch => row![space, cancel("shell-cancel")],
            Step::Failed(_) => row![
                space,
                cancel("shell-cancel"),
                next("shell-try-again", FingerprintMessage::Enroll),
            ],
            Step::Added if adding.offers_approval() => row![
                space,
                cancel("shell-not-now"),
                next(
                    "shell-fingerprint-use-sign-in-action",
                    FingerprintMessage::Approval(true)
                ),
            ],
            Step::Added if adding.approval.is_none() => {
                row![space, cancel("shell-cancel").enabled(false)]
            }
            Step::Added | Step::Approved => {
                row![space, next("shell-done", FingerprintMessage::Close)]
            }
            Step::Password => row![
                space,
                cancel("shell-not-now"),
                next(
                    if state.saving_approval {
                        "shell-checking"
                    } else {
                        "shell-turn-on"
                    },
                    FingerprintMessage::SaveApproval
                )
                .enabled(state.password.as_ref().is_some_and(|p| !p.is_empty())),
            ],
        }
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }
}
