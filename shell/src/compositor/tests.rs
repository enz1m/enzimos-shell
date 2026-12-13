use std::path::PathBuf;
use std::time::Duration;

use super::*;

use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn compositor_async_behaviour() {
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
        std::fs::write(&executable, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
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
        std::fs::write(&executable, format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$3\" in -j) printf '{{\"id\":3}}';; --batch) printf false;; eval) printf ok;; esac\n", record.display()
            )).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let compositor = Compositor::new(executable.clone(), "nested-test".into()).unwrap();
        assert_eq!(compositor.switch_workspace(3).await.unwrap().workspace, 3);
        compositor.open_terminal().await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            "-i nested-test eval return hl.dispatch(hl.dsp.focus({workspace=3}))\n-i nested-test -j activeworkspace\n-i nested-test --batch repl return tostring(enzui_desktop_tiling_at and enzui_desktop_tiling_at(3) or (enzui_desktop_tiling_at == nil and enzui_desktop.tiling == true))\n-i nested-test -j devices\n-i nested-test eval return hl.dispatch(hl.dsp.exec_cmd('exec \"${ENZUI_TERMINAL:-foot}\"'))\n"
        );
        let active = directory.path().join("active-window");
        std::fs::write(&executable, format!(
            "#!/bin/sh\ncase \"$4\" in activewindow) cat '{}';; clients) printf '[{{\"pid\":42,\"mapped\":true,\"xdgTag\":\"origin\"}}]';; esac\n", active.display()
        )).unwrap();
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
        std::fs::write(&executable, "#!/bin/sh\ncase \"$4\" in activewindow) printf '%s' '{\"class\":\"dev.enzui.ControlCenter\",\"mapped\":true,\"visible\":true}';; *) exit 71;; esac\n").unwrap();
        compositor.return_focus_to_app().await.unwrap();
        assert!(Compositor::new(executable, "".into()).is_err());
    }
}

/// Runs the compositor's corner hit test under a stand-in `hl` and returns the
/// contact each pointer or touch sample reports, starting from outside.
fn corner_contacts(setup: &str, samples: &[(&str, f64, f64, bool)]) -> Option<Vec<String>> {
    let mut script = String::from(
        r#"
local events, hook = {}, nil
local desk1, desk2 = {id=1}, {id=2}
workspaces = {["eDP-1"] = desk1, ["DP-1"] = desk2}
windows = {}
local function window(class, pid, mode, workspace)
    return {class=class, pid=pid, fullscreen=mode, workspace=workspace, mapped=true, hidden=false, pinned=false}
end
local monitors = {
    ["eDP-1"] = {x=0, y=0, width=2560, height=1600, scale=2, transform=0, enabled=true},
    ["DP-1"] = {x=1280, y=0, width=3840, height=2160, scale=1.5, transform=0, enabled=true},
}
hl = {
    dsp = {event = function(e) return e end},
    dispatch = function(e) events[#events + 1] = e end,
    get_monitor = function(name) return monitors[name] end,
    get_active_workspace = function(name) return workspaces[name] end,
    get_windows = function() return windows end,
    get_cursor_pos = function() return {x=600, y=400} end,
    on = function(_, f) hook = f; return 1 end,
}
"#,
    );
    script.push_str(include_str!("../../../config/output-size.lua"));
    script.push_str(include_str!("../../../config/edge-reveal.lua"));
    script.push_str(setup);
    script.push('\n');
    for (output, dx, dy, touch) in samples {
        // Distances are measured from the output's bottom-right pixel.
        let (right, bottom) = match *output {
            "eDP-1" => (1279.0, 799.0),
            _ => (1280.0 + 2559.0, 1439.0),
        };
        use std::fmt::Write as _;
        let _ = writeln!(
            script,
            "hook(600, 400, false); events = {{}}; hook({}, {}, {touch}); print(table.concat(events, ','))",
            right - dx,
            bottom - dy,
        );
    }
    let Ok(mut child) = std::process::Command::new("lua")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
    else {
        eprintln!("skipping the corner hit test: no Lua interpreter");
        return None;
    };
    use std::io::Write;
    let mut stdin = child.stdin.take()?;
    stdin
        .write_all(script.as_bytes())
        .expect("Lua reads the script");
    drop(stdin);
    let output = child.wait_with_output().expect("Lua exits");
    assert!(output.status.success());
    Some(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect(),
    )
}
