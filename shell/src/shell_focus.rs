use super::{Message, Shell};
use iced::{Task, window};
use std::time::Duration;

/// How long an opened panel waits for the keyboard focus that reveals it.
const FOCUS_WAIT: Duration = Duration::from_millis(150);

/// Stands in for keyboard focus events, which never come on a seat without a keyboard.
#[derive(Debug, Default)]
pub(crate) struct State {
    focused: Option<window::Id>,
    unfocused: Option<window::Id>,
}

impl Shell {
    /// The class of a panel that shows itself, or closes, on a change of keyboard focus.
    fn focus_panel_class(&self, id: window::Id) -> Option<&'static str> {
        let panels = [
            (self.assistant.owns_panel(id), "dev.enzim.AssistantPanel"),
            (
                self.notification.owns_center(id) && !self.notification.passive_activity(id),
                "dev.enzim.NotificationCenter",
            ),
            (self.plugin.owns_window(id), "dev.enzim.PluginPanel"),
            (self.overview == Some(id), "dev.enzim.WorkspaceOverview"),
            (self.launcher == Some(id), "dev.enzim.Launcher"),
            (self.emoji.owns(id), "dev.enzim.EmojiPicker"),
            (self.writing.owns(id), "dev.enzim.WritingTools"),
            (
                self.shortcut_overlay.window == Some(id),
                "dev.enzim.Shortcuts",
            ),
        ];
        panels
            .into_iter()
            .find_map(|(owned, class)| owned.then_some(class))
    }

    pub(crate) fn observe_panel_focus(&mut self, message: &Message) -> Task<Message> {
        match message {
            Message::Opened(id) if self.focus_panel_class(*id).is_some() => {
                let id = *id;
                Task::perform(tokio::time::sleep(FOCUS_WAIT), move |()| {
                    Message::PanelFocusDue(id)
                })
            }
            Message::Window(id, window::Event::Focused) => {
                self.panel_focus.focused = Some(*id);
                self.end_panel_watch(*id)
            }
            Message::Window(id, window::Event::Closed) => {
                self.panel_focus.focused.take_if(|focused| focused == id);
                self.end_panel_watch(*id)
            }
            _ => Task::none(),
        }
    }

    fn end_panel_watch(&mut self, id: window::Id) -> Task<Message> {
        match self.panel_focus.unfocused.take_if(|open| *open == id) {
            Some(_) => self.watch_panel_leave(None),
            None => Task::none(),
        }
    }

    pub(crate) fn panel_focus_due(&mut self, id: window::Id) -> Task<Message> {
        let state = &self.panel_focus;
        if state.focused == Some(id) || state.unfocused == Some(id) {
            return Task::none();
        }
        let Some(class) = self.focus_panel_class(id) else {
            return Task::none();
        };
        self.panel_focus.unfocused = Some(id);
        Task::batch([
            self.update_windows(Message::Window(id, window::Event::Focused)),
            self.watch_panel_leave(Some(class)),
        ])
    }

    fn watch_panel_leave(&self, class: Option<&'static str>) -> Task<Message> {
        let compositor = self.compositor.clone();
        Task::future(async move {
            if let Err(error) = compositor.watch_panel_leave(class).await {
                eprintln!("enzimos-shell: panel without keyboard focus: {error}");
            }
        })
        .discard()
    }

    /// The user pressed or went to something outside the panel shown without focus, or
    /// pressed where the Assistant panel keeps the focus.
    pub(crate) fn panel_left(&mut self) -> Task<Message> {
        let assistant = self.assistant.panel.as_ref().map(|pane| pane.window);
        let Some(id) = self.panel_focus.unfocused.or(assistant) else {
            return Task::none();
        };
        if !self.assistant.owns_panel(id) {
            return self.update_windows(Message::Window(id, window::Event::Unfocused));
        }
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.panel_left_at("dev.enzim.AssistantPanel").await },
            move |press| Message::AssistantLeft(id, press),
        )
    }

    /// The Assistant's window is larger than the panel it draws.
    pub(crate) fn assistant_left(
        &mut self,
        id: window::Id,
        press: Option<(f64, f64)>,
    ) -> Task<Message> {
        let outside = press.is_some_and(|(x, y)| {
            self.surface_inputs
                .get(&id)
                .is_some_and(|input| !input.contains(x, y))
        });
        if outside && self.assistant.owns_panel(id) && self.assistant_closes_on_blur() {
            self.close_assistant()
        } else {
            Task::none()
        }
    }
}

#[cfg(test)]
#[test]
fn panels_show_and_close_without_keyboard_focus() {
    let mut shell = crate::shell_tests::controls_shell();
    let id = window::Id::unique();
    shell.overview = Some(id);
    let _ = shell.update(Message::PanelFocusDue(id));
    assert!(shell.overview_visible);

    // With a keyboard, the focus events alone decide, even when they come late.
    let id = window::Id::unique();
    shell.shortcut_overlay.window = Some(id);
    let _ = shell.update(Message::PanelFocusDue(id));
    let _ = shell.update(Message::Window(id, window::Event::Focused));
    let _ = shell.panel_left();
    assert!(shell.shortcut_overlay.window.is_some());

    let id = window::Id::unique();
    shell.shortcut_overlay.window = Some(id);
    let _ = shell.update(Message::PanelFocusDue(id));
    let _ = shell.panel_left();
    assert!(shell.shortcut_overlay.window.is_none());
}
