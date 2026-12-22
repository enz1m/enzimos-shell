use super::{forms::Form, *};
use enzimos_shell::scanner::{self, Device};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    text_field::enz_text_field,
};
use iced::widget::{Space, column, row};

#[derive(Default)]
pub(super) struct Scanners {
    saved: Option<Vec<Device>>,
    nearby: Vec<Device>,
    busy: bool,
    manual: Option<String>,
    wsd: bool,
    status: String,
}
#[derive(Clone, Debug)]
pub(crate) enum Action {
    Search,
    Found(Result<Vec<Device>, String>),
    ToggleManual,
    Address(String),
    Protocol(bool),
    Add,
    Remember(Device, bool),
    Open(String),
    Opened(Result<(), String>),
}
fn message(a: Action) -> Parent {
    Parent::System(Message::Form(Form::Scanner(a)))
}
impl Scanners {
    pub(super) fn update(&mut self, action: Action) -> Task<Parent> {
        use Action::*;
        self.status.clear();
        match action {
            Search => {
                if self.busy {
                    return Task::none();
                }
                self.busy = true;
                return Task::perform(scanner::discover(), |v| message(Found(v)));
            }
            Found(result) => {
                self.busy = false;
                match result {
                    Ok(found) => {
                        self.nearby = found;
                        if self.nearby.is_empty() {
                            self.status = tr("shell-scan-none-found-settings").into();
                        }
                    }
                    Err(e) => self.status = e,
                }
            }
            ToggleManual => {
                self.manual = if self.manual.is_some() {
                    None
                } else {
                    Some(String::new())
                }
            }
            Address(v) => self.manual = Some(v),
            Protocol(wsd) => self.wsd = wsd,
            Add => match Device::manual(self.manual.as_deref().unwrap_or(""), self.wsd) {
                Ok(device) => {
                    self.manual = None;
                    return self.update(Remember(device, true));
                }
                Err(e) => self.status = e,
            },
            Remember(device, add) => match scanner::remember(&device, add) {
                Ok(devices) => self.saved = Some(devices),
                Err(e) => self.status = e,
            },
            Open(id) => return Task::perform(scanner::open(id), |v| message(Opened(v))),
            Opened(Err(e)) => self.status = e,
            Opened(Ok(())) => {}
        }
        Task::none()
    }
    pub(super) fn load(&mut self) {
        self.saved.get_or_insert_with(scanner::saved);
    }
}
impl SettingsApp {
    pub(super) fn scanners_card<'a>(&'a self) -> Element<'a, Parent> {
        use Action::*;
        let s = &self.system.forms.scanners;
        let saved = s.saved.as_deref().unwrap_or_default();
        let button = |label: &'static str, action| {
            enz_button(label, message(action))
                .size(ButtonSize::Sm)
                .kind(ButtonKind::Secondary)
                .into_element()
        };
        let mut rows = column![
            crate::settings_app::settings_row(tr("shell-scan-a-document"))
                .subtitle(tr("shell-scan-a-document-detail"))
                .icon("scan")
                .control(
                    enz_button(tr("shell-scan-ellipsis"), message(Open(String::new())))
                        .size(ButtonSize::Sm)
                        .into_element()
                )
                .into_element()
        ]
        .spacing(2);
        for d in saved {
            rows = rows.push(
                crate::settings_app::settings_row(&d.name)
                    .icon("scan")
                    .control(
                        row![
                            button(tr("shell-scan-ellipsis"), Open(d.id.clone())),
                            button(tr("shell-scan-remove"), Remember(d.clone(), false))
                        ]
                        .spacing(6),
                    )
                    .into_element(),
            );
        }
        rows = rows.push(
            crate::settings_app::settings_row(tr("shell-scan-add-scanner"))
                .icon("plus")
                .subtitle(tr("shell-scan-add-scanner-detail"))
                .control(
                    row![
                        button(tr("shell-scan-by-address"), ToggleManual),
                        enz_button(
                            if s.busy {
                                tr("shell-scan-searching")
                            } else {
                                tr("shell-scan-search")
                            },
                            message(Search)
                        )
                        .enabled(!s.busy)
                        .size(ButtonSize::Sm)
                        .kind(ButtonKind::Secondary)
                        .icon("search")
                        .into_element()
                    ]
                    .spacing(6),
                )
                .into_element(),
        );
        if let Some(address) = &s.manual {
            rows = rows.push(
                column![
                    enz_text_field(
                        tr("shell-scan-url"),
                        if s.wsd {
                            "http://scanner.local/Scan"
                        } else {
                            "http://scanner.local/eSCL"
                        },
                        address,
                        |v| message(Address(v))
                    )
                    .into_element(),
                    row![
                        button(
                            if s.wsd {
                                tr("shell-scan-use-airscan")
                            } else {
                                tr("shell-scan-use-wsd")
                            },
                            Protocol(!s.wsd)
                        ),
                        Space::new().width(iced::Length::Fill),
                        button(tr("shell-cancel"), ToggleManual),
                        button(
                            if s.wsd {
                                tr("shell-scan-add-wsd")
                            } else {
                                tr("shell-scan-add-airscan")
                            },
                            Add
                        )
                    ]
                    .spacing(6)
                ]
                .spacing(8)
                .padding(10),
            );
        }
        for d in &s.nearby {
            if !saved.iter().any(|item| item.id == d.id) {
                rows = rows.push(
                    crate::settings_app::settings_row(&d.name)
                        .icon("scan")
                        .subtitle(d.id.clone())
                        .control(button(tr("shell-scan-add"), Remember(d.clone(), true)))
                        .into_element(),
                );
            }
        }
        if !s.status.is_empty() {
            rows = rows.push(self.caption(s.status.clone()));
        }
        self.section_card_for("printers/scanners", rows)
            .title(tr("shell-scanners"))
            .into_element()
    }
}
