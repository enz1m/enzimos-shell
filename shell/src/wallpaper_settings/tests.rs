use super::gallery::{Gallery, merge_galleries, parse_gallery, parse_live_scenes, run_child};
use std::{path::Path, time::Duration};

#[tokio::test]
async fn wallpaper_settings_behaviour() {
    // Wallpaper settings behaviour.
    {
        // Gallery rejects duplicate ids and foreign cache paths.
        {
            let cache = Path::new("/owned/thumbs");
            let entry = serde_json::json!({"id":"a".repeat(64),"digest":"b".repeat(64),"source":"/owned/image.jpg","thumbnail":format!("/owned/thumbs/{}.png","b".repeat(64)),"title":"Image"});
            let packet = |entries| {
                serde_json::to_vec(
                    &serde_json::json!({"entries":entries,"truncated":false,"skipped":0}),
                )
                .unwrap()
            };
            assert!(parse_gallery(&packet(vec![entry.clone()]), cache).is_ok());
            assert!(parse_gallery(&packet(vec![entry.clone(), entry.clone()]), cache).is_err());
            let mut bad = entry;
            bad["thumbnail"] = "/elsewhere/a.png".into();
            assert!(parse_gallery(&packet(vec![bad]), cache).is_err());
        }
        // Live scene lists are bounded and previews stay inside their scene.
        {
            let scenes = Path::new("/opt/enzui/enzwall/scenes");
            let good = br#"[{"id":"aurora","name":"Aurora","description":"x","animated":true,"parallax":true,"preview":"/opt/enzui/enzwall/scenes/aurora/preview.png"},{"id":"still","name":"Still","preview":null}]"#;
            let list = parse_live_scenes(good, scenes).unwrap();
            assert_eq!(list.len(), 2);
            assert!(list[0].animated && !list[1].animated);
            for bad in [
                br#"[{"id":"aurora","name":"A","preview":"/tmp/aurora/preview.png"}]"#.as_slice(),
                br#"[{"id":"Aurora","name":"A","preview":null}]"#.as_slice(),
                br#"[{"id":"a","name":"A","preview":null},{"id":"a","name":"B","preview":null}]"#
                    .as_slice(),
                br#"[{"id":"a","name":"A\nB","preview":null}]"#.as_slice(),
                b"not json".as_slice(),
            ] {
                assert!(parse_live_scenes(bad, scenes).is_err());
            }
        }
    }

    let (sender, receiver) = tokio::sync::watch::channel(false);
    sender.send(true).unwrap();
    let mut command = tokio::process::Command::new("/usr/bin/python3");
    command.args(["-c", "import time; time.sleep(5)"]);
    assert_eq!(
        run_child(command, vec![], receiver, Duration::from_secs(3), 8192)
            .await
            .unwrap_err(),
        "Image operation canceled"
    );
}

#[test]
fn live_preview_coalesces_changes_and_discards_stale_results() {
    use super::preview::{LivePreview, PreviewVisual, State};
    use enzui_shell::desktop_preferences::{Wallpaper, WallpaperKind};

    let preferences = Wallpaper {
        kind: WallpaperKind::Live,
        scene: Some("bauhaus".into()),
        ..Wallpaper::default()
    };
    let state = State::default();
    let key = |minute| {
        state
            .live_preview_key(&preferences, Path::new("/desktop"), minute)
            .expect("live scene key")
    };
    let old = key(10);
    let new = key(11);
    let mut preview = LivePreview::default();
    assert!(preview.start(&old));
    assert!(!preview.start(&new));
    assert!(!preview.finish(&old, Some(&new)));
    assert!(preview.start(&new));
    assert!(preview.finish(&new, Some(&new)));
    preview.remember(new.clone(), PreviewVisual::Image("preview.png".into()));
    assert!(!preview.start(&new));
    assert!(preview.start(&key(12)));
    assert!(!preview.finish(&key(12), None));
}

#[test]
fn included_pictures_come_first_and_are_not_repeated_from_the_users_folder() {
    let cache = Path::new("/owned/thumbs");
    let gallery = |entries: Vec<(char, char, &str)>| -> Gallery {
        let entries: Vec<_> = entries
            .into_iter()
            .map(|(id, digest, source)| serde_json::json!({"id":id.to_string().repeat(64),"digest":digest.to_string().repeat(64),"source":source,"thumbnail":format!("/owned/thumbs/{}.png",digest.to_string().repeat(64)),"title":source}))
            .collect();
        let packet = serde_json::json!({"entries":entries,"truncated":false,"skipped":2});
        parse_gallery(&serde_json::to_vec(&packet).unwrap(), cache).unwrap()
    };
    let merged = merge_galleries(
        gallery(vec![('a', '1', "/desktop/assets/wallpapers/one.jpg")]),
        gallery(vec![
            ('b', '1', "/home/me/Pictures/Wallpapers/copy-of-one.jpg"),
            ('c', '2', "/home/me/Pictures/Wallpapers/mine.png"),
        ]),
    );
    let shown: Vec<_> = merged
        .entries
        .iter()
        .map(|entry| (entry.source.as_str(), entry.included))
        .collect();
    assert_eq!(
        shown,
        [
            ("/desktop/assets/wallpapers/one.jpg", true),
            ("/home/me/Pictures/Wallpapers/mine.png", false),
        ]
    );
    // Skipped files are reported for the user's folder only.
    assert_eq!(merged.skipped, 2);
}

#[test]
fn unset_and_former_default_wallpapers_show_the_default_live_scene() {
    use super::gallery::LiveScene;
    use super::preview::{PreviewVisual, State};
    use enzui_shell::desktop_preferences::{DEFAULT_SCENE, Wallpaper, WallpaperKind};

    let scene = |id: &str| LiveScene {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        animated: false,
        parallax: false,
        preview: Some(format!("/desktop/enzwall/scenes/{id}/preview.png")),
    };
    let state = State {
        live: vec![scene("bauhaus"), scene(DEFAULT_SCENE)],
        ..State::default()
    };
    let saved = Wallpaper::default();
    assert_eq!(saved.kind, WallpaperKind::Default);
    assert_eq!(
        state.preview_visual(&saved),
        PreviewVisual::Image(format!(
            "/desktop/enzwall/scenes/{DEFAULT_SCENE}/preview.png"
        ))
    );
    let key = state
        .live_preview_key(&saved, Path::new("/desktop"), 1)
        .expect("the default is a live scene");
    assert_eq!(
        key,
        state
            .live_preview_key(
                &Wallpaper {
                    kind: WallpaperKind::Live,
                    scene: Some(DEFAULT_SCENE.into()),
                    ..Wallpaper::default()
                },
                Path::new("/desktop"),
                1
            )
            .unwrap()
    );
}
