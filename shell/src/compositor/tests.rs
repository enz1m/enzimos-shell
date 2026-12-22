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

#[tokio::test]
async fn assistant_panel_placement_sets_rule_geometry_and_checks_map() {
    use crate::settings::{AssistantCorner, BarEdge, MAX_ASSISTANT_WIDTH, Metrics};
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
    let metrics = Metrics::default();
    let bar = BarEdge::Top;
    let corner = AssistantCorner::BottomRight;
    let (rect, attachment) = panel_layout(
        Size::new(1646.0, 1029.0),
        metrics,
        bar,
        corner,
        Size::new(MAX_ASSISTANT_WIDTH.into(), 720.0),
    )
    .unwrap();
    let (x, y, w, h) = policy::shadowed(
        rect.x,
        f64::from(rect.y),
        rect.width,
        rect.height,
        corner.bottom(),
        attachment,
    );
    let expected_move = format!("move=\"{} {}\"", x.round() as i32, y.round() as i32);
    let expected_size = format!("size=\"{} {}\"", w.round() as i32, h.round() as i32);

    compositor
        .prepare_assistant_panel(metrics, bar, corner)
        .await
        .unwrap();
    compositor
        .move_assistant_panel(metrics, bar, corner)
        .await
        .unwrap();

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
