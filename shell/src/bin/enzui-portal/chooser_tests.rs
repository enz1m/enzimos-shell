use super::*;
use enzui_shell::arm_delay::ARM_DELAY;
use iced::keyboard::{Key, Modifiers, key::Named};
use std::time::Instant;

fn chooser(
    kind: Kind,
    directory: bool,
    folder: &Path,
) -> (App, window::Id, oneshot::Receiver<Outcome>) {
    let (reply, outcome) = oneshot::channel();
    let request = Request {
        id: 1,
        kind,
        app_id: "org.example.App".into(),
        parent: String::new(),
        modal: true,
        title: String::new(),
        accept_label: None,
        multiple: false,
        directory,
        filters: Vec::new(),
        current_filter: None,
        current_name: Some("notes.txt".into()),
        current_folder: Some(folder.to_path_buf()),
        current_file: None,
        files: Vec::new(),
        choices: Vec::new(),
    };
    let window = window::Id::unique();
    let mut app = App {
        dialogs: HashMap::new(),
        consents: HashMap::new(),
        waiting_access: VecDeque::new(),
        scans: HashMap::new(),
        prints: HashMap::new(),
        print_parent_protocol: None,
        prompts: HashMap::new(),
        measurer: std::cell::OnceCell::new(),
        closed: Default::default(),
        themes: ThemeIntegration::unmanaged_compiled_theme(EnzTheme::dark()).0,
        last_folder: None,
        folder_state: None,
        size_state: None,
        chooser_size: default_chooser_size(),
        drives: None,
        drives_loading: false,
    };
    app.dialogs
        .insert(window, Dialog::new(request, reply, None));
    deliver_listing(&mut app, window);
    (app, window, outcome)
}

fn arm(app: &mut App, window: window::Id) {
    app.gate_mut(window)
        .unwrap()
        .shown(Instant::now() - ARM_DELAY);
}

#[test]
fn chooser_opens_folder_on_second_click_and_uses_keyboard_selection() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Drafts");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("notes.txt");
    std::fs::write(&path, "notes").unwrap();
    let (mut app, window, mut outcome) = chooser(Kind::Open, false, root.path());
    arm(&mut app, window);

    let click = Message::Click(
        window,
        folder.clone(),
        Some(iced::Point::new(30.0, 40.0)),
        Modifiers::empty(),
    );
    let _ = app.update(click.clone());
    assert_eq!(app.dialogs[&window].folder, root.path());
    assert_eq!(
        app.dialogs[&window].selected.as_slice(),
        std::slice::from_ref(&folder)
    );
    let _ = app.update(click);
    assert_eq!(app.dialogs[&window].folder, folder);
    deliver_listing(&mut app, window);
    assert!(outcome.try_recv().is_err());

    let _ = app.update(Message::Key(
        window,
        Key::Named(Named::End),
        Modifiers::empty(),
    ));
    let _ = app.update(Message::Key(
        window,
        Key::Named(Named::Enter),
        Modifiers::empty(),
    ));
    assert_eq!(
        outcome.try_recv().unwrap(),
        Outcome::Chosen {
            paths: vec![path],
            filter: None,
            choices: Vec::new(),
        },
    );
    assert_eq!(app.last_folder, Some(folder));
}

#[test]
fn save_requires_explicit_replacement_even_when_accept_is_repeated() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes.txt");
    std::fs::write(&path, "previous").unwrap();
    let (mut app, window, mut outcome) = chooser(Kind::Save, false, root.path());
    arm(&mut app, window);
    for _ in 0..2 {
        let _ = app.update(Message::Accept(window));
        assert!(outcome.try_recv().is_err());
        assert_eq!(
            app.dialogs[&window].replacing.as_slice(),
            std::slice::from_ref(&path)
        );
    }
    let _ = app.update(Message::DismissReplace(window));
    let _ = app.update(Message::PromptEscape(window));
    assert!(app.dialogs[&window].replacing.is_empty());
    let _ = app.update(Message::Accept(window));
    key(&mut app, window, Named::Enter);
    assert_eq!(
        outcome.try_recv().unwrap(),
        Outcome::Chosen {
            paths: vec![path.clone()],
            filter: None,
            choices: Vec::new(),
        },
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "previous");
}

#[test]
fn chooser_accepts_only_explicit_input_once_armed() {
    let folder = tempfile::tempdir().unwrap();
    for (kind, directory, chosen) in [
        (Kind::Save, false, folder.path().join("notes.txt")),
        (Kind::Open, true, folder.path().to_path_buf()),
    ] {
        let (mut app, window, mut outcome) = chooser(kind, directory, folder.path());
        let _ = app.update(Message::Accept(window));
        assert!(
            outcome.try_recv().is_err(),
            "{kind:?} accepted before it was shown"
        );
        app.gate_mut(window).unwrap().shown(Instant::now());
        let _ = app.update(Message::Accept(window));
        assert!(
            outcome.try_recv().is_err(),
            "{kind:?} accepted before arming"
        );

        *app.gate_mut(window).unwrap() = ArmGate::default();
        app.gate_mut(window)
            .unwrap()
            .shown(Instant::now().checked_sub(ARM_DELAY).unwrap());
        let _ = app.update(Message::Key(
            window,
            Key::Named(Named::Enter),
            Modifiers::empty(),
        ));
        assert!(
            outcome.try_recv().is_err(),
            "{kind:?} accepted an unhandled Enter"
        );

        let _ = app.update(Message::Accept(window));
        assert_eq!(
            outcome.try_recv().unwrap(),
            Outcome::Chosen {
                paths: vec![chosen],
                filter: None,
                choices: Vec::new(),
            }
        );
    }
}
fn deliver_listing(app: &mut App, window: window::Id) {
    let dialog = &app.dialogs[&window];
    let listing = read_listing(
        dialog.model.clone(),
        &dialog.folder,
        dialog.recent,
        dialog.picks_folders(),
        dialog.save_filter(),
    );
    let _ = app.update(Message::Listed(window, dialog.load_id, Arc::new(listing)));
}

fn key(app: &mut App, window: window::Id, key: Named) {
    let _ = app.update(Message::Key(window, Key::Named(key), Modifiers::empty()));
}

#[test]
fn type_to_search_edits_clears_and_activates_without_leaving_the_folder() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notes.txt");
    std::fs::write(&path, "").unwrap();
    let (mut app, window, mut outcome) = chooser(Kind::Open, false, folder.path());
    arm(&mut app, window);
    deliver_listing(&mut app, window);
    let _ = app.update(Message::Key(
        window,
        Key::Character("notx".into()),
        Modifiers::empty(),
    ));
    key(&mut app, window, Named::Backspace);
    assert_eq!(app.dialogs[&window].query, "not");
    assert_eq!(app.dialogs[&window].folder, folder.path());
    key(&mut app, window, Named::Escape);
    assert!(app.dialogs[&window].query.is_empty());
    assert!(outcome.try_recv().is_err());
    let _ = app.update(Message::Query(window, "not".into()));
    key(&mut app, window, Named::Enter);
    assert_eq!(
        outcome.try_recv().unwrap(),
        Outcome::Chosen {
            paths: vec![path],
            filter: None,
            choices: Vec::new(),
        }
    );
}

#[test]
fn save_filter_and_changed_choices_agree_with_the_reply() {
    use desktop_portal::{FileChoice, Filter, Pattern};
    let folder = tempfile::tempdir().unwrap();
    let (mut app, window, mut outcome) = chooser(Kind::Save, false, folder.path());
    let dialog = app.dialogs.get_mut(&window).unwrap();
    dialog.name = "Récit.odt".into();
    assert_eq!(
        dialog.name.get(..name_stem_end(&dialog.name)),
        Some("Récit")
    );
    dialog.request.filters = ["odt", "pdf"]
        .map(|suffix| Filter {
            name: suffix.into(),
            patterns: vec![Pattern::Glob(format!("*.{suffix}"))],
        })
        .to_vec();
    dialog.filter = Some(0);
    dialog.request.choices = vec![
        FileChoice {
            id: "readonly".into(),
            label: "Read-only".into(),
            options: vec![],
            value: "false".into(),
        },
        FileChoice {
            id: "format".into(),
            label: "PDF version".into(),
            options: vec![
                ("standard".into(), "PDF".into()),
                ("archival".into(), "PDF/A".into()),
            ],
            value: "standard".into(),
        },
    ];
    arm(&mut app, window);
    let _ = app.update(Message::Filter(window, Some(1)));
    assert_eq!(app.dialogs[&window].name, "Récit.pdf");
    deliver_listing(&mut app, window);
    let _ = app.update(Message::Name(window, "Synopsis".into()));
    let _ = app.update(Message::FileChoice(window, 0, "true".into()));
    let _ = app.update(Message::FileChoice(window, 1, "archival".into()));
    let _ = app.update(Message::FileChoice(window, 1, "invalid".into()));
    let _ = app.update(Message::Accept(window));
    assert_eq!(
        outcome.try_recv().unwrap(),
        Outcome::Chosen {
            paths: vec![folder.path().join("Synopsis.pdf")],
            filter: Some(1),
            choices: vec![
                ("readonly".into(), "true".into()),
                ("format".into(), "archival".into())
            ],
        }
    );
}

#[test]
fn multiple_clicks_replace_extend_toggle_and_select_all() {
    let folder = tempfile::tempdir().unwrap();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| folder.path().join(name));
    for path in [&a, &b, &c, &d] {
        std::fs::write(path, "").unwrap();
    }
    std::fs::create_dir(folder.path().join("dir")).unwrap();
    let (mut app, window, mut outcome) = chooser(Kind::Open, false, folder.path());
    app.dialogs.get_mut(&window).unwrap().request.multiple = true;
    arm(&mut app, window);
    deliver_listing(&mut app, window);

    let click =
        |path, modifiers| Message::Click(window, path, Some(iced::Point::new(8.0, 8.0)), modifiers);
    let _ = app.update(click(a.clone(), Modifiers::empty()));
    let _ = app.update(click(b.clone(), Modifiers::empty()));
    assert_eq!(
        app.dialogs[&window].selected.as_slice(),
        std::slice::from_ref(&b)
    );
    let _ = app.update(click(d.clone(), Modifiers::SHIFT));
    assert_eq!(
        app.dialogs[&window].selected,
        [b.clone(), c.clone(), d.clone()]
    );
    let _ = app.update(click(c.clone(), Modifiers::CTRL));
    assert_eq!(app.dialogs[&window].selected, [b.clone(), d.clone()]);
    let _ = app.update(click(a.clone(), Modifiers::CTRL));
    assert_eq!(
        app.dialogs[&window].choice().unwrap(),
        [a.clone(), b.clone(), d.clone()]
    );
    let _ = app.update(Message::Key(
        window,
        Key::Character("a".into()),
        Modifiers::CTRL,
    ));
    let _ = app.update(Message::Accept(window));
    assert_eq!(
        outcome.try_recv().unwrap(),
        Outcome::Chosen {
            paths: vec![a, b, c, d],
            filter: None,
            choices: Vec::new(),
        }
    );
}

#[test]
fn large_listings_keep_the_last_entries_and_ignore_stale_results() {
    let folder = tempfile::tempdir().unwrap();
    for n in 0..20_001 {
        std::fs::File::create(folder.path().join(format!("entry{n:05}.txt"))).unwrap();
    }
    let (mut app, window, _) = chooser(Kind::Open, false, folder.path());
    arm(&mut app, window);
    key(&mut app, window, Named::F5);
    assert!(app.dialogs[&window].loading);
    let old = app.dialogs[&window].load_id;
    let sub = folder.path().join("Empty");
    std::fs::create_dir(&sub).unwrap();
    let _ = app.update(Message::Go(window, sub));
    let _ = app.update(Message::Listed(
        window,
        old,
        Arc::new(Err(std::io::ErrorKind::PermissionDenied)),
    ));
    assert!(app.dialogs[&window].loading);
    let _ = app.update(Message::Go(window, folder.path().into()));
    deliver_listing(&mut app, window);
    let last = folder.path().join("entry20000.txt");
    assert_eq!(app.dialogs[&window].model.visible_len(), 20_002);
    key(&mut app, window, Named::End);
    assert_eq!(app.dialogs[&window].cursor.as_ref(), Some(&last));
}

#[test]
fn refresh_and_hidden_shortcut_rescan_and_show_links() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().join("dir");
    std::fs::create_dir(&dir).unwrap();
    let link = folder.path().join("link");
    let broken = folder.path().join(".broken");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    std::os::unix::fs::symlink("missing", &broken).unwrap();
    let (mut app, window, _) = chooser(Kind::Open, false, folder.path());
    arm(&mut app, window);
    deliver_listing(&mut app, window);
    assert_eq!(app.dialogs[&window].model.visible_len(), 2);
    let entry = app.dialogs[&window].model.entry_at(&link).unwrap();
    assert!(entry.is_link() && entry.is_navigable());

    std::fs::write(folder.path().join("new.txt"), "").unwrap();
    key(&mut app, window, Named::F5);
    deliver_listing(&mut app, window);
    assert_eq!(app.dialogs[&window].model.visible_len(), 3);
    let _ = app.update(Message::Key(
        window,
        Key::Character("h".into()),
        Modifiers::CTRL,
    ));
    let entries = app.dialogs[&window].model.visible();
    assert!(
        entries
            .iter()
            .any(|entry| entry.path == broken && entry.is_broken_link())
    );
}

#[test]
fn location_edit_keeps_keys_delivered_before_widget_focus() {
    let folder = tempfile::tempdir().unwrap();
    let sub = folder.path().join("next");
    std::fs::create_dir(&sub).unwrap();
    let (mut app, window, _) = chooser(Kind::Open, false, folder.path());
    arm(&mut app, window);
    let _ = app.update(Message::Key(
        window,
        Key::Character("l".into()),
        Modifiers::CTRL,
    ));
    let _ = app.update(Message::Key(
        window,
        Key::Character("next".into()),
        Modifiers::empty(),
    ));
    assert!(app.dialogs[&window].query.is_empty());
    key(&mut app, window, Named::Enter);
    assert_eq!(app.dialogs[&window].folder, sub);
}

#[test]
fn resize_is_saved_even_when_the_request_is_cancelled() {
    let folder = tempfile::tempdir().unwrap();
    let (mut app, window, _) = chooser(Kind::Open, false, folder.path());
    let record = folder.path().join("chooser-size");
    app.size_state = Some(record.clone());
    let _ = app.update(Message::Resized(window, iced::Size::new(743., 501.)));
    let _ = app.update(Message::Cancel(window));
    let saved = atomic_state::load(&record, "chooser-size", 1);
    assert_eq!(
        serde_json::from_str::<(f32, f32)>(saved.body()).unwrap(),
        (743., 501.)
    );
}

#[test]
fn rename_refuses_to_replace_then_renames_to_a_free_name() {
    let folder = tempfile::tempdir().unwrap();
    let from = folder.path().join("from");
    let occupied = folder.path().join("occupied");
    std::fs::write(&from, "first").unwrap();
    std::fs::write(&occupied, "second").unwrap();
    let (mut app, window, _) = chooser(Kind::Open, false, folder.path());
    arm(&mut app, window);
    app.dialogs.get_mut(&window).unwrap().renaming = Some((from.clone(), "occupied".into()));
    let _ = app.update(Message::Rename(window));
    assert_eq!(std::fs::read_to_string(&occupied).unwrap(), "second");
    let _ = app.update(Message::RenameDraft(window, "new".into()));
    let _ = app.update(Message::Rename(window));
    assert!(!from.exists());
    assert_eq!(
        std::fs::read_to_string(folder.path().join("new")).unwrap(),
        "first"
    );
}

#[test]
fn dialogs_open_at_the_height_their_text_needs() {
    use iced::widget::text;
    let measurer = Measurer::new().expect("the software renderer starts without a display");
    let height = |lines: usize| {
        let body = "Editor keeps the camera open while you edit your picture. ".repeat(lines);
        measurer.dialog_height(
            text(body).into(),
            text("Allow").into(),
            460.0,
            BODY_PADDING,
            PROMPT_SPACING,
            titlebar_height(),
        )
    };
    let (short, long) = (height(1), height(6));
    assert!(short >= MIN_DIALOG_HEIGHT);
    assert!(long > short, "{long} should exceed {short}");
    assert_eq!(height(200), MAX_DIALOG_HEIGHT);
}

fn access(app: &mut App, id: u64) -> oneshot::Receiver<AccessAnswer> {
    let (reply, answer) = oneshot::channel();
    let request = AccessRequest {
        id,
        app_id: "org.example.App".into(),
        parent: String::new(),
        modal: false,
        title: format!("Request {id}"),
        subtitle: String::new(),
        body: String::new(),
        grant_label: "Allow".into(),
        deny_label: "Deny".into(),
        choices: Vec::new(),
    };
    let event = Event::Access(request, reply);
    let _ = app.update(Message::Portal(Incoming(Arc::new(Mutex::new(Some(event))))));
    answer
}

fn shown_access(app: &App) -> (window::Id, u64) {
    assert_eq!(app.consents.len(), 1, "one access prompt at a time");
    let (window, consent) = app.consents.iter().next().unwrap();
    (*window, consent.request.id)
}

#[test]
fn access_prompts_wait_for_the_one_on_screen() {
    let folder = tempfile::tempdir().unwrap();
    let (mut app, _, _) = chooser(Kind::Open, false, folder.path());
    let mut first = access(&mut app, 10);
    let mut second = access(&mut app, 11);
    let mut third = access(&mut app, 12);
    let (window, id) = shown_access(&app);
    assert_eq!(id, 10);
    assert_eq!(app.waiting_access.len(), 2);

    // A waiting request the caller withdraws is dismissed without showing.
    let _ = app.update(Message::Portal(Incoming(Arc::new(Mutex::new(Some(
        Event::Close(11),
    ))))));
    assert!(second.try_recv().is_err());
    assert!(app.closed.is_empty());

    arm(&mut app, window);
    let _ = app.update(Message::Grant(window, true));
    assert!(first.try_recv().unwrap().granted);
    let (window, id) = shown_access(&app);
    assert_eq!(id, 12);
    assert!(app.waiting_access.is_empty());

    arm(&mut app, window);
    let _ = app.update(Message::Grant(window, false));
    assert!(!third.try_recv().unwrap().granted);
    assert!(app.consents.is_empty());
}

#[test]
fn ctrl_shortcuts_use_the_latin_key_on_non_latin_layouts() {
    use iced::keyboard::key::{Code, Physical};
    let ctrl = Modifiers::CTRL;
    // "ф" is the Cyrillic letter on the A key.
    assert_eq!(
        super::shortcut_key(Key::Character("ф".into()), Physical::Code(Code::KeyA), ctrl),
        Key::Character("a".into())
    );
    // Typing without Ctrl keeps the layout's letter for search.
    assert_eq!(
        super::shortcut_key(
            Key::Character("ф".into()),
            Physical::Code(Code::KeyA),
            Modifiers::empty()
        ),
        Key::Character("ф".into())
    );
    // A Latin layout such as AZERTY keeps its own letters.
    assert_eq!(
        super::shortcut_key(Key::Character("a".into()), Physical::Code(Code::KeyQ), ctrl),
        Key::Character("a".into())
    );
}
