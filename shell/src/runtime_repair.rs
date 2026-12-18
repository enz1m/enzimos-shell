use enzimos_shell::{
    i18n::tr,
    system_settings::{
        SystemSettings,
        live_updates::{Activation, Installed, Overview, Provider, Review},
    },
};
use enzui_widgets::button::{ButtonKind, enz_button};
use iced::{
    Element, Length, Task,
    widget::{column, container, operation, row, scrollable, text},
};

#[derive(Clone, Debug)]
struct Plan {
    digest: String,
    packages: String,
    sign_out: bool,
    detail: String,
    action: &'static str,
}

#[derive(Clone, Debug)]
enum Step {
    Download(String),
    Install(Plan),
}

fn size(bytes: Option<u64>) -> String {
    match bytes {
        Some(0) => tr("shell-runtime-cached").into(),
        Some(n) => format!(
            "{} · {}",
            tr("shell-runtime-download"),
            enzimos_shell::disks::size_text(n)
        ),
        None => String::new(),
    }
}

fn plan(view: Overview) -> Result<Step, String> {
    if view.restart_required() {
        return Err(tr("shell-runtime-restart").into());
    }
    if view.recovery_required
        || view.interrupted
        || view.preview
        || view.provider != Provider::Managed
    {
        return Err(tr("shell-runtime-recovery").into());
    }
    if view.incomplete {
        return Err(format!(
            "{}\n{}",
            tr("shell-runtime-incomplete"),
            view.damage
                .map_or_else(|| tr("shell-runtime-retry"), |d| d.detail())
        ));
    }
    let Some(damage) = view.damage else {
        return Err(tr("shell-runtime-complete").into());
    };
    if view.running {
        return Err(tr("shell-runtime-retry").into());
    }
    if let Review::Metered { download_bytes, .. } = view.review {
        return Ok(Step::Download(format!(
            "{}\n{}\n{}",
            damage.detail(),
            tr("shell-live-metered-detail"),
            size(download_bytes)
        )));
    }
    let Some(action) = view.runtime_action else {
        return Err(tr("shell-runtime-retry").into());
    };
    let Review::Available {
        count,
        removals,
        download_bytes,
        packages,
        removed,
        review_sha256,
        predicted,
    } = view.review
    else {
        return Err(tr("shell-runtime-retry").into());
    };
    if count == 0 || count != packages.len() as u64 || removals != removed.len() as u64 {
        return Err(tr("shell-runtime-retry").into());
    }
    let activation = tr(match predicted {
        Some(Activation::Restart(_)) => "shell-live-predict-restart",
        Some(Activation::SignOut(_)) => "shell-live-predict-sign-out",
        None => "shell-live-predict-none",
    });
    let mut lines = vec![
        damage.detail().to_owned(),
        activation.to_owned(),
        size(download_bytes),
        enzimos_shell::tr!("shell-live-available-title","count"=>count),
    ];
    if removals > 0 {
        lines.push(enzimos_shell::tr!("shell-live-removals","count"=>removals));
    }
    let detail = lines.join("\n");
    lines.clear();
    for pkg in packages {
        lines.push(format!("{}  {}", pkg.name, pkg.version));
    }
    if removals > 0 {
        lines.push(String::new());
        lines.push(enzimos_shell::tr!("shell-live-removals","count"=>removals));
        for pkg in removed {
            lines.push(format!("{}  {}", pkg.name, pkg.version));
        }
    }
    let action = if count == 1 && removals == 0 && action == "shell-runtime-install" {
        "shell-live-repair"
    } else {
        action
    };
    Ok(Step::Install(Plan {
        digest: review_sha256,
        detail,
        sign_out: matches!(predicted, Some(Activation::SignOut(_))),
        packages: lines.join("\n"),
        action,
    }))
}

async fn read(settings: &SystemSettings) -> Result<Overview, String> {
    settings
        .live_updates()
        .await
        .ok_or_else(|| tr("shell-runtime-recovery").to_owned())?
}

async fn check(allow_metered: bool) -> Result<Step, String> {
    let settings = SystemSettings::from_environment();
    let view = read(&settings).await?;
    if view.recovery_required
        || view.restart_required()
        || view.preview
        || view.interrupted
        || view.provider != Provider::Managed
    {
        return plan(view);
    }
    settings
        .live_check(Provider::Managed, allow_metered)
        .await?;
    plan(read(&settings).await?)
}

async fn apply(expected: String) -> Result<String, String> {
    let settings = SystemSettings::from_environment();
    let Step::Install(current) = plan(read(&settings).await?)? else {
        return Err(tr("shell-live-changed-title").into());
    };
    if current.digest != expected {
        return Err(tr("shell-live-changed-title").into());
    }
    let mut pending = None;
    let result = settings
        .live_install(Provider::Managed, &expected, |_| {}, &mut pending)
        .await;
    let installed = if let Some(request) = pending {
        read(&settings)
            .await
            .ok()
            .and_then(|view| view.receipt_result(&request))
            .unwrap_or(result)?
    } else {
        result?
    };
    Ok(tr(match installed {
        Installed::AppliedRestart => "shell-runtime-restart",
        Installed::Applied if current.sign_out => {
            return Ok(format!(
                "{}\n{}",
                tr("shell-runtime-repaired"),
                tr("shell-live-sign-out-detail")
            ));
        }
        Installed::Applied => "shell-runtime-repaired",
        Installed::NothingToDo | Installed::ReviewChanged => "shell-live-changed-title",
    })
    .into())
}

#[derive(Clone, Debug)]
enum Message {
    Checked(Result<Step, String>),
    Approve,
    Download,
    Toggle,
    Traverse(iced::window::Id, enzui_core::focus::Traversal),
    Scroll(f32),
    Done(Result<String, String>),
    Close,
}

struct Prompt {
    detail: String,
    step: Option<Step>,
    expanded: bool,
}

fn keyboard(
    event: iced::Event,
    status: iced::event::Status,
    window: iced::window::Id,
) -> Option<Message> {
    use iced::keyboard::{Event, Key, key::Named};
    if let iced::Event::Keyboard(Event::KeyPressed {
        key: Key::Named(key),
        ..
    }) = &event
    {
        match key {
            Named::Escape => return Some(Message::Close),
            Named::PageUp => return Some(Message::Scroll(-120.)),
            Named::PageDown => return Some(Message::Scroll(120.)),
            _ => {}
        }
    }
    enzui_core::focus::traversal_from_event(&event, status).map(|d| Message::Traverse(window, d))
}

impl Prompt {
    fn new() -> (Self, Task<Message>) {
        (
            Self {
                detail: tr("shell-updates-checking").into(),
                step: None,
                expanded: false,
            },
            Task::perform(check(false), Message::Checked),
        )
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Checked(Ok(step)) => {
                self.detail = match &step {
                    Step::Download(detail) => detail,
                    Step::Install(plan) => &plan.detail,
                }
                .clone();
                self.step = Some(step);
                return operation::focus("repair-cancel");
            }
            Message::Checked(Err(detail)) => self.detail = detail,
            Message::Traverse(window, direction) => {
                return enzui_core::app_runtime::window_operation_task(
                    window,
                    enzui_core::focus::traversal_operation(direction),
                );
            }
            Message::Scroll(y) => {
                return operation::scroll_by(
                    "repair-details",
                    operation::AbsoluteOffset { x: 0., y },
                    operation::Animation::Instant,
                );
            }
            Message::Toggle => self.expanded = !self.expanded,
            Message::Download if matches!(self.step, Some(Step::Download(_))) => {
                self.step = None;
                self.detail = tr("shell-updates-checking").into();
                return Task::perform(check(true), Message::Checked);
            }
            Message::Approve if matches!(self.step, Some(Step::Install(_))) => {
                if let Some(Step::Install(plan)) = self.step.take() {
                    self.detail = tr("shell-live-install-title").into();
                    return Task::perform(apply(plan.digest), Message::Done);
                }
            }
            Message::Approve | Message::Download => {}
            Message::Done(result) => self.detail = result.unwrap_or_else(|e| e),
            Message::Close => {
                self.step = None;
                return iced::exit();
            }
        }
        Task::none()
    }
    fn view(&self) -> Element<'_, Message> {
        let mut actions = row![
            enz_button(
                tr(if self.step.is_some() {
                    "shell-cancel"
                } else {
                    "shell-close"
                }),
                Message::Close
            )
            .id("repair-cancel".into())
            .kind(ButtonKind::Secondary)
            .into_element()
        ]
        .spacing(12);
        let mut details = column![text(&self.detail).width(Length::Fill)].spacing(12);
        if let Some(step) = &self.step {
            let (label, message) = match step {
                Step::Download(_) => ("shell-runtime-once", Message::Download),
                Step::Install(plan) => {
                    details = details.push(
                        enz_button(
                            tr(if self.expanded {
                                "shell-update-hide-packages"
                            } else {
                                "shell-update-show-packages"
                            }),
                            Message::Toggle,
                        )
                        .kind(ButtonKind::Secondary)
                        .id("repair-toggle".into())
                        .into_element(),
                    );
                    if self.expanded {
                        details = details.push(text(&plan.packages).width(Length::Fill));
                    }
                    (plan.action, Message::Approve)
                }
            };
            actions = actions.push(
                enz_button(tr(label), message)
                    .kind(ButtonKind::Primary)
                    .id("repair-confirm".into())
                    .into_element(),
            );
        }
        container(
            column![
                text(tr("shell-runtime-review")).size(24),
                scrollable(details)
                    .id("repair-details")
                    .height(Length::Fill),
                actions.wrap()
            ]
            .spacing(18),
        )
        .padding(24)
        .into()
    }
}

fn confirm(word: &str) -> Result<bool, String> {
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    Ok(answer.trim() == word)
}

async fn cli() -> Result<(), String> {
    let mut step = check(false).await?;
    if let Step::Download(detail) = step {
        println!("{}\n{} [download]", detail, tr("shell-runtime-once"));
        if !confirm("download")? {
            return Ok(());
        }
        step = check(true).await?;
    }
    let Step::Install(plan) = step else {
        return Err(tr("shell-runtime-retry").into());
    };
    println!(
        "{}\n{}\n{} [repair]",
        plan.detail,
        plan.packages,
        tr(plan.action)
    );
    if confirm("repair")? {
        println!("{}", apply(plan.digest).await?);
    }
    Ok(())
}

pub(super) fn run() -> iced::Result {
    if std::env::args_os().nth(2).is_some_and(|arg| arg == "--cli") {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
            .and_then(|rt| rt.block_on(cli()));
        if let Err(message) = result {
            eprintln!("{message}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let light = enzimos_shell::settings::Store::from_environment()
        .and_then(|store| store.load().ok())
        .is_some_and(|settings| settings.light);
    let theme = if light {
        enzui_theme::EnzTheme::light()
    } else {
        enzui_theme::EnzTheme::dark()
    }
    .iced_theme();
    iced::application(Prompt::new, Prompt::update, Prompt::view)
        .theme(move |_: &Prompt| theme.clone())
        .title(tr("shell-runtime-review"))
        .subscription(|_: &Prompt| {
            iced::event::listen_with_interest(iced::event::Interest::KEYBOARD, keyboard)
        })
        .window(iced::window::Settings {
            size: iced::Size::new(560., 460.),
            min_size: Some(iced::Size::new(390., 360.)),
            ..Default::default()
        })
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(status: &str) -> Overview {
        Overview::managed(&json!({"schema":1,"mode":"managed","preview":false,
          "runtime":{"damaged":["enzimos-desktop-runtime"],"unverified":[]},
          "status":{"interrupted":false},"points":[],
          "review":{"status":status,"count":1,"removal_count":0,"download_bytes":567000000,
          "runtime_repair":["enzimos-desktop-runtime"],"runtime_action":"reinstall",
          "review_sha256":"a".repeat(64),"packages":[{"name":"enzimos-desktop-runtime","version":"1-1"}],"removals":[]}})).unwrap()
    }

    #[test]
    fn metered_repair_offers_a_download_decision() {
        assert!(
            matches!(plan(view("metered")),Ok(Step::Download(detail)) if detail.contains(tr("shell-live-metered-detail")) && detail.contains(&size(Some(567000000))))
        );
        let (mut prompt, _) = Prompt::new();
        let _ = prompt.update(Message::Checked(plan(view("metered"))));
        let _ = prompt.update(Message::Approve);
        assert!(matches!(prompt.step, Some(Step::Download(_))));
        let _ = prompt.update(Message::Download);
        assert!(prompt.step.is_none());
        let _ = prompt.update(Message::Checked(plan(view("available"))));
        assert!(matches!(prompt.step, Some(Step::Install(_))));
        let _ = prompt.update(Message::Close);
        assert!(prompt.step.is_none());
    }

    #[test]
    fn review_has_keyboard_focus_targets() {
        use iced::advanced::{
            layout::{Limits, Measure as _},
            renderer,
            widget::{
                Operation, Tree,
                operation::{Outcome, focusable},
            },
        };
        use iced::{Rectangle, Size};
        let renderer =
            iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
                renderer::Settings::default(),
                Some("tiny-skia"),
            ))
            .unwrap();
        let (mut prompt, _) = Prompt::new();
        let _ = prompt.update(Message::Checked(plan(view("available"))));
        let mut element = prompt.view();
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        tree.diff(&mut *widget);
        let size = Size::new(440., 460.);
        let node = widget.measure_snapshot(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
        let mut count = focusable::count();
        widget.operate(
            &mut tree,
            iced::advanced::Layout::of(&node),
            &Rectangle::with_size(size),
            &renderer,
            &mut iced::advanced::widget::operation::black_box(&mut count),
        );
        assert!(matches!(count.finish(),Outcome::Some(c) if c.total >= 2));
    }
}
