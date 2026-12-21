use super::{Message, parent::ParentLease};
use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::desktop_portal::{
    ApplicationChoice, PortalDialog, PortalDialogAnswer, PortalDialogKind, WallpaperTarget,
};
use enzimos_shell::{i18n::tr, tr};
use enzui_theme::{EnzTheme, WeightRung};
use enzui_widgets::{
    app_chooser::{AppChoice, AppChooserEvent, AppChooserState, enz_app_chooser, file_kind},
    button::{ButtonKind, enz_button},
    checkbox::enz_checkbox,
    text::enz_text,
    text_field::enz_text_field,
};
use iced::widget::{Space, column, container, image, row, svg};
use iced::{Alignment, Element, Length, Task, window};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::oneshot;

const APPS_ID: &str = "portal-apps";
// Keeps the whole prompt under the highest a dialog may be.
const APPS_HEIGHT: f32 = 330.0;

#[derive(Clone, Debug)]
pub(super) enum Action {
    Apps(AppChooserEvent),
    Rename(String),
    Toggle(String, bool),
    Accept,
}

pub(super) struct Prompt {
    pub request: PortalDialog,
    pub gate: ArmGate,
    pub parent: Option<Arc<ParentLease>>,
    pub awaiting_token: bool,
    reply: oneshot::Sender<PortalDialogAnswer>,
    /// OpenWith: the apps, the search and the selection.
    apps: AppChooserState,
    /// UseDevices: the device IDs still ticked.
    devices: Vec<String>,
}

impl Prompt {
    pub(super) fn new(request: PortalDialog, reply: oneshot::Sender<PortalDialogAnswer>) -> Self {
        let mut prompt = Self {
            request,
            reply,
            gate: ArmGate::default(),
            parent: None,
            awaiting_token: false,
            apps: AppChooserState::new("", Vec::new()),
            devices: Vec::new(),
        };
        match &prompt.request.kind {
            PortalDialogKind::UseDevices { devices } => {
                prompt.devices = devices.iter().map(|device| device.id.clone()).collect();
            }
            PortalDialogKind::OpenWith {
                item,
                mime,
                choices,
                last_choice,
            } => {
                let apps = offer(choices, last_choice.as_deref());
                prompt.apps = AppChooserState::new(file_kind(mime, item), apps);
            }
            _ => {}
        }
        prompt
    }

    pub(super) fn replace_choices(&mut self, replacement: Vec<ApplicationChoice>) {
        if let PortalDialogKind::OpenWith {
            choices,
            last_choice,
            ..
        } = &mut self.request.kind
        {
            *choices = replacement;
            self.apps.replace(offer(choices, last_choice.as_deref()));
        }
    }

    /// Applies `action`. Returns whether it accepts the prompt, and a task.
    pub(super) fn edit(&mut self, action: Action) -> (bool, Task<Message>) {
        match action {
            Action::Apps(event) => {
                let (open, task) = self.apps.update(event, APPS_ID);
                return (open.is_some(), task);
            }
            Action::Rename(next) => {
                if let PortalDialogKind::Install {
                    name,
                    editable: true,
                    ..
                } = &mut self.request.kind
                {
                    *name = next
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(256)
                        .collect();
                }
            }
            Action::Toggle(id, on) => {
                self.devices.retain(|chosen| *chosen != id);
                if on {
                    self.devices.push(id);
                }
            }
            Action::Accept => {}
        }
        (false, Task::none())
    }

    pub(super) fn answer(&self, token: Option<String>) -> Option<PortalDialogAnswer> {
        match &self.request.kind {
            PortalDialogKind::OpenWith { .. } => Some(PortalDialogAnswer::Application {
                id: self.apps.selected()?.id.clone(),
                activation_token: token,
            }),
            PortalDialogKind::Install { name, .. } => {
                (!name.trim().is_empty()).then(|| PortalDialogAnswer::Install(name.clone()))
            }
            PortalDialogKind::ShareAccount { .. } => Some(PortalDialogAnswer::ShareAccount),
            PortalDialogKind::SetWallpaper { .. } => Some(PortalDialogAnswer::SetWallpaper),
            PortalDialogKind::UseDevices { devices } => {
                let chosen: Vec<String> = devices
                    .iter()
                    .filter(|device| self.devices.contains(&device.id))
                    .map(|device| device.id.clone())
                    .collect();
                (!chosen.is_empty()).then_some(PortalDialogAnswer::Devices(chosen))
            }
        }
    }

    pub(super) fn send(self, answer: PortalDialogAnswer) {
        let _ = self.reply.send(answer);
    }

    pub(super) fn title(&self) -> String {
        let title = match &self.request.kind {
            PortalDialogKind::OpenWith { item, mime, .. } => {
                return if is_link(mime) {
                    tr("shell-portal-open-link").to_owned()
                } else if item.is_empty() || item == mime {
                    tr("shell-portal-open-with").to_owned()
                } else {
                    tr!("shell-portal-open-item", "name" => item.clone())
                };
            }
            PortalDialogKind::Install {
                target: Some(_), ..
            } => tr("shell-portal-install-web-app"),
            PortalDialogKind::Install { .. } => tr("shell-portal-install-app"),
            PortalDialogKind::ShareAccount { .. } => tr("shell-portal-share-account"),
            PortalDialogKind::SetWallpaper { .. } => tr("shell-portal-set-wallpaper"),
            PortalDialogKind::UseDevices { .. } => tr("shell-portal-use-usb"),
        };
        title.to_owned()
    }

    // The wallpaper preview takes the window's fixed height and the app list
    // scrolls by itself; the other prompts scroll when they don't fit.
    pub(super) fn fits(&self) -> bool {
        !matches!(
            self.request.kind,
            PortalDialogKind::OpenWith { .. } | PortalDialogKind::SetWallpaper { .. }
        )
    }

    pub(super) fn view(&self, window: window::Id, theme: EnzTheme) -> Element<'_, Message> {
        let (content, footer) = self.parts(window, theme);
        let content = if self.fits() {
            super::fitted(content)
        } else {
            content
        };
        super::dialog_body(content, footer, super::PROMPT_SPACING)
    }

    pub(super) fn parts(
        &self,
        window: window::Id,
        theme: EnzTheme,
    ) -> (Element<'_, Message>, Element<'_, Message>) {
        let palette = theme.palette;
        let action = move |action| Message::Prompt(window, action);
        let label = |text: String| {
            enz_text(text)
                .wrap(true)
                .muted_on(palette.surface)
                .into_element()
        };
        let (content, accept): (Element<'_, Message>, _) = match &self.request.kind {
            PortalDialogKind::OpenWith {
                item,
                mime,
                choices,
                ..
            } => {
                let mut intro = if choices.iter().any(|choice| choice.opens) {
                    tr("shell-portal-open-search").to_owned()
                } else {
                    tr!("shell-portal-open-none", "kind" => self.apps.kind().to_owned())
                };
                if !self.request.app.is_empty() {
                    let asked = tr!("shell-portal-asked-by", "app" => self.request.app.clone());
                    intro = format!("{asked} {intro}");
                }
                let mut details = column![].spacing(12);
                // The whole address is what tells a link's destination.
                if is_link(mime) {
                    details = details.push(
                        enz_text(item.clone())
                            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                            .into_element(),
                    );
                }
                let apps = enz_app_chooser(APPS_ID, &self.apps, move |event| {
                    action(Action::Apps(event))
                })
                .max_height(APPS_HEIGHT)
                .into_element();
                (
                    details.push(label(intro)).push(apps).into(),
                    tr("shell-open"),
                )
            }
            PortalDialogKind::Install {
                name,
                editable,
                target,
                preview,
            } => {
                let header = if self.request.app.is_empty() {
                    tr("shell-portal-install-description").to_owned()
                } else {
                    tr!("shell-portal-install-requester", "app" => self.request.app.clone())
                };
                let name_field = if *editable {
                    enz_text_field(tr("shell-portal-launcher-name"), "", name, move |name| {
                        action(Action::Rename(name))
                    })
                    .on_submit(action(Action::Accept))
                    .into_element()
                } else {
                    enz_text(name.clone()).wrap(true).into_element()
                };
                let mut details = column![
                    label(header),
                    row![image(preview.clone()).width(72).height(72), name_field,]
                        .spacing(16)
                        .align_y(Alignment::Center),
                ]
                .spacing(14);
                if let Some(target) = target {
                    details = details.push(label(target.clone()));
                }
                (
                    details.into(),
                    tr("shell-install"),
                )
            }
            PortalDialogKind::ShareAccount {
                user,
                name,
                reason,
                avatar,
            } => {
                let header = if self.request.app.is_empty() {
                    tr("shell-portal-account-description").to_owned()
                } else {
                    tr!("shell-portal-account-requester", "app" => self.request.app.clone())
                };
                let account = row![
                    picture(avatar.as_deref(), 64.0).unwrap_or_else(|| {
                        enzimos_shell::default_avatar::element(
                            user,
                            name,
                            None,
                            palette.is_dark(),
                            64.0,
                            1.0,
                        )
                    }),
                    column![
                        enz_text(name.clone())
                            .weight_rung(WeightRung::Semibold)
                            .wrap(true)
                            .into_element(),
                        label(user.clone()),
                    ]
                    .spacing(4),
                ]
                .spacing(14)
                .align_y(Alignment::Center);
                let mut details = column![label(header)].spacing(12);
                if let Some(reason) = reason {
                    details = details.push(label(reason.clone()));
                }
                details = details.push(account);
                (
                    details.into(),
                    tr("shell-allow"),
                )
            }
            PortalDialogKind::SetWallpaper { preview, target } => {
                let target = match target {
                    WallpaperTarget::Desktop => "desktop",
                    WallpaperTarget::LockScreen => "lock",
                    WallpaperTarget::Both => "both",
                };
                let header = if self.request.app.is_empty() {
                    tr!("shell-portal-wallpaper-description", "target" => target)
                } else {
                    tr!(
                        "shell-portal-wallpaper-requester",
                        "app" => self.request.app.clone(),
                        "target" => target
                    )
                };
                let picture = container(
                    image(image::Handle::from_path(preview))
                        .content_fit(iced::ContentFit::Contain)
                        .width(Length::Fill)
                        .height(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(8)
                .style(move |_| container::Style {
                    background: Some(palette.surface_alt.into()),
                    border: iced::Border {
                        radius: 12.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
                (
                    column![label(header), picture].spacing(12).into(),
                    tr("shell-portal-wallpaper-set"),
                )
            }
            PortalDialogKind::UseDevices { devices } => {
                let header = if self.request.app.is_empty() {
                    tr("shell-portal-usb-description").to_owned()
                } else {
                    tr!("shell-portal-usb-requester", "app" => self.request.app.clone())
                };
                let mut list = column![].spacing(10).width(Length::Fill);
                for device in devices {
                    let id = device.id.clone();
                    list = list.push(
                        column![
                            enz_checkbox(
                                self.devices.contains(&device.id),
                                device.name.clone(),
                                move |on| action(Action::Toggle(id.clone(), on)),
                            )
                            .into_element(),
                            container(label(
                                if device.writable {
                                    tr("shell-portal-usb-read-write")
                                } else {
                                    tr("shell-portal-usb-read-only")
                                }
                                .into(),
                            ))
                            .padding(iced::Padding::ZERO.left(32)),
                        ]
                        .spacing(2),
                    );
                }
                (
                    column![label(header), list].spacing(12).into(),
                    tr("shell-allow"),
                )
            }
        };
        let footer = row![
            Space::new().width(Length::Fill),
            enz_button(tr("shell-cancel"), Message::Cancel(window))
                .kind(ButtonKind::Secondary)
                .into_element(),
            enz_button(accept, action(Action::Accept))
                .kind(if matches!(self.request.kind, PortalDialogKind::OpenWith { .. }) {
                    ButtonKind::Accent
                } else {
                    ButtonKind::Primary
                })
                .enabled(self.gate.armed() && !self.awaiting_token && self.answer(None).is_some())
                .into_element(),
        ]
        .spacing(8);
        (content, footer.into())
    }
}

fn is_link(mime: &str) -> bool {
    mime.starts_with("x-scheme-handler/")
}

// The apps with the one used last at the top, among those that open the type
// even if it doesn't list it.
fn offer(choices: &[ApplicationChoice], last: Option<&str>) -> Vec<AppChoice> {
    let last = last.map(|id| id.trim_end_matches(".desktop"));
    let any_opens = choices.iter().any(|choice| choice.opens);
    let mut apps: Vec<_> = choices
        .iter()
        .map(|choice| {
            let used = last == Some(choice.id.trim_end_matches(".desktop"));
            AppChoice {
                id: choice.id.clone(),
                name: choice.name.clone(),
                icon: choice.icon.clone(),
                opens: choice.opens || (used && any_opens),
                note: used.then(|| tr("shell-portal-used-last").to_owned()),
            }
        })
        .collect();
    apps.sort_by_key(|app| app.note.is_none());
    apps
}

fn picture<'a>(path: Option<&Path>, size: f32) -> Option<Element<'a, Message>> {
    let path = path?;
    let picture = if path.extension().is_some_and(|extension| extension == "svg") {
        svg(svg::Handle::from_path(path))
            .width(size)
            .height(size)
            .into()
    } else {
        image(image::Handle::from_path(path))
            .width(size)
            .height(size)
            .into()
    };
    Some(picture)
}
