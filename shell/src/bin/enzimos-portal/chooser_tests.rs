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
    let load = app.dialogs.get_mut(&window).unwrap().load(window);
    settle(&mut app, load);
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
        act(&mut app, Message::Accept(window));
        assert!(outcome.try_recv().is_err());
        assert_eq!(
            app.dialogs[&window].replacing.as_slice(),
            std::slice::from_ref(&path)
        );
    }
    act(&mut app, Message::DismissReplace(window));
    act(&mut app, Message::PromptEscape(window));
    assert!(app.dialogs[&window].replacing.is_empty());
    act(&mut app, Message::Accept(window));
    key(&mut app, window, Named::Enter);
    assert_eq!(
        outcome.try_recv().unwrap(),
        Outcome::Chosen {
            replace: true,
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
        act(&mut app, Message::Accept(window));
        assert!(
            outcome.try_recv().is_err(),
            "{kind:?} accepted before it was shown"
        );
        app.gate_mut(window).unwrap().shown(Instant::now());
        act(&mut app, Message::Accept(window));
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

        act(&mut app, Message::Accept(window));
        assert_eq!(
            outcome.try_recv().unwrap(),
            Outcome::Chosen {
                replace: false,
                paths: vec![chosen],
                filter: None,
                choices: Vec::new(),
            }
        );
    }
}
/// Runs a task and what follows from it to the end.
fn settle(app: &mut App, task: Task<Message>) {
    use iced::futures::StreamExt;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut tasks = vec![task];
    while let Some(task) = tasks.pop() {
        let Some(actions) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        for action in runtime.block_on(actions.collect::<Vec<_>>()) {
            if let iced_runtime::Action::Output(message) = action {
                tasks.push(app.update(message));
            }
        }
    }
}

fn act(app: &mut App, message: Message) {
    let task = app.update(message);
    settle(app, task);
}

fn key(app: &mut App, window: window::Id, key: Named) {
    act(
        app,
        Message::Key(window, Key::Named(key), Modifiers::empty()),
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
    act(&mut app, Message::Rename(window));
    assert_eq!(std::fs::read_to_string(&occupied).unwrap(), "second");
    act(&mut app, Message::RenameDraft(window, "new".into()));
    act(&mut app, Message::Rename(window));
    assert!(!from.exists());
    assert_eq!(
        std::fs::read_to_string(folder.path().join("new")).unwrap(),
        "first"
    );
}

#[test]
fn a_folder_that_never_answers_holds_one_thread_and_late_answers_are_dropped() {
    use iced::futures::StreamExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let folder = tempfile::tempdir().unwrap();
    for name in ["a", "b"] {
        std::fs::write(folder.path().join(name), name).unwrap();
    }
    let (mut app, window, mut outcome) = chooser(Kind::Open, false, folder.path());
    arm(&mut app, window);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let started = Arc::new(AtomicUsize::new(0));
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let blocked = Arc::new(Mutex::new(blocked));
    let mut slot = None;
    for _ in 0..50 {
        let (started, blocked) = (Arc::clone(&started), Arc::clone(&blocked));
        let work = move || {
            started.fetch_add(1, Ordering::SeqCst);
            let _ = blocked.lock().unwrap().recv();
        };
        let task = off_thread(folder.path().join("dead"), work, |()| Message::Armed);
        let mut actions = iced_runtime::task::into_stream(held(&mut slot, task)).unwrap();
        runtime.spawn(async move { while actions.next().await.is_some() {} });
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(started.load(Ordering::SeqCst), 1);
    drop((slot, release));

    // The answer about "a" comes after "b" was selected.
    app.dialogs
        .get_mut(&window)
        .unwrap()
        .select(folder.path().join("a"), false);
    let late = app.update(Message::Accept(window));
    app.dialogs
        .get_mut(&window)
        .unwrap()
        .select(folder.path().join("b"), false);
    settle(&mut app, late);
    let dialog = &app.dialogs[&window];
    let answer = Check::Ready {
        paths: vec![folder.path().join("a")],
        existing: Vec::new(),
    };
    let late = Message::Checked(window, dialog.question_id - 1, Vec::new(), Ok(answer));
    act(&mut app, late);
    assert!(outcome.try_recv().is_err());
    act(&mut app, Message::Accept(window));
    let Ok(Outcome::Chosen { paths, .. }) = outcome.try_recv() else {
        panic!("nothing chosen")
    };
    assert_eq!(paths, [folder.path().join("b")]);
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
fn stalled_mount_does_not_hide_other_places() {
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let mut paths = vec![PathBuf::from("/proc/pending"); 6];
    paths.extend([PathBuf::from("/second"), PathBuf::from("/third")]);
    let found = available(paths.clone(), move |path| {
        if path == Path::new("/proc/pending") {
            let _ = wait.lock().unwrap().recv();
        }
        Some(path)
    });
    drop(release);
    assert_eq!(found, paths[6..]);
}
