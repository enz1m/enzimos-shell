use super::{Parent, SettingsApp};
use enzimos_shell::agent_center::{AppGrant, Permission};
use enzimos_shell::i18n::tr;
use enzimos_shell::system_settings::{Agents, Panel, Reading, Request};
use enzimos_shell::tr;
use enzui_widgets::{
    badge::BadgeTone,
    button::{ButtonKind, ButtonSize, enz_button},
};
use iced::{
    Element,
    widget::{Column, column},
};

/// How many of the newest actions the list shows.
const ACTIVITY: usize = 50;

fn when(unix_ms: u64, clock_24h: bool) -> String {
    i64::try_from(unix_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| enzimos_shell::i18n::local_timestamp(t, clock_24h))
        .unwrap_or_default()
}

// "search_messages" reads as "Search messages"; a namespaced id such as
// "settings.set_system" drops its namespace ("Set system"), which the row's
// app already names.
fn function_label(id: &str) -> String {
    // A target-scoped rule is revoked using its complete opaque key.
    // Only the action and subject belong in the visible label.
    let mut parts = id.splitn(3, '#');
    if let (Some(action), Some(_), Some(target)) = (parts.next(), parts.next(), parts.next()) {
        return format!("{} · {target}", function_label(action));
    }
    let id = id.rsplit_once('.').map_or(id, |(_, name)| name);
    let words = id.replace(['_', '-'], " ");
    let mut chars = words.trim().chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

// `correlated`: the event is its call's newest, so a dispatched call is
// still running; an uncorrelated one only records that it started.
fn outcome(outcome: &str, correlated: bool) -> (&'static str, BadgeTone) {
    match outcome {
        "completed" => (tr("shell-done"), BadgeTone::Success),
        "dispatched" if correlated => (tr("shell-running"), BadgeTone::Accent),
        "dispatched" => (tr("shell-started"), BadgeTone::Default),
        "permission_required" => (tr("shell-asked"), BadgeTone::Default),
        "permission_denied" => (tr("shell-denied"), BadgeTone::Warning),
        "cancelled" => (tr("shell-cancelled"), BadgeTone::Default),
        "timeout" => (tr("shell-timed-out"), BadgeTone::Warning),
        "app_disconnected" => (tr("shell-app-closed"), BadgeTone::Warning),
        "invalid_arguments" => (tr("shell-invalid-request"), BadgeTone::Error),
        "result_too_large" => (tr("shell-result-too-large"), BadgeTone::Error),
        "invalid_app_result" | "app_error" => (tr("shell-app-error"), BadgeTone::Error),
        _ => (tr("shell-unknown"), BadgeTone::Default),
    }
}

fn grant_label(grant: Option<AppGrant>) -> &'static str {
    tr(match grant {
        None => "shell-agent-grant-ask",
        Some(AppGrant::Look) => "shell-agent-grant-look",
        Some(AppGrant::Change) => "shell-agent-grant-change",
        Some(AppGrant::Everything) => "shell-agent-grant-everything",
    })
}

impl SettingsApp {
    fn app_grant_row<'a>(&'a self, permission: &Permission) -> Element<'a, Parent> {
        let key = format!(
            "agent-grant-{}-{}",
            permission.agent_id, permission.app_id
        );
        let choices: Vec<_> = std::iter::once(None)
            .chain(permission.available_grants.iter().copied().map(Some))
            .map(|grant| {
                let request = Request::AgentAppGrant {
                    agent: permission.agent_id.clone(),
                    app: permission.app_id.clone(),
                    grant,
                };
                (grant_label(grant).to_owned(), Self::request(request))
            })
            .collect();
        let agent = permission
            .agent_name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| permission.agent_id.clone());
        let subtitle = if permission.app_grant == Some(AppGrant::Everything) {
            format!("{agent} · {}", tr("shell-consent-app-sends"))
        } else {
            tr!("shell-since", "arg0" => agent, "arg1" => when(permission.updated_unix_ms, self.settings.session.clock_24h))
        };
        crate::settings_app::settings_row(
            permission
                .app_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| permission.app_id.clone()),
        )
        .subtitle(subtitle)
        .subtitle_wrap(true)
        .icon("shield")
        .id_prefix(key.clone())
        .accessory_width(crate::settings_app::components::value_menu_width(
            choices.iter().map(|(label, _)| label.as_str()),
        ))
        .value_menu(
            grant_label(permission.app_grant).to_owned(),
            self.menu.as_deref() == Some(key.as_str()),
            Parent::Menu(key.clone(), true),
            Parent::Menu(key, false),
            choices,
        )
        .enabled(self.controls_live())
        .into_element()
    }

    fn agents(&self) -> Option<Agents> {
        match self.reading(Panel::Agents) {
            Some(Reading::Agents(agents)) => Some(agents),
            _ => None,
        }
    }

    /// What stands in for a list the MCP Center can't give yet.
    fn agents_unavailable<'a>(&self, route: &'static str) -> Option<Element<'a, Parent>> {
        let row = match self.agents() {
            None => self.loading_row(),
            Some(Agents {
                available: false, ..
            }) => self.info_row(
                "bot",
                tr("shell-the-mcp-center-is-not-set-up"),
                tr("shell-agents-can-use-apps-once-the-enzui-mcp-center-runs-for-this-account"),
            ),
            Some(Agents {
                error: Some(error), ..
            }) => self.info_row(
                "triangle-alert",
                tr("shell-the-mcp-center-did-not-answer"),
                error,
            ),
            Some(_) => return None,
        };
        Some(self.mark_setting(route, row))
    }

    pub(in crate::settings_app) fn app_permissions_card(&self) -> Element<'_, Parent> {
        let route = "ai/app-permissions";
        let agents = self.agents();
        let live = self.controls_live();
        let mut rows = column![].spacing(2);
        if let Some(row) = self.agents_unavailable(route) {
            rows = rows.push(row);
        } else if let Some(agents) = &agents {
            if agents.permissions.is_empty() {
                rows = rows.push(self.mark_setting(route, self.info_row("shield-check", tr("shell-no-remembered-decisions"), tr("shell-agents-ask-each-time-until-you-choose-always-allow-or-never-allow"))));
            }
            let (grants, rules): (Vec<_>, Vec<_>) = agents
                .permissions
                .iter()
                .partition(|permission| permission.app_grant.is_some());
            for (index, permission) in grants.iter().enumerate() {
                let row = self.app_grant_row(permission);
                rows = rows.push(if index == 0 {
                    self.mark_setting(route, row)
                } else {
                    row
                });
            }
            for (index, permission) in rules.into_iter().enumerate() {
                let badge = if permission.allowed {
                    self.status_badge(tr("shell-always-allowed"), BadgeTone::Success)
                } else {
                    self.status_badge(tr("shell-never-allowed"), BadgeTone::Warning)
                };
                let control = iced::widget::row![
                    badge,
                    enzui_widgets::toolbar_icon::enz_toolbar_icon(
                        "x",
                        Self::request(Request::AgentRevokePermission {
                            agent: permission.agent_id.clone(),
                            app: permission.app_id.clone(),
                            function: permission.function_id.clone(),
                        }),
                    )
                    .aria_label(enzimos_shell::tr!("shell-a11y-forget-this-decision-for", "arg0" => enzimos_shell::i18n::argument(&function_label(&permission.function_id))))
                    .tooltip("")
                    .id(format!("agent-permission-forget-{index}").into())
                    .enabled(live)
                    .into_element(),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center);
                let row = crate::settings_app::settings_row(format!("{} · {}", named(permission.app_name.as_deref(), &permission.app_id), function_label(&permission.function_id)))
                    .subtitle(tr!("shell-since", "arg0" => named(permission.agent_name.as_deref(), &permission.agent_id).clone(), "arg1" => when(permission.updated_unix_ms, self.settings.session.clock_24h).clone()))
                    .icon("shield")
                    .control(control)
                    .into_element();
                rows = rows.push(if index == 0 && grants.is_empty() {
                    self.mark_setting(route, row)
                } else {
                    row
                });
            }
        }
        self.section_card(rows)
            .title(tr("shell-apps"))
            .description(tr(
                "shell-choices-agents-remember-forgetting-one-makes-the-agent-ask-again",
            ))
            .into_element()
    }

    /// Programs that may connect to the apps on this computer.
    pub(in crate::settings_app) fn connected_page<'a>(
        &'a self,
        body: Column<'a, Parent>,
    ) -> Column<'a, Parent> {
        let route = "ai/connected";
        let agents = self.agents();
        let live = self.controls_live();
        let mut rows = column![].spacing(2);
        if let Some(row) = self.agents_unavailable(route) {
            rows = rows.push(row);
        } else if let Some(agents) = &agents {
            let enrolled: Vec<_> = agents
                .identities
                .iter()
                .filter(|i| i.kind != "control")
                .collect();
            if enrolled.is_empty() {
                rows = rows.push(self.mark_setting(
                    route,
                    self.info_row(
                        "key-round",
                        tr("shell-nothing-enrolled"),
                        tr("shell-enroll-an-agent-or-app-with-enzui-center-enroll-in-a-terminal"),
                    ),
                ));
            }
            for (index, identity) in enrolled.into_iter().enumerate() {
                let control: Element<'a, Parent> = if identity.revoked {
                    self.status_badge(tr("shell-revoked"), BadgeTone::Default)
                } else {
                    enz_button(
                        tr("shell-revoke"),
                        Self::request(Request::AgentRevokeIdentity(identity.id.clone())),
                    )
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .id(format!("agent-identity-revoke-{index}").into())
                    .enabled(live)
                    .into_element()
                };
                let is_app = identity.kind == "app";
                let kind = if is_app {
                    tr("shell-app")
                } else {
                    tr("shell-agent")
                };
                let row = crate::settings_app::settings_row(if identity.display_name.is_empty() { identity.id.clone() } else { identity.display_name.clone() })
                    .subtitle(tr!("shell-enrolled", "arg0" => kind.to_owned(), "arg1" => identity.id.clone(), "arg2" => when(identity.created_unix_ms, self.settings.session.clock_24h).clone()))
                    .control(control);
                let row = if is_app
                    && let Some(path) = enzimos_shell::icon_theme::lookup(&identity.id, 26)
                {
                    Self::with_app_icon(
                        enzimos_shell::icon_theme::source(&path).into_element(26.0),
                        row,
                    )
                } else {
                    row.icon(if is_app { "app-window" } else { "bot" })
                        .into_element()
                };
                rows = rows.push(if index == 0 {
                    self.mark_setting(route, row)
                } else {
                    row
                });
            }
        }
        body.push(
            self.section_card_for(route, rows)
                .description(tr("shell-agents-and-apps-enrolled-on-this-computer-a-revoked-identity-can-no-longer-c"))
                .into_element(),
        )
    }

    pub(in crate::settings_app) fn activity_card(&self) -> Element<'_, Parent> {
        let count = self
            .agents()
            .map(|agents| {
                enzimos_shell::agent_center::latest_per_request(&agents.activity)
                    .into_iter()
                    .take(ACTIVITY)
                    .count()
            })
            .unwrap_or_default();
        self.section_card(
            crate::settings_app::settings_row(tr("ai-activity-title"))
                .icon("history")
                .action(count.to_string(), Parent::Section("ai/activity"))
                .id("ai-activity-open".into())
                .into_element(),
        )
        .into_element()
    }

    /// Which program used which app.
    pub(in crate::settings_app) fn activity_page<'a>(
        &'a self,
        body: Column<'a, Parent>,
    ) -> Column<'a, Parent> {
        let route = "ai/activity";
        let agents = self.agents();
        let live = self.controls_live();
        let mut rows = column![].spacing(2);
        if let Some(row) = self.agents_unavailable(route) {
            rows = rows.push(row);
        } else if let Some(agents) = &agents {
            if agents.activity.is_empty() {
                rows = rows.push(self.mark_setting(
                    route,
                    self.info_row(
                        "history",
                        tr("shell-no-activity"),
                        tr("shell-requests-agents-make-appear-here"),
                    ),
                ));
            }
            for (index, event) in enzimos_shell::agent_center::latest_per_request(&agents.activity)
                .into_iter()
                .take(ACTIVITY)
                .enumerate()
            {
                let (label, tone) = outcome(&event.outcome, event.request_id.is_some());
                let row = crate::settings_app::settings_row(format!(
                    "{} · {}",
                    named(event.app_name.as_deref(), &event.app_id),
                    function_label(&event.function_id)
                ))
                .subtitle(format!(
                    "{} · {}",
                    named(event.agent_name.as_deref(), &event.agent_id),
                    when(event.created_unix_ms, self.settings.session.clock_24h)
                ))
                .icon("activity")
                .control(self.status_badge(label, tone))
                .into_element();
                rows = rows.push(if index == 0 {
                    self.mark_setting(route, row)
                } else {
                    row
                });
            }
            if !agents.activity.is_empty() {
                rows = rows.push(
                    crate::settings_app::settings_row(tr("shell-clear-activity"))
                        .subtitle(tr("shell-clear-activity-detail"))
                        .icon("trash-2")
                        .control(
                            enz_button(
                                tr("shell-clear"),
                                Self::request(Request::AgentClearActivity),
                            )
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("agent-activity-clear".into())
                            .enabled(live)
                            .into_element(),
                        )
                        .into_element(),
                );
            }
        }
        body.push(
            self.section_card_for(route, rows)
                .description(tr("shell-which-agent-used-which-app-function-and-how-it-ended-arguments-and-results-a"))
                .into_element(),
        )
    }
}

fn named(name: Option<&str>, id: &str) -> String {
    name.filter(|name| !name.is_empty())
        .unwrap_or(id)
        .to_owned()
}
