use super::model::Pane;
use super::*;
use crate::Shell;
use enzui_shell::{compositor::ControlGeometry, notifications::model::Key};
use iced::window;

fn shell() -> Shell {
    let compositor = enzui_shell::compositor::Compositor::new(
        std::path::PathBuf::from("/usr/bin/true"),
        "fixture".into(),
    )
    .unwrap();
    Shell::new(compositor, std::path::PathBuf::from("/")).0
}
#[test]
fn activity_preview_handoff_keeps_the_panel_until_the_pointer_leaves_both_surfaces() {
    use super::model::Content;

    let mut shell = shell();
    shell.desired_settings.activity_status = true;
    let snapshot = enzui_shell::activity::parse(
        br#"{"op":"snapshot","version":1,"generation":"hover","revision":1,"jobs":[{"id":"1:copy","app_id":"org.example.Files","peer_pid":10,"work":{"job":"copy","label":"Copying files","state":"running","visibility":"always"},"outcome":null,"age_ms":0}]}"#,
    )
    .unwrap();
    let _ = shell.activity_message(crate::shell_activity::ActivityMessage::Service(
        enzui_shell::activity::Event::Snapshot(Box::new(snapshot)),
    ));
    let _ = shell.notification_message(Message::ActivityTriggerHover(true));
    let first_dwell = shell.notification.activity.revision;
    let _ = shell.notification_message(Message::ActivityTriggerHover(false));
    let _ = shell.notification_message(Message::ActivityHoverElapsed(first_dwell));
    assert!(!shell.notification.center_opening);

    let _ = shell.notification_message(Message::ActivityTriggerHover(true));
    let _ = shell.notification_message(Message::ActivityHoverElapsed(
        shell.notification.activity.revision,
    ));
    assert_eq!(shell.notification.content, Content::Activity);
    assert!(shell.notification.center_opening && shell.notification.activity.passive);
    assert!(!shell.notification.blocks_toasts());

    let window = window::Id::unique();
    shell.notification.center_opening = false;
    shell.notification.center = Some(Pane {
        window,
        geometry: ControlGeometry {
            width: 350.0,
            height: 150.0,
            output: "fixture".into(),
            attachment: Default::default(),
        },
        visible: true,
        started: true,
    });

    let _ = shell.notification_message(Message::ActivityTriggerHover(false));
    let gap_dismiss = shell.notification.activity.revision;
    shell.notification.activity.trigger_bounds = Some(iced::Rectangle::new(
        iced::Point::ORIGIN,
        iced::Size::new(90.0, 32.0),
    ));
    let _ = shell.notification_message(Message::ActivityHoverElapsed(gap_dismiss));
    let _ = shell.notification_message(Message::ActivityPointerChecked(gap_dismiss, true));
    assert_eq!(shell.activity_panel_window(), Some(window));

    let _ = shell.notification_message(Message::PopupHover(window, true));
    let _ = shell.notification_message(Message::ActivityPointerChecked(gap_dismiss, false));
    assert_eq!(shell.activity_panel_window(), Some(window));

    let key = Key {
        epoch: 1,
        id: 1,
        revision: 1,
    };
    shell
        .notification
        .actions
        .begin(0, window::Id::unique(), key, "default".into())
        .unwrap();
    let _ = shell.notification_message(Message::PopupHover(window, false));
    let dismiss = shell.notification.activity.revision;
    let _ = shell.notification_message(Message::ActivityHoverElapsed(dismiss));
    let _ = shell.notification_message(Message::ActivityPointerChecked(dismiss, false));
    assert!(shell.activity_panel_window().is_none());
    assert!(shell.notification.actions.waiting(&key));
}

#[test]
fn rejected_activity_focus_retries_only_while_the_clicked_panel_is_current() {
    let mut shell = shell();
    shell.notification.content = super::model::Content::Activity;
    shell.notification.center = Some(Pane {
        window: window::Id::unique(),
        geometry: ControlGeometry {
            width: 350.0,
            height: 150.0,
            output: "fixture".into(),
            attachment: Default::default(),
        },
        visible: false,
        started: false,
    });
    let serial = shell.notification.center_serial;
    let rejected = || Message::CenterFocused(serial, 1, Err("not mapped".into()));

    assert_eq!(shell.notification_message(rejected()).units(), 1);
    assert!(shell.notification.error.is_none());
    assert_eq!(
        shell
            .notification_message(Message::RetryActivityFocus(serial, 0))
            .units(),
        1
    );

    shell.notification.activity.passive = true;
    assert_eq!(
        shell
            .notification_message(Message::RetryActivityFocus(serial, 0))
            .units(),
        0
    );

    let _ = shell.close_notifications();
    assert_eq!(
        shell
            .notification_message(Message::RetryActivityFocus(serial, 0))
            .units(),
        0
    );
    assert!(shell.notification.error.is_none());
}
fn pump<M>(
    ui: &mut iced_runtime::user_interface::UserInterface<'_, M, iced::Theme, iced::Renderer>,
    renderer: &mut iced::Renderer,
    cursor: iced::mouse::Cursor,
    events: &[iced::Event],
) -> Vec<M> {
    let mut bus = iced::advanced::shell::Bus::new();
    let _ = ui.update(
        &iced::window::Headless,
        &iced::advanced::graphics::core::shell::Waker::noop(),
        events,
        cursor,
        renderer,
        &mut bus,
    );
    bus.into_iter().collect()
}
#[test]
fn default_only_card_activates_from_keyboard_and_routed_action() {
    use enzui_shell::notifications::{
        card, model::Model, model::Policy, origin::Origin, payload::Draft,
    };
    use iced::advanced::widget::Operation;
    use iced::advanced::widget::operation::{Outcome, focusable::focus_next};
    use iced::keyboard::{self, key::Named};
    use iced_runtime::user_interface::{Cache, UserInterface};

    let shell = shell();
    let draft = Draft::parse((
        "Fixture".into(),
        0,
        String::new(),
        "Default action".into(),
        "Body".into(),
        vec!["default".into(), "Open".into()],
        Default::default(),
        -1,
    ))
    .unwrap();
    let entry = Model::new(1, Policy::default())
        .unwrap()
        .post(
            Origin::fixture("Fixture", 1),
            draft,
            std::time::Instant::now(),
            1,
            false,
        )
        .unwrap()
        .notification
        .unwrap();
    let card_id =
        iced::advanced::widget::Id::from(format!("{}:open", super::state::key_id(entry.key)));
    let palette = shell.tokens().palette;
    let mut renderer = iced::futures::executor::block_on(
        <iced::Renderer as iced::advanced::renderer::Headless>::new(
            iced::advanced::renderer::Settings::default(),
            Some("tiny-skia"),
        ),
    )
    .expect("a headless renderer");
    let mut ui = UserInterface::build(
        shell.notification_card(&entry, card::Surface::Inset, true, &palette),
        iced::Size::new(400.0, 400.0),
        Cache::default(),
        &mut renderer,
    );

    let mut collector = enzui_core::collect::SemanticsCollector::new();
    ui.operate(&renderer, &mut collector);
    assert!(collector.anonymous_actionable().is_empty());
    let card = collector
        .collected()
        .iter()
        .find(|node| node.id.as_ref() == Some(&card_id))
        .expect("the card publishes a routable node");
    assert_eq!(card.semantics.role, enzui_core::semantics::Role::Button);
    assert!(card.semantics.supports_default_action);
    assert_eq!(card.semantics.label.as_deref(), Some("Default action"));

    let activated = |messages: &[crate::Message]| {
        messages
            .iter()
            .filter(|message| {
                matches!(message, crate::Message::Notification(Message::Activate(key)) if *key == entry.key)
            })
            .count()
    };
    let dismiss =
        iced::advanced::widget::Id::from(format!("{}:dismiss", super::state::key_id(entry.key)));
    let center = collector
        .collected()
        .iter()
        .find(|node| node.id.as_ref() == Some(&dismiss))
        .expect("a nested button")
        .bounds
        .center();
    let messages = pump(
        &mut ui,
        &mut renderer,
        iced::mouse::Cursor::Available(center),
        &[
            iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: center }),
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                iced::mouse::Button::Left,
            )),
        ],
    );
    assert_eq!(activated(&messages), 0);
    assert!(messages.iter().any(
        |message| matches!(message, crate::Message::Notification(Message::Dismiss(key)) if *key == entry.key)
    ));
    let mut focus: Box<dyn Operation> = Box::new(focus_next::<()>());
    loop {
        ui.operate(&renderer, focus.as_mut());
        match focus.finish() {
            Outcome::Chain(next) => focus = next,
            _ => break,
        }
    }
    let enter = iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(Named::Enter),
        modified_key: keyboard::Key::Named(Named::Enter),
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::default(),
        text: None,
        repeat: false,
    });
    assert_eq!(
        activated(&pump(
            &mut ui,
            &mut renderer,
            iced::mouse::Cursor::Unavailable,
            &[enter]
        )),
        1
    );

    let mut routed = enzui_widgets::activation::activate(card_id);
    ui.operate(&renderer, &mut routed);
    assert!(routed.armed());
    let redraw = iced::Event::Window(iced::window::Event::RedrawRequested(
        std::time::Instant::now(),
    ));
    assert_eq!(
        activated(&pump(
            &mut ui,
            &mut renderer,
            iced::mouse::Cursor::Unavailable,
            &[redraw]
        )),
        1
    );
}
