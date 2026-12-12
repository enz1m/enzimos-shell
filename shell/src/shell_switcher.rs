use super::{Message, Shell, window_settings};
use enzui_core::semantics::Live;
use enzui_shell::commands::Command;
use enzui_shell::search::compositor::{SwitchEntry, SwitcherSnapshot};
use enzui_shell::tr;
use enzui_widgets::{
    icon::enz_icon,
    listbox_shape::{listbox, listbox_option},
    semantics_container::SemanticsContainer,
    text::enz_text,
};
use iced::widget::{column, container, row};
use iced::{Element, Length, Task, window};

const TILE: f32 = 112.0;
const SHADOW_ROOM: f32 = 24.0;

#[derive(Clone, Debug, Default)]
pub(crate) struct Switcher {
    entries: Vec<SwitchEntry>,
    selected: usize,
    revision: u64,
    epoch: u64,
    session: Option<u64>,
    reading: bool,
    reread: bool,
    window: Option<window::Id>,
}

#[derive(Clone, Debug)]
pub(crate) enum SwitcherMessage {
    Loaded(u64, Result<SwitcherSnapshot, String>),
    Pick(u64, usize),
    Focused(Result<(), String>),
}

fn visible_entries(count: usize, selected: usize) -> std::ops::Range<usize> {
    let length = count.min(10);
    let start = selected
        .saturating_sub(length / 2)
        .min(count.saturating_sub(length));
    start..start + length
}

impl Shell {
    pub(crate) fn switcher_command(&mut self, command: Command) -> Task<Message> {
        if command == Command::SwitchState {
            return self.refresh_switcher();
        }
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.switcher_action(command).await },
            |result| Message::Switcher(SwitcherMessage::Focused(result)),
        )
    }
    fn refresh_switcher(&mut self) -> Task<Message> {
        if self.switcher.reading {
            self.switcher.reread = true;
            return Task::none();
        }
        self.switcher.reading = true;
        self.switcher.epoch = self.switcher.epoch.wrapping_add(1);
        let epoch = self.switcher.epoch;
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.switcher_snapshot().await },
            move |result| Message::Switcher(SwitcherMessage::Loaded(epoch, result)),
        )
    }
    fn close_switcher(&mut self) -> Task<Message> {
        self.switcher.session = None;
        self.switcher.entries.clear();
        self.switcher
            .window
            .take()
            .map_or_else(Task::none, window::close)
    }
    pub(crate) fn switcher_message(&mut self, message: SwitcherMessage) -> Task<Message> {
        match message {
            SwitcherMessage::Loaded(epoch, result) if epoch == self.switcher.epoch => {
                self.switcher.reading = false;
                if std::mem::take(&mut self.switcher.reread) {
                    return self.refresh_switcher();
                }
                let Ok(state) = result else {
                    return self.close_switcher();
                };
                if state.revision < self.switcher.revision {
                    return Task::none();
                }
                self.switcher.revision = state.revision;
                let Some(session) = state.session else {
                    return self.close_switcher();
                };
                let close = if self.switcher.session != Some(session) {
                    self.close_switcher()
                } else {
                    Task::none()
                };
                self.switcher.session = Some(session);
                self.switcher.entries = state.entries;
                self.switcher.selected = state.selected;
                if self.switcher.entries.len() < 2 || self.switcher.window.is_some() {
                    return close;
                }
                let (id, open) = window::open(window_settings(
                    "dev.enzui.Switcher",
                    state.size.width,
                    state.size.height,
                ));
                self.switcher.window = Some(id);
                close.chain(open.map(Message::Opened))
            }
            SwitcherMessage::Loaded(..) => Task::none(),
            SwitcherMessage::Pick(revision, index)
                if self.switcher.session.is_some()
                    && revision == self.switcher.revision
                    && index < self.switcher.entries.len() =>
            {
                let compositor = self.compositor.clone();
                Task::perform(
                    async move { compositor.switcher_pick(revision, index).await },
                    |result| Message::Switcher(SwitcherMessage::Focused(result)),
                )
            }
            SwitcherMessage::Pick(..) => Task::none(),
            SwitcherMessage::Focused(result) => {
                if let Err(error) = result {
                    self.notice = Some(error);
                }
                self.refresh_switcher()
            }
        }
    }
    pub(crate) fn owns_switcher(&self, id: window::Id) -> bool {
        self.switcher.window == Some(id)
    }
    pub(crate) fn switcher_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        if self.switcher.window != Some(id) {
            return None;
        }
        let palette = self.window_tokens(Some(id)).palette;
        let accent = palette.accent;
        let visible = visible_entries(self.switcher.entries.len(), self.switcher.selected);
        let total = self.switcher.entries.len();
        let mut announcement = enzui_shell::i18n::tr("shell-switch-windows").to_string();
        let tiles: Vec<Element<'_, Message>> = self.switcher.entries.iter().enumerate().skip(visible.start).take(visible.len()).map(|(index, entry)| {
            let selected = index == self.switcher.selected;
            let icon: Element<'_, Message> = match &entry.image {
                Some(path) if path.extension().is_some_and(|e| e == "svg") => iced::widget::svg(iced::widget::svg::Handle::from_path(path)).width(48.0).height(48.0).into(),
                Some(path) => iced::widget::image(path.clone()).width(48.0).height(48.0).into(),
                None => enz_icon("app-window").size(40.0).into_element(),
            };
            // Tiles name the app; the selected window's own title is the caption below the row.
            let label = enzui_shell::search::catalogue::app_identity(&entry.class)
                .0
                .unwrap_or_else(|| if entry.title.is_empty() { entry.class.clone() } else { entry.title.clone() });
            let tile = container(column![container(icon).center_x(Length::Fill), enz_text(label.clone()).size_px(enzui_theme::text_scale::effective().apply_px(12.0)).single_line_elided().into_element()].spacing(8).align_x(iced::Alignment::Center))
                .padding(10).width(TILE).style(move |_| container::Style {
                    background: selected.then(|| iced::Color { a: 0.25, ..accent }.into()),
                    border: iced::Border { radius: 14.0.into(), width: if selected { 2.0 } else { 0.0 }, color: accent },
                    ..Default::default()
                });
            let name = if entry.title.is_empty() {
                label
            } else if entry.title.contains(&label) {
                entry.title.clone()
            } else {
                format!("{label} — {}", entry.title)
            };
            if selected {
                announcement = tr!("shell-of-3", "arg0" => name.clone(), "arg1" => (index + 1).to_string(), "arg2" => total.to_string());
            }
            let id = enzui_core::identity::derive_id("switcher", &entry.target.stable_id);
            let action = enzui_widgets::clickable::enz_clickable(
                tile, Message::Switcher(SwitcherMessage::Pick(self.switcher.revision, index)),
            ).aria_label(name.clone()).id(id.clone()).into_element();
            // The compositor keeps keyboard focus on the previous window.
            // Announce only the current choice, even when the visible strip scrolls.
            SemanticsContainer::leaf(
                action,
                listbox_option(name, selected, index + 1, total)
                    .default_action()
                    .live(Some(Live::Off)),
            ).id(id).into()
        }).collect();
        let caption = self
            .switcher
            .entries
            .get(self.switcher.selected)
            .and_then(|entry| {
                let name = enzui_shell::search::catalogue::app_identity(&entry.class).0;
                // The tile already identifies the app, so omit the app suffix from the caption.
                let title = entry
                    .title
                    .split_once(" — ")
                    .map_or(entry.title.as_str(), |(document, _)| document);
                (!title.is_empty() && name.as_deref() != Some(title)).then(|| title.to_owned())
            });
        let choices = SemanticsContainer::new(
            row(tiles).spacing(8).align_y(iced::Alignment::Center),
            listbox(announcement).live(Some(Live::Polite)),
        )
        .id("switcher-choices".into());
        let mut content = column![choices].spacing(6).align_x(iced::Alignment::Center);
        if let Some(caption) = caption {
            const CAPTION: f32 = 240.0;
            let count = visible.len() as f32;
            let row_width = count * TILE + (count - 1.0).max(0.0) * 8.0;
            let centre = (self.switcher.selected.saturating_sub(visible.start)) as f32
                * (TILE + 8.0)
                + TILE / 2.0;
            let width = CAPTION.min(row_width);
            let left = (centre - width / 2.0).clamp(0.0, (row_width - width).max(0.0));
            content = content.push(
                container(
                    container(
                        enz_text(caption)
                            .size_px(enzui_theme::text_scale::effective().apply_px(12.0))
                            .muted_on(palette.surface)
                            .single_line_elided()
                            .into_element(),
                    )
                    .center_x(Length::Fixed(width)),
                )
                .padding(iced::Padding::default().left(left))
                .width(Length::Fixed(row_width)),
            );
        }
        let body = container(content)
            .center(Length::Fill)
            .style(move |_| container::Style {
                text_color: Some(palette.text),
                ..Default::default()
            });
        Some(self.transient_glass_lifted(id, body, 22.0, SHADOW_ROOM))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzui_core::semantics::Role;
    use enzui_shell::search::WindowTarget;
    use iced_runtime::user_interface::{Cache, UserInterface};

    #[test]
    fn switcher_announces_only_the_selected_window_and_keeps_actions() {
        let compositor =
            enzui_shell::compositor::Compositor::new("/usr/bin/true".into(), "fixture".into())
                .unwrap();
        let mut shell = Shell::new(compositor, "/".into()).0;
        let id = window::Id::unique();
        shell.switcher.window = Some(id);
        shell.switcher.entries = (0..12)
            .map(|i| SwitchEntry {
                title: format!("Document {i}"),
                class: "editor".into(),
                image: None,
                target: WindowTarget {
                    address: format!("0x{i:x}"),
                    stable_id: format!("{i:x}"),
                    pid: 1,
                    start: 1,
                    sidebar: None,
                },
            })
            .collect();
        let mut renderer = iced::futures::executor::block_on(
            <iced::Renderer as iced::advanced::renderer::Headless>::new(
                iced::advanced::renderer::Settings::default(),
                Some("tiny-skia"),
            ),
        )
        .unwrap();
        for selected in [0, 11] {
            shell.switcher.selected = selected;
            let mut ui = UserInterface::build(
                shell.switcher_view(id).unwrap(),
                iced::Size::new(1400.0, 240.0),
                Cache::default(),
                &mut renderer,
            );
            let mut collector = enzui_core::collect::SemanticsCollector::new();
            ui.operate(&renderer, &mut collector);
            let nodes = collector.collected();
            let live: Vec<_> = nodes
                .iter()
                .filter(|n| n.semantics.live == Some(Live::Polite))
                .collect();
            assert_eq!(live.len(), 1);
            let title = format!("Document {selected}");
            assert!(live[0].semantics.label.as_ref().unwrap().contains(&title));
            let options: Vec<_> = nodes
                .iter()
                .filter(|n| n.semantics.role == Role::ListBoxOption)
                .collect();
            assert_eq!(options.len(), 10);
            assert!(options.iter().all(|n| n.id.is_some()
                && n.semantics.supports_default_action
                && n.semantics.live == Some(Live::Off)));
            let active: Vec<_> = options
                .iter()
                .filter(|n| n.semantics.selected == Some(true))
                .collect();
            assert_eq!(active.len(), 1);
            assert!(active[0].semantics.label.as_ref().unwrap().contains(&title));
            let position = active[0].semantics.set_position.as_ref().unwrap();
            assert_eq!((position.index, position.count), (selected + 1, 12));
        }
    }
}
