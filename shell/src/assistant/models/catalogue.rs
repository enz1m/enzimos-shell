pub(super) mod cache;
use super::{Choice, Message, event};
use crate::Message as ShellMessage;
use enzimos_shell::{
    agent_accounts,
    agent_harness::{self, ChatModel},
    i18n::tr,
    local_ai,
};
use iced::Task;

#[derive(Clone, Debug)]
pub(crate) struct Index {
    gateway: String,
    pub(super) default: Choice,
    providers: Vec<(String, String)>,
    /// Why the gateway's own providers are missing from `providers`.
    offline: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Contents {
    pub(super) models: Vec<ChatModel>,
    pub(super) downloads: Vec<local_ai::ModelOffer>,
    pub(super) catalog_unavailable: bool,
    pub(super) fallback: Option<String>,
    offline: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Provider {
    pub id: String,
    pub kind: String,
    pub data: Contents,
    pub(super) confirmed: bool,
    loading: Option<u64>,
    pub error: Option<String>,
}

impl Provider {
    pub(super) fn label(&self) -> &str {
        match self.kind.as_str() {
            "local" => tr("shell-on-device-ai"),
            "chatgpt-login" => "ChatGPT",
            agent_accounts::KIND => agent_accounts::name(&self.id).unwrap_or(&self.id),
            enzimos_shell::server_link::AI_KIND => enzimos_shell::server_link::ai_title(&self.id).unwrap_or(&self.id),
            _ if self.id == "openai" => "OpenAI API",
            _ => &self.id,
        }
    }
}

#[derive(Default)]
pub(super) struct Catalogue {
    gateway: String,
    configured: Option<Choice>,
    pub providers: Vec<Provider>,
    pub error: Option<String>,
    serial: u64,
    discovering: bool,
    restored: bool,
    indexed: bool,
    plan: Option<String>,
    plan_ids: Vec<String>,
    account_serial: u64,
    signed_out: bool,
    pub(super) effort_by_model: std::collections::HashMap<Choice, String>,
}

/// The AI that Settings has for Chat.
pub(super) fn configured_default() -> Option<Choice> {
    let config = agent_harness::load().ok()?;
    let setup = agent_harness::summary(&config.unwrap_or_else(agent_harness::starter));
    Some(Choice {
        provider: setup.provider,
        model: setup.model,
    })
}

fn discover() -> Result<Index, String> {
    let setup =
        agent_harness::summary(&agent_harness::load()?.unwrap_or_else(agent_harness::starter));
    let accounts: Vec<_> = agent_accounts::ids()
        .filter(|id| setup.providers.iter().any(|allowed| allowed == id))
        .map(|id| (id.to_owned(), agent_accounts::KIND.to_owned()))
        .collect();
    // Agent accounts answer without the gateway.
    let (mut providers, offline) = match agent_harness::chat_providers(&setup) {
        Ok(providers) => (providers, None),
        Err(error) if !accounts.is_empty() => (Vec::new(), Some(error)),
        Err(error) => return Err(error),
    };
    providers.extend(accounts);
    Ok(Index {
        gateway: setup.gateway,
        default: Choice {
            provider: setup.provider,
            model: setup.model,
        },
        providers,
        offline,
    })
}

fn fetch(gateway: &str, id: &str, local: bool) -> Result<Contents, String> {
    let models = agent_harness::model_catalogue(gateway, id);
    let mut downloads = Vec::new();
    let mut catalog_unavailable = false;
    if local {
        let offers = local_ai::read_model_catalog();
        catalog_unavailable = offers.is_empty();
        downloads = offers
            .into_iter()
            .filter(|m| {
                !m.speech
                    && !m.added
                    && !m.needs_runtime
                    && !models
                        .as_ref()
                        .is_ok_and(|list| list.iter().any(|entry| entry.id == m.id))
            })
            .collect();
    }
    let mut models = match models {
        Err(e) if !downloads.is_empty() || catalog_unavailable => {
            return Ok(Contents {
                downloads,
                catalog_unavailable,
                offline: Some(e),
                ..Default::default()
            });
        }
        other => other?,
    };
    // The harness picks the first remote result before any display sorting.
    let fallback = if local {
        models.iter().find(|m| m.default)
    } else {
        models.first()
    }
    .map(|m| m.id.clone());
    if agent_accounts::name(id).is_none() {
        models.sort_by_cached_key(|m| (m.id.to_lowercase(), m.id.clone()));
    }
    models.dedup_by(|a, b| a.id == b.id);
    Ok(Contents {
        models,
        downloads,
        catalog_unavailable,
        fallback,
        offline: None,
    })
}

fn unavailable() -> String {
    tr("shell-the-ai-gateway-did-not-list-its-models").to_owned()
}

impl Catalogue {
    pub(super) fn refresh(&mut self) -> Task<ShellMessage> {
        if self.discovering {
            return Task::none();
        }
        self.discovering = true;
        if !self.restored {
            return Task::perform(
                async {
                    tokio::task::spawn_blocking(cache::load)
                        .await
                        .ok()
                        .flatten()
                },
                |saved| event(Message::Restored(saved)),
            );
        }
        Task::perform(
            async {
                tokio::task::spawn_blocking(discover)
                    .await
                    .unwrap_or_else(|_| Err(unavailable()))
            },
            |result| event(Message::Index(result)),
        )
    }

    pub(super) fn empty_message(&self, provider: Option<&str>) -> &str {
        let relevant = |v: &&Provider| provider.is_none_or(|id| id == v.id);
        if self.providers.is_empty() && self.discovering
            || self
                .providers
                .iter()
                .filter(relevant)
                .any(|v| v.loading.is_some() && v.data.models.is_empty())
        {
            return tr("shell-loading");
        }
        self.error
            .as_deref()
            .or_else(|| {
                self.providers
                    .iter()
                    .filter(relevant)
                    .find_map(|v| v.error.as_deref())
            })
            .unwrap_or_else(|| tr("shell-assistant-model-no-matches"))
    }

    pub(super) fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|v| v.id == id)
    }

    pub(super) fn default_choice(&self) -> Choice {
        let mut c = self.configured.clone().unwrap_or_else(|| Choice {
            provider: "local".into(),
            model: String::new(),
        });
        if let Some(v) = self.provider(&c.provider)
            && (c.model.is_empty()
                || (v.confirmed && !v.data.models.iter().any(|m| m.id == c.model)))
        {
            c.model = v
                .data
                .fallback
                .clone()
                .or_else(|| v.data.models.first().map(|m| m.id.clone()))
                .unwrap_or_default();
        }
        c
    }

    pub(super) fn restored(
        &mut self,
        saved: Option<(cache::Snapshot, Index)>,
    ) -> Task<ShellMessage> {
        self.restored = true;
        self.discovering = false;
        if let Some((saved, index)) = saved {
            self.restore(saved, index);
        }
        self.refresh()
    }

    pub(super) fn removed(&self, id: &str) -> bool {
        self.indexed
            && self.provider(id).is_none()
            && (self.signed_out || !self.plan_ids.iter().any(|v| v == id))
    }

    pub(super) fn configured(&self) -> Option<&Choice> {
        self.configured.as_ref()
    }

    // Keep successful rows and outstanding work for unchanged providers. Each
    // request has its own token so removing and re-adding an ID cannot revive it.
    fn reconcile(&mut self, mut index: Index) {
        if self.gateway != index.gateway {
            self.providers.clear();
            self.plan = None;
            self.signed_out = false;
        }
        if index.offline.is_some() {
            // The gateway's providers stay as they were last seen.
            index.providers.extend(
                self.providers
                    .iter()
                    .filter(|v| v.kind != agent_accounts::KIND)
                    .map(|v| (v.id.clone(), v.kind.clone())),
            );
        } else {
            self.indexed = true;
            self.plan_ids = index
                .providers
                .iter()
                .filter(|(_, kind)| kind == "chatgpt-login")
                .map(|(id, _)| id.clone())
                .collect();
            if self.plan_ids.is_empty() {
                self.plan = None;
                self.signed_out = false;
            }
        }
        self.gateway = index.gateway;
        self.configured = Some(index.default);
        let mut old = std::mem::take(&mut self.providers);
        for (id, kind) in index.providers {
            if kind == "chatgpt-login" && self.plan.is_none() {
                continue;
            }
            let provider = if let Some(i) = old.iter().position(|v| v.id == id && v.kind == kind) {
                old.swap_remove(i)
            } else {
                Provider {
                    id,
                    kind,
                    ..Default::default()
                }
            };
            self.providers.push(provider);
        }
        self.providers
            .sort_by_cached_key(|v| (v.kind != "local", v.label().to_lowercase()));
    }

    pub(super) fn update(&mut self, result: Result<Index, String>) -> Task<ShellMessage> {
        self.discovering = false;
        let index = match result {
            Ok(index) => index,
            Err(e) => {
                self.error = Some(e);
                return Task::none();
            }
        };
        self.error.clone_from(&index.offline);
        self.reconcile(index);
        self.account_serial = self.account_serial.wrapping_add(1);
        Task::batch([
            self.fetch_group(false),
            self.check_account(true),
            self.persist(),
        ])
    }

    fn check_account(&self, refresh: bool) -> Task<ShellMessage> {
        if self.plan_ids.is_empty() {
            return Task::none();
        }
        let gateway = self.gateway.clone();
        let serial = self.account_serial;
        Task::perform(
            async move {
                if !refresh {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
                tokio::task::spawn_blocking(move || agent_harness::plan_identity(&gateway))
                    .await
                    .unwrap_or_else(|_| Err(unavailable()))
            },
            move |r| event(Message::Account(serial, refresh, r)),
        )
    }

    pub(super) fn replacing_plan(
        &self,
        serial: u64,
        result: &Result<Option<String>, String>,
    ) -> bool {
        serial == self.account_serial
            && self.plan.is_some()
            && result.as_ref().is_ok_and(|plan| plan != &self.plan)
    }
    pub(super) fn is_plan(&self, id: &str) -> bool {
        self.plan_ids.iter().any(|v| v == id)
    }

    pub(super) fn account(
        &mut self,
        serial: u64,
        refresh: bool,
        result: Result<Option<String>, String>,
        open: bool,
    ) -> Task<ShellMessage> {
        if serial != self.account_serial {
            return Task::none();
        }
        let mut tasks = Vec::new();
        if let Ok(plan) = result {
            let changed = self.plan != plan || (!self.signed_out && plan.is_none());
            if changed {
                // Dropping the old rows also retires their request serials.
                self.providers.retain(|v| v.kind != "chatgpt-login");
                self.signed_out = plan.is_none();
                self.plan = plan;
                if !self.signed_out {
                    self.providers
                        .extend(self.plan_ids.iter().map(|id| Provider {
                            id: id.clone(),
                            kind: "chatgpt-login".into(),
                            ..Default::default()
                        }));
                    self.providers
                        .sort_by_cached_key(|v| (v.kind != "local", v.label().to_lowercase()));
                }
                tasks.push(self.persist());
            }
            if changed || refresh {
                tasks.push(self.fetch_group(true));
            }
        }
        if open
            || self
                .providers
                .iter()
                .any(|v| v.kind == "chatgpt-login" && v.loading.is_some())
        {
            tasks.push(self.check_account(false));
        }
        Task::batch(tasks)
    }

    fn fetch_group(&mut self, plan: bool) -> Task<ShellMessage> {
        Task::batch(
            self.providers
                .iter_mut()
                .filter(|v| v.loading.is_none() && (v.kind == "chatgpt-login") == plan)
                .map(|v| {
                    self.serial = self.serial.wrapping_add(1);
                    let serial = self.serial;
                    v.loading = Some(serial);
                    let (gateway, id, local) =
                        (self.gateway.clone(), v.id.clone(), v.kind == "local");
                    Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || fetch(&gateway, &id, local))
                                .await
                                .unwrap_or_else(|_| Err(unavailable()))
                        },
                        move |result| event(Message::Loaded(serial, result)),
                    )
                }),
        )
    }

    pub(super) fn merge(&mut self, serial: u64, result: Result<Contents, String>) {
        if let Some(v) = self
            .providers
            .iter_mut()
            .find(|v| v.loading == Some(serial))
        {
            v.loading = None;
            match result {
                Ok(data) if data.offline.is_some() => {
                    v.data.downloads = data.downloads;
                    v.data.catalog_unavailable = data.catalog_unavailable;
                    v.error = data.offline;
                }
                Ok(data) => {
                    v.confirmed = true;
                    v.data = data;
                    v.error = None;
                }
                Err(e) => v.error = Some(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn choice(provider: &str, model: &str) -> Choice {
        Choice {
            provider: provider.into(),
            model: model.into(),
        }
    }
    fn index() -> Index {
        Index {
            gateway: "socket".into(),
            default: choice("local", "retired"),
            providers: vec![
                ("local".into(), "local".into()),
                ("api".into(), "api".into()),
                ("plan".into(), "chatgpt-login".into()),
            ],
            offline: None,
        }
    }
    fn list(id: &str) -> Contents {
        Contents {
            models: vec![ChatModel {
                id: id.into(),
                ..Default::default()
            }],
            fallback: Some(id.into()),
            ..Default::default()
        }
    }
    #[test]
    fn retired_models_and_removed_providers_never_redirect_the_draft() {
        let mut p = super::super::State::default();
        let _ = p.catalogue.update(Ok(index()));
        p.pick(choice("local", "retired"));
        let local = p.catalogue.provider("local").unwrap().loading.unwrap();
        p.reconcile();
        assert_eq!(p.draft(), choice("local", "retired"));
        p.catalogue.merge(local, Err("offline".into()));
        p.reconcile();
        assert_eq!(p.draft(), choice("local", "retired"));
        let _ = p.catalogue.update(Ok(index()));
        let local = p.catalogue.provider("local").unwrap().loading.unwrap();
        p.catalogue.merge(local, Ok(list("installed")));
        p.reconcile();
        assert_eq!(p.catalogue.default_choice(), choice("local", "installed"));
        assert_eq!(p.send_choice(), Some(choice("local", "installed")));
        let api = p.catalogue.provider("api").unwrap().loading.unwrap();
        p.catalogue.merge(api, Ok(list("online")));
        p.reconcile();
        assert_eq!(p.draft(), choice("local", "installed"));
        let _ = p.catalogue.update(Ok(index()));
        let local = p.catalogue.provider("local").unwrap().loading.unwrap();
        p.catalogue.merge(local, Ok(Contents::default()));
        p.reconcile();
        assert!(p.needs_choice());
        assert_eq!(p.draft(), choice("local", ""));
        assert_eq!(p.send_choice(), None);
        let _ = p.catalogue.update(Ok(index()));
        let local = p.catalogue.provider("local").unwrap().loading.unwrap();
        p.catalogue.merge(local, Ok(list("downloaded")));
        p.reconcile();
        assert_eq!(p.send_choice(), Some(choice("local", "downloaded")));
        p.pick(choice("api", "online"));
        let mut reduced = index();
        reduced.providers.remove(1);
        let _ = p.catalogue.update(Ok(reduced));
        p.reconcile();
        assert!(p.needs_choice());
        assert_eq!(p.draft(), choice("api", ""));
    }
    #[test]
    fn logout_during_fetch_retires_rows_and_relogin_uses_only_the_new_plan() {
        let mut p = super::super::State::default();
        let _ = p.catalogue.update(Ok(index()));
        let token = p.catalogue.account_serial;
        let _ = p
            .catalogue
            .account(token, true, Ok(Some("first".into())), true);
        let first = p.catalogue.provider("plan").unwrap().loading.unwrap();
        p.catalogue.merge(first, Ok(list("old")));
        p.pick(choice("plan", "old"));
        let _ = p.catalogue.account(token, true, Err("locked".into()), true);
        p.reconcile();
        assert_eq!(p.draft(), choice("plan", "old"));
        let _ = p
            .catalogue
            .account(token, true, Ok(Some("first".into())), true);
        let late = p.catalogue.provider("plan").unwrap().loading.unwrap();
        let _ = p.catalogue.account(token, false, Ok(None), true);
        p.reconcile();
        assert!(p.needs_choice());
        assert!(p.catalogue.provider("plan").is_none());
        assert!(p.catalogue.provider("local").is_some());
        let _ = p
            .catalogue
            .account(token, false, Ok(Some("second".into())), true);
        let new = p.catalogue.provider("plan").unwrap().loading.unwrap();
        p.catalogue.merge(late, Ok(list("old")));
        assert!(p.catalogue.provider("plan").unwrap().data.models.is_empty());
        p.catalogue.merge(new, Ok(list("new")));
        assert_eq!(
            p.catalogue.provider("plan").unwrap().data.models[0].id,
            "new"
        );
        assert!(p.needs_choice());
    }

    #[test]
    fn nothing_is_sent_until_an_ai_is_chosen_in_settings() {
        let mut p = super::super::State::default();
        assert_eq!(p.send_choice(), Some(choice("", "")));
        p.blocked = Some("removed".into());
        let mut none = index();
        none.default = choice("", "");
        p.adopt(&none);
        let _ = p.catalogue.update(Ok(none));
        p.reconcile();
        assert_eq!(p.send_choice(), None);
        let mut chosen = index();
        chosen.default = choice("api", "online");
        p.adopt(&chosen);
        let _ = p.catalogue.update(Ok(chosen.clone()));
        p.reconcile();
        assert_eq!(p.send_choice(), Some(choice("api", "online")));

        // Without a pick the window follows Settings, also with unsent text.
        let mut other = chosen.clone();
        other.default = choice("local", "installed");
        p.adopt(&other);
        let _ = p.catalogue.update(Ok(other.clone()));
        p.reconcile();
        assert_eq!(p.send_choice(), Some(choice("local", "installed")));
        // Sent before it has read Settings, it doesn't go to the old AI.
        let settled = super::super::super::client::settled;
        let (old, new) = (choice("api", "online"), choice("local", "installed"));
        assert!(settled(old.clone(), false, new.clone()).is_err());
        assert_eq!(settled(old.clone(), true, new.clone()), Ok(old));
        assert_eq!(settled(choice("", ""), false, new.clone()), Ok(new));
        // A question from Search takes what Settings says when it is sent.
        assert_eq!(p.ask_choice(), Some(choice("", "")));
        p.adopt(&chosen);
        let _ = p.catalogue.update(Ok(chosen.clone()));
        assert_eq!(p.send_choice(), Some(choice("api", "online")));
        p.pick(choice("api", "picked"));
        p.adopt(&other);
        let _ = p.catalogue.update(Ok(other));
        assert_eq!(p.send_choice(), Some(choice("api", "picked")));
        assert_eq!(p.ask_choice(), Some(choice("api", "picked")));
    }

    #[test]
    fn effort_is_scoped_to_the_chat_or_the_exact_draft_model() {
        let mut picker = super::super::State::default();
        let c = Choice {
            provider: "a".into(),
            model: "m".into(),
        };
        picker.pick(c.clone());
        picker.catalogue.providers.push(Provider {
            id: "a".into(),
            data: Contents {
                models: vec![ChatModel {
                    id: "m".into(),
                    levels: vec!["low".into(), "high".into()],
                    default_level: Some("low".into()),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        });
        picker.draft_levels.insert(c.clone(), "high".into());
        assert_eq!(picker.draft_effort().as_deref(), Some("high"));
        assert_eq!(picker.effort(&c, true).unwrap().1, Some("low"));
        picker.session_level = Some("high".into());
        assert_eq!(picker.effort(&c, true).unwrap().1, Some("high"));
        picker.selected = Some(Choice {
            provider: "b".into(),
            model: "m".into(),
        });
        assert_eq!(picker.draft_effort(), None);
        picker.catalogue.providers[0].data.models[0].levels.clear();
        assert_eq!(picker.effort(&c, true), None);
    }

    #[test]
    fn slow_or_failed_providers_do_not_block_or_replace_cached_results() {
        let mut cache = Catalogue::default();
        let mut index = Index {
            gateway: "a".into(),
            default: Choice {
                provider: "local".into(),
                model: String::new(),
            },
            providers: vec![
                ("cloud".into(), "api".into()),
                ("local".into(), "local".into()),
            ],
            offline: None,
        };
        let _ = cache.update(Ok(index.clone()));
        let slow = cache.provider("cloud").unwrap().loading.unwrap();
        let fast = cache.provider("local").unwrap().loading.unwrap();
        cache.merge(
            fast,
            Ok(Contents {
                fallback: Some("installed".into()),
                ..Default::default()
            }),
        );
        assert_eq!(cache.default_choice().model, "installed");
        let _ = cache.update(Ok(index.clone()));
        assert_eq!(cache.provider("cloud").unwrap().loading, Some(slow));
        let next = cache.provider("local").unwrap().loading.unwrap();
        cache.merge(next, Err("offline".into()));
        assert_eq!(cache.default_choice().model, "installed");
        index.providers.remove(0);
        let _ = cache.update(Ok(index));
        cache.merge(slow, Ok(Contents::default()));
        assert!(cache.provider("cloud").is_none());

        // Accounts answer without the gateway, whose providers stay listed.
        let account = agent_accounts::ids().next().unwrap();
        let _ = cache.update(Ok(Index {
            gateway: "a".into(),
            default: choice("local", ""),
            providers: vec![(account.into(), agent_accounts::KIND.into())],
            offline: Some("offline".into()),
        }));
        assert!(cache.provider(account).unwrap().loading.is_some());
        assert_eq!(cache.default_choice().model, "installed");
    }
}
