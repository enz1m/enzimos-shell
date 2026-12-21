use super::*;
use enzimos_shell::arm_delay::ARM_DELAY;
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

fn access(app: &mut App, id: u64) -> oneshot::Receiver<AccessAnswer> {
    let (reply, answer) = oneshot::channel();
    use enzimos_shell::desktop_portal::AccessText;
    let request = AccessRequest {
        id,
        app_id: "org.example.App".into(),
        parent: String::new(),
        modal: false,
        title: AccessText::Caller(format!("Request {id}")),
        subtitle: AccessText::Caller(String::new()),
        body: AccessText::Caller(String::new()),
        grant_label: AccessText::Label("shell-allow".into()),
        deny_label: AccessText::Label("shell-deny".into()),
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
fn access_refreshes_language_before_any_chooser_request() {
    const CHILD: &str = "ENZIM_ACCESS_LANGUAGE_TEST";
    let Some(path) = std::env::var_os(CHILD) else {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(std::process::Command::new(std::env::current_exe().unwrap())
            .env(CHILD, file.path())
            .env("ENZUI_SHELL_SETTINGS", file.path())
            .arg("access_refreshes_language_before_any_chooser_request")
            .status().unwrap().success());
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let (mut app, _, _) = chooser(Kind::Open, false, folder.path());
    app.dialogs.clear();
    std::fs::write(&path, r#"{"language":"fr"}"#).unwrap();
    let _answer = access(&mut app, 21);
    let (window, _) = shown_access(&app);
    assert_eq!(app.consents[&window].request.grant_label.text(), "Autoriser");
    std::fs::write(&path, r#"{"language":"de"}"#).unwrap();
    let event = Event::Appearance { light: false };
    let _ = app.update(Message::Portal(Incoming(Arc::new(Mutex::new(Some(event))))));
    assert_eq!(app.consents[&window].request.grant_label.text(), "Erlauben");
    assert_eq!(app.window_title(window), "Request 21");
}


#[test]
fn save_choice_dedupes_doubled_suggested_extension_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, window, mut outcome) = chooser(Kind::Save, false, dir.path());
    arm(&mut app, window);

    // Pre-selected stem "notes" replaced with "chooser-saved.txt" leaves a trailing ".txt".
    let _ = app.update(Message::Name(window, "chooser-saved.txt.txt".into()));
    let _ = app.update(Message::Accept(window));
    match outcome.try_recv().expect("saved outcome") {
        Outcome::Chosen { paths, .. } => {
            assert_eq!(paths, vec![dir.path().join("chooser-saved.txt")]);
        }
        other => panic!("expected Chosen, got {other:?}"),
    }

    assert_eq!(
        dedupe_suggested_extension("NOTES.TXT.txt", Some("Saved.txt")),
        "NOTES.TXT"
    );
    assert_eq!(
        dedupe_suggested_extension("team.ics.ics", Some("Calendar.ics")),
        "team.ics"
    );
    assert_eq!(
        dedupe_suggested_extension("plain.txt", Some("Saved.txt")),
        "plain.txt"
    );
}
