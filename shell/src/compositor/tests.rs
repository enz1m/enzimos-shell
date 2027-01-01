use std::path::PathBuf;
use std::time::Duration;

use super::*;

#[tokio::test]
async fn compositor_async_behaviour() {
    {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("hyprctl");
        crate::test_files::write_executable(
            &executable,
            "#!/bin/sh\necho PRIVATE_SENTINEL >&2\nexit 1\n",
            0o700,
        );
        let compositor = Compositor::new(executable, "nested-test".into()).unwrap();
        let error = compositor.request(&["locked"]).await.unwrap_err();
        assert!(!error.contains("PRIVATE_SENTINEL"));
    }
    for (scale, landscape, portrait) in [
        (1.25, 1366.0, 854.0),
        (1.5, 1139.0, 711.0),
        (1.75, 976.0, 610.0),
        (2.0, 854.0, 534.0),
    ] {
        for (width, height, expected) in [(1708, 1067, landscape), (1067, 1708, portrait)] {
            let output = serde_json::json!({"width":width,"height":height,"scale":scale});
            assert_eq!(desktops::bar_width(&output).unwrap(), expected);
        }
    }
    let output = serde_json::json!({"width":2880,"height":1800,"scale":1.75});
    assert_eq!(desktops::bar_width(&output).unwrap(), 1646.0);
    {
        let compositor =
            Compositor::new(PathBuf::from("/usr/bin/true"), "nested-test".into()).unwrap();
        assert!(compositor.open_terminal().await.is_err());
        assert!(compositor.focus_notification_center().await.is_err());
        assert!(compositor.switch_workspace(2).await.is_err());
        assert!(Compositor::new(PathBuf::from("hyprctl"), "nested-test".into()).is_err());
        assert!(
            Compositor::new(PathBuf::from("/usr/bin/true"), "../other-instance".into()).is_err()
        );
    }
    {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("hyprctl");
        crate::test_files::write_executable(&executable, "#!/bin/sh\nexec sleep 30\n", 0o700);
        let compositor = Compositor::new(executable, "nested-test".into()).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(
            compositor.open_terminal().await,
            Err("Compositor did not respond".into())
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }
    {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("hyprctl");
        let record = directory.path().join("requests");
        crate::test_files::write_executable(
            &executable,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$3\" in -j) printf '{{\"id\":3}}';; --batch) printf false;; eval) printf ok;; esac\n",
                record.display()
            ),
            0o700,
        );
        let compositor = Compositor::new(executable.clone(), "nested-test".into()).unwrap();
        assert_eq!(compositor.switch_workspace(3).await.unwrap().workspace, 3);
        compositor.open_terminal().await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            "-i nested-test eval return hl.dispatch(hl.dsp.focus({workspace=3}))\n-i nested-test -j activeworkspace\n-i nested-test --batch repl return tostring(enzui_desktop_tiling_at and enzui_desktop_tiling_at(3) or (enzui_desktop_tiling_at == nil and enzui_desktop.tiling == true))\n-i nested-test -j devices\n-i nested-test eval return hl.dispatch(hl.dsp.exec_cmd('exec \"${ENZUI_TERMINAL:-foot}\"'))\n"
        );
        let active = directory.path().join("active-window");
        crate::test_files::write_executable(&executable, format!(
            "#!/bin/sh\ncase \"$4\" in activewindow) cat '{}';; clients) printf '[{{\"pid\":42,\"mapped\":true,\"xdgTag\":\"origin\"}}]';; esac\n", active.display()
        ), 0o700);
        std::fs::write(&active, "invalid window response").unwrap();
        assert!(
            compositor.activity_windows().await.is_err(),
            "malformed focus cannot mean no focused window"
        );
        std::fs::write(&active, "[]").unwrap();
        assert!(
            compositor.activity_windows().await.is_err(),
            "a non-object is not an active-window observation"
        );
        std::fs::write(&active, r#"{"pid":42,"xdgTag":"origin"}"#).unwrap();
        let windows = compositor.activity_windows().await.unwrap();
        assert_eq!(windows.active, Some((42, Some("origin".into()))));
        assert_eq!(windows.tagged, vec![(42, "origin".into())]);
        assert!(compositor.switch_workspace(0).await.is_err());
        // A close completion must not steal focus from a popup opened meanwhile.
        crate::test_files::write_executable(&executable, "#!/bin/sh\ncase \"$4\" in activewindow) printf '%s' '{\"class\":\"dev.enzim.ControlCenter\",\"mapped\":true,\"visible\":true}';; *) exit 71;; esac\n", 0o700);
        compositor.return_focus_to_app().await.unwrap();
        assert!(Compositor::new(executable, "".into()).is_err());
    }
}

#[tokio::test]
async fn initialize_desktop_recovers_before_tracking_moves() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("control");
    crate::test_files::write_executable(
        &script,
        r#"#!/bin/sh
cd "$(dirname "$0")" || exit 1
if [ "$3" = "-j" ]; then
    if [ ! -e queried ]; then touch queried; exit 1; fi
    if [ -e moved ]; then echo '[{"name":"second"}]'; else echo '[{"name":"first"}]'; fi
else
    if [ ! -e tried ]; then touch tried; exit 1; fi
    echo ok
fi
"#,
    0o700,
);
    let compositor = Compositor::new(script, "nested-test".into()).unwrap();
    assert_eq!(compositor.initialize_desktop().await.unwrap(), "first");
    std::fs::write(dir.path().join("moved"), "").unwrap();
    assert_eq!(compositor.primary_change().await, OutputChange::Moved);
}

#[test]
fn assistant_keeps_its_frame_join_while_there_is_room_beside_the_dock() {
    use crate::settings::{AssistantCorner, BarEdge, Metrics};
    use iced::{Rectangle, Size};

    let screen = Size::new(1440.0, 900.0);
    for corner in AssistantCorner::ALL {
        let layout = |inset| {
            let around = Surroundings {
                metrics: Metrics {
                    frame: 10,
                    radius: 26,
                    ..Metrics::default()
                },
                bar: if corner.bottom() {
                    BarEdge::Top
                } else {
                    BarEdge::Bottom
                },
                sides: (10.0, 10.0),
                dock: Some(Dock {
                    body: Rectangle {
                        x: inset,
                        y: if corner.bottom() { 840.0 } else { 10.0 },
                        width: screen.width - 2.0 * inset,
                        height: 50.0,
                    },
                    vertical: false,
                }),
                talk: true,
            };
            assert!(trigger_layout(screen, &around, corner).joined);
            panel_layout(
                screen,
                &around,
                Spot::Corner {
                    corner,
                    full: false,
                },
            )
            .unwrap()
        };
        let panel = layout(404.0);
        assert!(panel.tall);
        assert_eq!(panel.body.width, 360.0 + 26.0);
        assert!(matches!(
            layout(403.0).attachment,
            crate::reveal::Attachment::Island { .. }
        ));
    }
}

#[tokio::test]
async fn assistant_panel_placement_sets_rule_geometry_and_checks_map() {
    use crate::settings::{AssistantCorner, BarEdge, Metrics};
    use iced::Size;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("hyprctl");
    let record = dir.path().join("requests");
    crate::test_files::write_executable(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$3\" in -j) printf '[{{\"name\":\"eDP-1\",\"width\":2880,\"height\":1800,\"scale\":1.75,\"x\":0,\"y\":0,\"focused\":true}}]';; eval) printf ok;; esac\n",
            record.display()
        ),
        0o700,
    );
    let compositor = Compositor::new(script, "nested-test".into()).unwrap();
    let around = Surroundings {
        metrics: Metrics::default(),
        bar: BarEdge::Top,
        sides: (8.0, 8.0),
        dock: None,
        talk: true,
    };
    let spot = Spot::Corner {
        corner: AssistantCorner::BottomRight,
        full: true,
    };
    let window = panel_layout(Size::new(1646.0, 1029.0), &around, spot)
        .unwrap()
        .window;
    let expected_move = format!(
        "move=\"{} {}\"",
        window.x.round() as i32,
        window.y.round() as i32
    );
    let expected_size = format!(
        "size=\"{} {}\"",
        window.width.round() as i32,
        window.height.round() as i32
    );

    for mapped in [false, true] {
        compositor
            .place_assistant_panel(around, spot, mapped)
            .await
            .unwrap();
    }

    let evals: Vec<String> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .filter(|line| line.contains(" eval "))
        .map(str::to_owned)
        .collect();
    assert_eq!(evals.len(), 2);
    for eval in &evals {
        assert!(eval.contains("name=\"desktop-assistant-panel\""), "{eval}");
        assert!(eval.contains(&expected_move), "{eval}");
        assert!(eval.contains(&expected_size), "{eval}");
    }
    assert!(evals[0].contains("if false and not sized then error('not mapped') end"));
    assert!(evals[1].contains("if true and not sized then error('not mapped') end"));
}

#[test]
fn the_corner_button_stays_clear_of_the_dock() {
    use crate::settings::{AssistantCorner, BarEdge, Metrics};
    use iced::{Point, Rectangle, Size};

    let screen = Size::new(1646.0, 1029.0);
    let mut around = Surroundings {
        metrics: Metrics::default(),
        bar: BarEdge::Top,
        sides: (8.0, 8.0),
        dock: None,
        talk: true,
    };
    let corner = AssistantCorner::BottomRight;
    assert!(trigger_layout(screen, &around, corner).joined);
    for (body, vertical) in [
        (Rectangle::new(Point::new(1566.0, 60.0), Size::new(72.0, 940.0)), true),
        (Rectangle::new(Point::new(40.0, 949.0), Size::new(1566.0, 72.0)), false),
    ] {
        around.dock = Some(Dock { body, vertical });
        let layout = trigger_layout(screen, &around, corner);
        assert!(!layout.joined);
        assert!(!layout.rest.intersects(&body));
    }
}

#[test]
fn control_height_stays_even_within_the_work_area() {
    assert_eq!(policy::control_height(301.0, 401.0), 302.0);
    assert_eq!(policy::control_height(401.0, 401.0), 400.0);
    assert_eq!(policy::control_height(501.0, 400.0), 400.0);
}
