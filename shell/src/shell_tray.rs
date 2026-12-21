//! The apps that keep an icon while they run, behind one button in the Control Center.

use super::{Message, Shell};
use enzimos_shell::{
    app_icons,
    i18n::tr,
    tray::{Command, Event, Icon, Item, Menu, Status},
};
use enzui_core::menu_model::{EntryId, EntryKind, MenuModel};
use enzui_widgets::{
    clickable::{ClickableTokens, enz_clickable},
    icon::IconSource,
    menu::{EnzMenuItem, enz_menu},
    menu_row::MenuRowTokens,
    popover::focus_operation,
    status_dot::{StatusDotTokens, StatusKind, enz_status_dot},
    text::enz_text,
    toolbar_icon::enz_toolbar_icon,
    tooltip::enz_tooltip,
};
use iced::{
    Alignment, Element, Length, Task,
    widget::{column, container, row, stack},
};
use std::sync::Arc;

const BUTTON: &str = "control-apps";
const BUTTON_SCOPE: &str = "control-apps-button";
const ROWS: &str = "control-apps-rows";
const DOT: f32 = 8.0;

/// What takes the place of the controls.
#[derive(Debug)]
pub(crate) enum Page {
    List,
    App {
        key: String,
        /// The submenus open below the app's menu.
        path: Vec<EntryId>,
        menu: Option<Arc<Menu>>,
    },
}

#[derive(Default)]
pub(crate) struct Tray {
    items: Vec<Item>,
    commands: Option<tokio::sync::mpsc::UnboundedSender<Command>>,
    page: Option<Page>,
    /// The app whose menu was asked for, until it answers.
    waiting: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) enum TrayMessage {
    Event(Event),
    Press,
    App(String),
    Row(EntryId),
    Back,
}

impl Tray {
    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    fn shown(&self) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(|item| item.status != Status::Passive)
    }

    fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|item| item.key == key)
    }

    /// Whether another app in the list has the same name but says something else.
    fn needs_detail(&self, item: &Item) -> bool {
        !item.detail.is_empty()
            && self
                .shown()
                .any(|other| other.name == item.name && other.detail != item.detail)
    }

    pub(crate) fn wants_attention(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.status == Status::Attention)
    }

    pub(crate) fn open(&self) -> bool {
        self.page.is_some()
    }

    pub(crate) fn close(&mut self) {
        if self.page.take().is_some() || self.waiting.take().is_some() {
            self.send(Command::Close);
        }
    }

    /// The page above the open one.
    fn back(&mut self) {
        if let Some(Page::App { path, .. }) = &mut self.page {
            if path.pop().is_some() {
                return;
            }
            if self.shown().nth(1).is_some() {
                self.send(Command::Close);
                self.page = Some(Page::List);
                return;
            }
        }
        self.close();
    }

    /// The open menu's rows, and the label of the submenu they are in.
    fn rows<'a>(menu: &'a Menu, path: &[EntryId]) -> (&'a MenuModel, Option<&'a str>) {
        path.iter().fold((&menu.rows, None), |(rows, title), id| {
            match (rows.submenu(id), rows.entry(id)) {
                (Some(below), Some(row)) => (below, Some(row.label())),
                _ => (rows, title),
            }
        })
    }
}

impl Shell {
    pub(crate) fn tray_update(&mut self, message: TrayMessage) -> Task<Message> {
        let tray = &mut self.tray;
        match message {
            TrayMessage::Event(Event::Ready(commands)) => {
                *tray = Tray {
                    commands: Some(commands),
                    ..Tray::default()
                };
                Task::none()
            }
            TrayMessage::Event(Event::Changed(item)) => {
                match tray.items.iter_mut().find(|known| known.key == item.key) {
                    Some(known) => *known = item,
                    None => tray.items.push(item),
                }
                tray.items
                    .sort_by_cached_key(|item| (item.name.to_lowercase(), item.key.clone()));
                self.tray_settle()
            }
            TrayMessage::Event(Event::Gone(key)) => {
                tray.items.retain(|item| item.key != key);
                tray.waiting.take_if(|waiting| *waiting == key);
                if matches!(&tray.page, Some(Page::App { key: open, .. }) if *open == key) {
                    tray.page = Some(Page::List);
                }
                self.tray_settle()
            }
            TrayMessage::Event(Event::Menu(key, menu)) => {
                let empty = menu.as_ref().is_some_and(|menu| menu.rows.is_empty());
                if tray.waiting.take_if(|waiting| *waiting == key).is_some() {
                    if empty {
                        tray.send(Command::Activate(key));
                        return self.close_controls();
                    }
                    tray.page = Some(Page::App {
                        key,
                        path: Vec::new(),
                        menu,
                    });
                    return self.tray_focus();
                }
                if let Some(Page::App {
                    key: open,
                    path,
                    menu: shown,
                }) = &mut tray.page
                    && *open == key
                    && let Some(menu) = menu
                {
                    let mut rows = &menu.rows;
                    let kept = path
                        .iter()
                        .map_while(|id| {
                            rows = rows.submenu(id)?;
                            Some(())
                        })
                        .count();
                    path.truncate(kept);
                    *shown = Some(menu);
                }
                Task::none()
            }
            TrayMessage::Press => match tray.shown().collect::<Vec<_>>()[..] {
                [] => Task::none(),
                [only] => {
                    let key = only.key.clone();
                    self.tray_open(key)
                }
                _ => {
                    tray.page = Some(Page::List);
                    self.tray_focus()
                }
            },
            TrayMessage::App(key) => self.tray_open(key),
            TrayMessage::Row(id) => {
                let Some(Page::App {
                    key,
                    path,
                    menu: Some(menu),
                }) = &mut tray.page
                else {
                    return Task::none();
                };
                let key = key.clone();
                let Some(row) = Tray::rows(menu, path).0.entry(&id) else {
                    return Task::none();
                };
                if row.kind() == EntryKind::Submenu {
                    path.push(id.clone());
                    tray.send(Command::Submenu(key, id));
                    return self.tray_focus();
                }
                let stays = row.check_state().is_checkable();
                tray.send(Command::Choose(key, id));
                if stays {
                    Task::none()
                } else {
                    self.close_controls()
                }
            }
            TrayMessage::Back => {
                tray.back();
                self.tray_focus()
            }
        }
    }

    fn tray_open(&mut self, key: String) -> Task<Message> {
        let Some(item) = self.tray.item(&key) else {
            return Task::none();
        };
        if item.has_menu {
            self.tray.send(Command::Open(key.clone()));
            self.tray.waiting = Some(key);
            Task::none()
        } else {
            self.tray.send(Command::Activate(key));
            self.close_controls()
        }
    }

    /// Leaves a list that no longer has anything to choose from.
    fn tray_settle(&mut self) -> Task<Message> {
        if matches!(self.tray.page, Some(Page::List)) && self.tray.shown().nth(1).is_none() {
            self.tray.close();
            return self.tray_focus();
        }
        Task::none()
    }

    fn tray_focus(&self) -> Task<Message> {
        let Some(window) = self.control_center.filter(|_| self.control_visible) else {
            return Task::none();
        };
        let scope = if self.tray.open() { ROWS } else { BUTTON_SCOPE };
        iced_runtime::task::widget_in(window, focus_operation(scope.into()))
    }

    fn tray_icon(&self, icon: &Icon, size: f32) -> IconSource {
        match icon {
            Icon::Launcher(path) => app_icons::icon(path, size),
            Icon::Published(picture) => picture.on(self.tray_dark()).clone().into(),
            Icon::Unknown => "app-window".into(),
        }
    }

    fn tray_dark(&self) -> bool {
        self.window_tokens(self.control_center)
            .palette
            .text
            .relative_luminance()
            > 0.5
    }

    /// The button beside the battery, while any app has an icon.
    pub(crate) fn tray_button(&self) -> Option<Element<'_, Message>> {
        let items: Vec<&Item> = self.tray.shown().collect();
        let tokens = self.window_tokens(self.control_center);
        let p = tokens.palette;
        let glyph = f32::from(self.metrics.icon);
        let side = glyph + 14.0;
        let picture = |icon: IconSource, size: f32| -> Element<'_, Message> {
            icon.into_slot_element(size, |icon| icon.tint(p.text))
        };
        let (face, name): (Element<'_, Message>, String) = match items[..] {
            [] => return None,
            [only] => {
                let size = glyph + 4.0;
                (
                    picture(self.tray_icon(&only.icon, size), size),
                    only.name.clone(),
                )
            }
            _ => {
                let size = glyph + 2.0;
                let mut front = items.clone();
                front.sort_by_key(|item| item.status != Status::Attention);
                front.truncate(3);
                // The dot is at the right end, so the app it is about stands there.
                front.sort_by_key(|item| item.status == Status::Attention);
                let mut icons = row![].spacing(8).align_y(Alignment::Center);
                for item in &front {
                    icons = icons.push(picture(self.tray_icon(&item.icon, size), size));
                }
                (icons.into(), tr("shell-background-apps").into())
            }
        };
        let wide = items.len() > 1;
        let face = container(face)
            .center_y(side)
            .padding(iced::padding::horizontal(if wide { 9.0 } else { 0.0 }));
        let face = if wide { face } else { face.center_x(side) };
        let mut button = enz_clickable(face, Message::Tray(TrayMessage::Press))
            .radius(side / 2.0)
            .min_hit(side)
            .tokens(ClickableTokens {
                background: p.surface_alt,
                ..ClickableTokens::from_palette(&p)
            })
            .aria_label(name.clone())
            .id(BUTTON.into());
        let asks = self.tray.wants_attention();
        if asks {
            button = button.description(tr("shell-app-wants-attention"));
        }
        let mut button = button.into_element();
        if asks {
            // Beside the clickable, which clips to its round shape.
            button = stack![button, attention_dot(&p, Some(p.surface))].into();
        }
        Some(enz_tooltip(
            container(button).id(BUTTON_SCOPE).into(),
            name,
            iced::widget::tooltip::Position::Top,
        ))
    }

    /// The list of apps, or an app's menu, in place of the controls.
    pub(crate) fn tray_page(&self) -> Option<Element<'_, Message>> {
        let page = self.tray.page.as_ref()?;
        let tokens = self.window_tokens(self.control_center);
        let p = tokens.palette;
        let font = f32::from(self.metrics.text);
        let glyph = f32::from(self.metrics.icon);
        let side = glyph + 14.0;
        let mut header = row![
            container(
                enz_toolbar_icon("arrow-left", Message::Tray(TrayMessage::Back))
                    .tokens(self.window_icon_tokens(self.control_center))
                    .size(side, glyph)
                    .aria_label(tr("shell-back"))
                    .tooltip("")
                    .id("control-apps-back".into())
                    .into_element()
            )
            .style(move |_| container::Style {
                background: Some(p.surface_alt.into()),
                border: iced::border::rounded(enzui_theme::text_scale::ui_px(side) / 2.0),
                ..Default::default()
            })
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let mut row_tokens = MenuRowTokens::from_palette(&p);
        let rule = row_tokens.text.scale_alpha(0.12);
        row_tokens.separator = rule;
        let mut title = tr("shell-background-apps").to_owned();
        let rows: Element<'_, Message> = match page {
            Page::List => {
                row_tokens.icon_size = enzui_theme::text_scale::ui_px(22.0);
                row_tokens.row_height = enzui_theme::text_scale::ui_px(38.0);
                row_tokens.row_gap = 12.0;
                let size = row_tokens.icon_size;
                self.tray_rows(
                    &title,
                    row_tokens,
                    self.tray.shown().map(|item| {
                        let open = Message::Tray(TrayMessage::App(item.key.clone()));
                        let row = if item.has_menu {
                            EnzMenuItem::submenu(item.key.clone(), item.name.clone(), open)
                        } else {
                            EnzMenuItem::command(item.key.clone(), item.name.clone(), open)
                        }
                        .icon_source(self.tray_icon(&item.icon, size));
                        let row = if self.tray.needs_detail(item) {
                            row.description(item.detail.clone())
                        } else {
                            row
                        };
                        if item.status == Status::Attention {
                            row.attention(tr("shell-app-wants-attention"))
                        } else {
                            row
                        }
                    }),
                )
            }
            Page::App { key, path, menu } => {
                let item = self.tray.item(key)?;
                title.clone_from(&item.name);
                header = header.push(
                    self.tray_icon(&item.icon, glyph + 4.0)
                        .into_slot_element(glyph + 4.0, |icon| icon.tint(p.text)),
                );
                match menu {
                    Some(menu) => {
                        let (rows, below) = Tray::rows(menu, path);
                        if let Some(below) = below {
                            below.clone_into(&mut title);
                        }
                        let dark = self.tray_dark();
                        self.tray_rows(
                            &title,
                            row_tokens,
                            rows.entries().iter().map(|entry| {
                                let choose = Message::Tray(TrayMessage::Row(entry.id().clone()));
                                let item = EnzMenuItem::from_entry(entry.clone(), Some(choose));
                                match menu.pictures.get(entry.id()) {
                                    Some(picture) => item.icon_source(picture.on(dark).clone()),
                                    None => item,
                                }
                            }),
                        )
                    }
                    None => container(
                        enz_text(tr("shell-app-does-not-answer"))
                            .size_px(font)
                            .muted_on(p.surface)
                            .wrap(true)
                            .into_element(),
                    )
                    .padding([8, 12])
                    .into(),
                }
            }
        };
        header = header.push(
            enz_text(title)
                .size_px(font + 2.0)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .single_line_elided()
                .into_element(),
        );
        Some(column![header, rows].spacing(10).into())
    }

    fn tray_rows<'a>(
        &self,
        label: &str,
        tokens: MenuRowTokens,
        items: impl Iterator<Item = EnzMenuItem<'a, Message>>,
    ) -> Element<'a, Message> {
        container(
            enz_menu()
                .extend_items(items)
                .label(label)
                .id_prefix(ROWS)
                .width(self.control_body_width())
                .inline()
                .row_tokens(tokens)
                .roving_self(true),
        )
        .id(ROWS)
        .into()
    }
}

/// A dot at the top right of what it is stacked on.
pub(crate) fn attention_dot<'a>(
    palette: &enzui_theme::Palette,
    ring: Option<iced::Color>,
) -> Element<'a, Message> {
    let edge = if ring.is_some() { 2.0 } else { 0.0 };
    container(
        container(
            enz_status_dot(StatusKind::Info)
                .size(DOT)
                .tokens(StatusDotTokens::from_palette(palette))
                .decorative(),
        )
        .padding(edge)
        .style(move |_| container::Style {
            background: ring.map(Into::into),
            border: iced::border::rounded(DOT),
            ..Default::default()
        }),
    )
    .width(Length::Fill)
    .align_x(Alignment::End)
    .into()
}
