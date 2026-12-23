//! Forms that open under the row that was pressed.
//!
//! A form shares one surface with its row. The page shows one form at a time,
//! brings it into view, puts the cursor in it, and closes it on Escape.
use super::{Message, SettingsApp};
use enzimos_shell::settings_catalog::Category;
use enzui_widgets::{
    button::{ButtonKind, EnzButton},
    preferences_row::EnzPreferencesRow,
    text::enz_text,
};
use iced::{
    Alignment, Element, Length, Padding, Task,
    widget::{column, container, row},
};

pub(super) const FORM: &str = "settings-row-form";
pub(super) const FIELDS: &str = "settings-row-form-fields";

const PLAIN_INSET: f32 = 12.0;

/// Where the title of a row with an icon starts, for text that continues under it.
pub(super) fn text_inset() -> f32 {
    20.0 + enzui_theme::text_scale::ui_px(24.0)
}

/// The left padding that puts the title of a row without an icon at [`text_inset`].
pub(super) fn nested_inset() -> f32 {
    text_inset() - super::settings_row_tokens().padding_x
}

/// A form that is open on the current page or tab.
pub(super) struct OpenForm {
    /// Tells this form from the others on the page.
    pub name: String,
    /// The control that opened it, which takes the focus back.
    pub opener: String,
    /// Its answer was sent and can't be taken back.
    pub busy: bool,
    pub close: Message,
}

/// A settings row for use inside a form, in line with the form's fields.
pub(super) fn form_row<'a>(
    title: impl Into<std::borrow::Cow<'a, str>>,
) -> EnzPreferencesRow<'a, Message> {
    let mut tokens = super::settings_row_tokens();
    tokens.padding_x = 0.0;
    super::settings_row(title).tokens(tokens)
}

pub(super) struct RowForm<'a> {
    opener: Element<'a, Message>,
    fields: iced::widget::Column<'a, Message>,
    lead: Option<String>,
    buttons: Option<Element<'a, Message>>,
    inset: f32,
    panel: bool,
    destructive: bool,
}

impl<'a> RowForm<'a> {
    pub(super) fn new(
        opener: impl Into<Element<'a, Message>>,
        fields: iced::widget::Column<'a, Message>,
    ) -> Self {
        Self {
            opener: opener.into(),
            fields,
            lead: None,
            buttons: None,
            inset: text_inset(),
            panel: false,
            destructive: false,
        }
    }
    /// What the form does, before its fields.
    pub(super) fn lead(mut self, text: impl Into<String>) -> Self {
        self.lead = Some(text.into());
        self
    }
    /// The row above has no icon to line up with.
    pub(super) fn plain(mut self) -> Self {
        self.inset = PLAIN_INSET;
        self
    }
    /// The confirm button removes something for good.
    pub(super) fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }
    /// Details of the row that stay open beside a form. Their rows line up with
    /// the row itself.
    pub(super) fn panel(mut self) -> Self {
        self.panel = true;
        self.inset = 0.0;
        self
    }
    pub(super) fn buttons(
        mut self,
        cancel: EnzButton<'a, Message>,
        confirm: impl Into<Option<EnzButton<'a, Message>>>,
    ) -> Self {
        let kind = if self.destructive {
            ButtonKind::Destructive
        } else {
            ButtonKind::Accent
        };
        self.buttons = Some(
            container(
                row![cancel.kind(ButtonKind::Secondary).into_element(),]
                    .push(
                        confirm
                            .into()
                            .map(|confirm| confirm.kind(kind).into_element()),
                    )
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .wrap(),
            )
            .width(Length::Fill)
            .align_x(Alignment::End)
            .padding(Padding::ZERO.right(if self.panel { PLAIN_INSET } else { 0.0 }))
            .into(),
        );
        self
    }
    pub(super) fn view(self, app: &SettingsApp) -> Element<'a, Message> {
        let surface = app.tokens().palette.surface_alt;
        let mut form = column![].spacing(12);
        if let Some(lead) = self.lead {
            form = form.push(enz_text(lead).muted_on(surface).wrap(true).into_element());
        }
        let mut fields = container(self.fields.spacing(12));
        if !self.panel {
            fields = fields.id(FIELDS);
        }
        form = form.push(fields);
        if let Some(buttons) = self.buttons {
            form = form.push(buttons);
        }
        let mut whole = container(column![
            self.opener,
            container(form).padding(Padding {
                top: 4.0,
                right: if self.panel { 0.0 } else { PLAIN_INSET },
                bottom: 12.0,
                left: self.inset,
            })
        ]);
        if !self.panel {
            whole = whole.id(FORM);
        }
        whole
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(surface.into()),
                border: iced::Border {
                    radius: enzui_theme::text_defaults::shape_radius(|shape| shape.row).into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    }
}

impl SettingsApp {
    pub(super) fn open_forms(&self) -> Vec<OpenForm> {
        match self.page {
            Category::Users => self.user_forms(),
            Category::Keyboard => self.shortcut_form().into_iter().collect(),
            Category::Ai => self.account_forms(),
            _ => self.system_forms(),
        }
    }

    /// Escape closes the open form, unless its answer is already on its way.
    pub(super) fn escape_form(&mut self) -> Task<Message> {
        if self.menu.is_some() || !self.filter.trim().is_empty() {
            return Task::none();
        }
        let Some(form) = self.open_forms().into_iter().find(|form| !form.busy) else {
            return Task::none();
        };
        self.update_message(form.close)
    }

    /// Keeps one form open after a message, shows a new one, and gives the
    /// focus back when the last one closed.
    pub(super) fn settle_forms(
        &mut self,
        shown: (Category, Option<&str>),
        before: &[OpenForm],
    ) -> Task<Message> {
        if (self.page, self.shown_part()) != shown {
            return Task::none();
        }
        let now = self.open_forms();
        let known = |forms: &[OpenForm], name: &str| forms.iter().any(|form| form.name == name);
        if let Some(new) = now.iter().position(|form| !known(before, &form.name)) {
            if now
                .iter()
                .enumerate()
                .any(|(index, form)| index != new && form.busy)
            {
                let new = now.into_iter().nth(new);
                return new.map_or_else(Task::none, |form| self.update_message(form.close));
            }
            let mut tasks = Vec::new();
            for (index, form) in now.into_iter().enumerate() {
                if index != new {
                    tasks.push(self.update_message(form.close));
                }
            }
            tasks.push(self.show_form());
            return Task::batch(tasks);
        }
        match before.iter().find(|form| !known(&now, &form.name)) {
            Some(closed) if now.is_empty() => self.focus_after_form(&closed.opener),
            _ => Task::none(),
        }
    }
}
