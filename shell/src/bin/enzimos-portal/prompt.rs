use super::{Message, parent::ParentLease};
use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::desktop_portal::{
    ApplicationChoice, PortalDialog, PortalDialogAnswer, PortalDialogKind, WallpaperTarget,
};
use enzimos_shell::{i18n::tr, tr};
use enzui_theme::{EnzTheme, WeightRung};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    checkbox::enz_checkbox,
    icon::IconSource,
    search_field::enz_search_field,
    sidebar_row::enz_sidebar_row,
    text::enz_text,
    text_field::enz_text_field,
};
use iced::widget::{Space, column, container, image, row, svg};
use iced::{Alignment, Element, Length, window};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::oneshot;

#[derive(Clone, Debug)]
pub(super) enum Action {
    Search(String),
    Select(String),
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
    query: String,
    selected: Option<String>,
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
            query: String::new(),
            selected: None,
            devices: Vec::new(),
        };
        if let PortalDialogKind::UseDevices { devices } = &prompt.request.kind {
            prompt.devices = devices.iter().map(|device| device.id.clone()).collect();
        }
        prompt.select_available();
        prompt
    }

    fn select_available(&mut self) {
        let PortalDialogKind::OpenWith {
            choices,
            last_choice,
            ..
        } = &self.request.kind
        else {
            return;
        };
        if !choices
            .iter()
            .any(|choice| self.selected.as_ref() == Some(&choice.id))
        {
            self.selected = choices
                .iter()
                .find(|choice| {
                    last_choice.as_deref().is_some_and(|last| {
                        choice.id.trim_end_matches(".desktop") == last.trim_end_matches(".desktop")
                    })
                })
                .or_else(|| choices.first())
                .map(|choice| choice.id.clone());
        }
    }

    pub(super) fn replace_choices(&mut self, replacement: Vec<ApplicationChoice>) {
        if let PortalDialogKind::OpenWith { choices, .. } = &mut self.request.kind {
            *choices = replacement;
            self.select_available();
        }
    }

    pub(super) fn edit(&mut self, action: Action) {
        match action {
            Action::Search(query) => self.query = query,
            Action::Select(id) => self.selected = Some(id),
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
    }

    fn matches_query(&self, choice: &ApplicationChoice) -> bool {
        let query = self.query.to_lowercase();
        choice.name.to_lowercase().contains(&query) || choice.id.to_lowercase().contains(&query)
    }

    fn chosen(&self) -> Option<String> {
        let PortalDialogKind::OpenWith { choices, .. } = &self.request.kind else {
            return None;
        };
        let selected = self.selected.as_ref()?;
        choices
            .iter()
            .any(|choice| choice.id == *selected && self.matches_query(choice))
            .then(|| selected.clone())
    }

    pub(super) fn answer(&self, token: Option<String>) -> Option<PortalDialogAnswer> {
        match &self.request.kind {
            PortalDialogKind::OpenWith { .. } => Some(PortalDialogAnswer::Application {
                id: self.chosen()?,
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

    pub(super) fn title(&self) -> &'static str {
        match &self.request.kind {
            PortalDialogKind::OpenWith { .. } => tr("shell-portal-open-with"),
            PortalDialogKind::Install {
                target: Some(_), ..
            } => tr("shell-portal-install-web-app"),
            PortalDialogKind::Install { .. } => tr("shell-portal-install-app"),
            PortalDialogKind::ShareAccount { .. } => tr("shell-portal-share-account"),
            PortalDialogKind::SetWallpaper { .. } => tr("shell-portal-set-wallpaper"),
            PortalDialogKind::UseDevices { .. } => tr("shell-portal-use-usb"),
        }
    }

    // The app list and the wallpaper preview take the window's fixed height;
    // the other prompts open at the height their content needs.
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
            PortalDialogKind::OpenWith { item, choices, .. } => {
                let mut list = column![].spacing(6).width(Length::Fill);
                let mut count = 0;
                for choice in choices.iter().filter(|choice| self.matches_query(choice)) {
                    count += 1;
                    let id = choice.id.clone();
                    let mut app_row =
                        enz_sidebar_row(choice.name.clone(), action(Action::Select(id.clone())))
                            .id(format!("portal-app-{id}").into())
                            .selected(self.selected.as_ref() == Some(&choice.id))
                            .icon("app-window");
                    if let Some(icon) = &choice.icon {
                        let source = if icon.extension().is_some_and(|extension| extension == "svg")
                        {
                            IconSource::from(svg::Handle::from_path(icon))
                        } else {
                            IconSource::from(image::Handle::from_path(icon))
                        };
                        app_row = app_row.icon_source(source);
                    }
                    list = list.push(app_row.into_element());
                }
                if count == 0 {
                    list = list.push(label(tr("shell-no-matching-applications").into()));
                }
                let search =
                    enz_search_field(&self.query, move |query| action(Action::Search(query)))
                        .placeholder(tr("shell-search-apps"))
                        .on_clear(action(Action::Search(String::new())))
                        .into_element();
                (
                    column![
                        label(item.clone()),
                        search,
                        enzui_widgets::scrollable(list).height(Length::Fill),
                    ]
                    .spacing(12)
                    .into(),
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
                .enabled(self.gate.armed() && !self.awaiting_token && self.answer(None).is_some())
                .into_element(),
        ]
        .spacing(8);
        (content, footer.into())
    }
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
