use super::{
    model::{FileKey, Message},
    support::perform,
};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::i18n::tr;
use enzimos_shell::search::{self, Category, DesktopAction, Item, Model, Target, files};
use enzimos_shell::tr;
use iced::Task;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// File names read longer ago than this are read again when Search opens.
const FILES_FRESH: Duration = Duration::from_secs(10);

impl Shell {
    pub(crate) fn search_preferences(&mut self) -> Task<ShellMessage> {
        let mut preferences = (*self.desired_settings.quick_search).clone();
        preferences.enabled &=
            std::env::var("ENZUI_PLUGIN_ISOLATION").as_deref() == Ok("delegated");
        let changed = !self.search.configured || preferences != self.search.preferences;
        self.search.configured = true;
        if !preferences.animations || self.tokens().motion.reduced_motion {
            self.search.height_motion = None;
            self.search.height_hold = None;
        }
        if let Some(change) = self.search.pending_desktop.clone() {
            let mut test = self.desired_settings.clone();
            if test.preview(change).is_ok() && test == self.desired_settings {
                self.search.pending_desktop = None;
                self.search_note(tr("shell-desktop-preference-saved"));
            }
        }
        if !changed {
            let context = (
                self.desired_settings.light,
                self.snapshot.as_ref().is_some_and(|s| s.tiling),
                self.desired_settings.notifications.policy.dnd,
            );
            if self.search.showing && self.search.context != Some(context) {
                self.search_recompute();
            }
            return Task::none();
        }
        self.search.preferences = preferences.clone();
        self.search
            .provider_generation
            .fetch_add(1, Ordering::AcqRel);
        self.search.provider_results.clear();
        if let Some(change) = &self.search.pending_preference {
            let mut test = preferences.clone();
            if test.preview(change).is_ok() && test == preferences {
                self.search.pending_preference = None;
                self.search_note(tr("shell-preference-saved"));
            }
        }
        let key = preferences.shows(Category::Files).then(|| FileKey {
            revision: self.search.file_revision,
            roots: preferences.search_folders(),
            exclusions: preferences.exclusions.clone(),
        });
        self.search_file_request(key, false);
        if self
            .search
            .model
            .category
            .is_some_and(|category| !preferences.shows(category))
        {
            self.search.clear_tag();
            self.search.model.set_category(None);
        }
        if self
            .search
            .tagged_provider()
            .is_some_and(|desktop_id| !preferences.provider_on(desktop_id, true))
        {
            self.search.clear_tag();
            self.search.model.set_category(None);
        }
        if !preferences.shows(Category::Apps) {
            self.search.apps = Arc::default();
            self.search.apps_ready = false;
            self.search.apps_generation = self.search.apps_generation.saturating_add(1);
            if let Some(cancel) = &self.search.apps_cancel {
                cancel.store(true, Ordering::Release);
            }
        }
        if !preferences.shows(Category::Windows) {
            self.search.windows.clear();
        }
        let close = if !preferences.enabled {
            self.search.showing = false;
            self.search.visible = false;
            self.search.preparing = false;
            if let Some(live) = &self.search.presentation {
                live.store(false, Ordering::Release);
            }
            self.search.epoch = self.search.epoch.saturating_add(1);
            self.search.apps = Arc::default();
            self.search.apps_ready = false;
            self.search.apps_generation = self.search.apps_generation.saturating_add(1);
            if let Some(cancel) = &self.search.apps_cancel {
                cancel.store(true, Ordering::Release);
            }
            self.search.windows.clear();
            self.search.clear_tag();
            self.search.model = Model::default();
            self.search.alias = None;
            self.search.preedit = None;
            self.discard_search_surface()
        } else {
            Task::none()
        };
        self.launcher_rebuild();
        self.search_recompute();
        Task::batch([
            close,
            self.launcher_read_places(),
            self.search_scan_apps(false),
            self.search_read_windows(),
            if self.search.showing {
                self.search_index()
            } else {
                Task::none()
            },
        ])
    }
    /// Reads the file names again when Search opens; nothing watches folders.
    pub(super) fn search_refresh_files(&mut self) -> Task<ShellMessage> {
        if self
            .search
            .file_read
            .is_some_and(|read| read.elapsed() < FILES_FRESH)
        {
            return Task::none();
        }
        if !self.search.file_busy {
            self.search.file_built = None;
        }
        self.search_index()
    }
    pub(super) fn refresh_search_sources(&mut self) -> Task<ShellMessage> {
        Task::batch([self.search_check_activation(), self.search_read_windows()])
    }

    pub(crate) fn refresh_overview_search(&mut self) -> Task<ShellMessage> {
        if std::mem::take(&mut self.search.overview_refresh_pending) && self.search.showing {
            Task::batch([
                self.refresh_search_sources(),
                self.search_scan_apps(true),
                self.search_refresh_files(),
            ])
        } else {
            Task::none()
        }
    }

    pub(crate) fn search_icons_changed(&mut self) -> Task<ShellMessage> {
        self.search.apps_ready = false;
        self.search.apps_generation = self.search.apps_generation.saturating_add(1);
        if let Some(cancel) = &self.search.apps_cancel {
            cancel.store(true, Ordering::Release);
        }
        self.search.apps_busy = false;
        self.search_scan_apps(false)
    }
    pub(crate) fn search_scan_apps(&mut self, refresh: bool) -> Task<ShellMessage> {
        if !self.search.preferences.shows(Category::Apps)
            || self.search.apps_busy
            || (self.search.apps_ready && !refresh)
        {
            return Task::none();
        }
        self.search.apps_busy = true;
        let generation = self.search.apps_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.search.apps_cancel = Some(std::sync::Arc::clone(&cancel));
        let root = self.root.clone();
        perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    Arc::new(search::catalogue::scan_cancellable(
                        &root,
                        &search::catalogue::directories(),
                        &cancel,
                    ))
                })
                .await
                .map_err(|_| tr("shell-application-catalogue-stopped").to_owned())
            },
            move |result| Message::Apps(generation, result),
        )
    }
    pub(super) fn search_read_windows(&mut self) -> Task<ShellMessage> {
        if !self.search.showing
            || !self.search.preferences.shows(Category::Windows)
            || self.search.windows_busy
        {
            return Task::none();
        }
        self.search.windows_busy = true;
        let epoch = self.search.epoch;
        let compositor = self.compositor.clone();
        perform(
            async move { compositor.search_windows().await },
            move |result| Message::Windows(epoch, result),
        )
    }
    pub(super) fn search_file_request(&mut self, mut key: Option<FileKey>, force: bool) {
        if !force && key == self.search.file_wanted {
            return;
        }
        self.search.file_error = None;
        if let Some(revision) = self.search.file_revision.checked_add(1) {
            self.search.file_revision = revision;
            if let Some(key) = &mut key {
                key.revision = revision;
            }
        } else {
            self.search.file_error = Some(tr("shell-file-search-generations-exhausted").into());
            key = None;
        }
        if let Some(cancel) = &self.search.file_cancel {
            cancel.store(true, Ordering::Release);
        }
        self.search.file_wanted = key;
        self.search.file_built = None;
        self.search.file_index = None;
        self.search.file_read = None;
    }
    pub(super) fn search_index(&mut self) -> Task<ShellMessage> {
        let Some(key) = self.search.file_wanted.clone() else {
            return Task::none();
        };
        if self.search.file_busy || self.search.file_built.as_ref() == Some(&key) {
            return Task::none();
        }
        self.search.file_busy = true;
        self.search.file_error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.search.file_cancel = Some(std::sync::Arc::clone(&cancel));
        let input = key.clone();
        perform(
            async move {
                // Use a dedicated thread: background CPU/I/O priority must not leak into pooled
                // blocking work.
                let (sender, receiver) = tokio::sync::oneshot::channel();
                std::thread::Builder::new()
                    .name("file-index".into())
                    .spawn(move || {
                        enzui_core::background_io::lower_current_thread();
                        let index = files::build(&input.roots, &input.exclusions, &cancel);
                        let _ = sender.send(Arc::new(index));
                    })
                    .map_err(|_| tr("shell-file-indexer-could-not-start").to_owned())?;
                receiver
                    .await
                    .map_err(|_| tr("shell-file-indexer-stopped").to_owned())
            },
            move |result| Message::Indexed(key.clone(), result),
        )
    }
    pub(super) fn search_commands(&self) -> Vec<Item> {
        let mut items = Vec::new();
        use enzimos_shell::settings_catalog::{self, SearchDestination};

        let platform = self.system.platform.as_ref();
        let shows = |route: &str| {
            enzimos_shell::platform::shows(platform, route)
                && (route != "privacy-security/disk-unlock"
                    || *enzimos_shell::platform::ENCRYPTED_DISK)
        };
        let query = &self.search.model.query;
        let limit = match self.search.tag {
            Some(_) => search::MAX_RESULTS,
            None => settings_catalog::DESKTOP_GROUP_LIMIT,
        };
        let groups = settings_catalog::search_groups(query, |page, entry| {
            shows(page.page()) && entry.is_none_or(|entry| shows(entry.route))
        });
        for group in settings_catalog::with_dictation_near(groups)
            .into_iter()
            .take(limit)
        {
            let alias = settings_catalog::familiar(query)
                .filter(|alias| alias.destination == group.destination);
            if let SearchDestination::External(app) = group.destination {
                let action = match app {
                    settings_catalog::Shortcut::Overview => DesktopAction::Overview,
                    settings_catalog::Shortcut::Launcher => DesktopAction::Launcher,
                    _ => continue,
                };
                items.push(
                    Item::new(
                        format!("action:{}", app.id()),
                        Category::Actions,
                        app.title(),
                        alias.map_or_else(String::new, settings_catalog::Alias::origin),
                        tr("shell-open"),
                        app.icon(),
                        Some(Target::Desktop(action)),
                    )
                    .search_terms(query),
                );
                continue;
            }
            let (subtitle, target) = match group.destination {
                SearchDestination::External(_) => continue,
                SearchDestination::Page(page) => {
                    (tr("shell-settings").into(), Target::Settings(page.page()))
                }
                SearchDestination::Section(route) => (
                    tr!("shell-settings-2", "arg0" => group.category.title().to_owned()),
                    Target::SettingsSection(route),
                ),
            };
            let subtitle = alias.map_or(subtitle, settings_catalog::Alias::origin);
            let mut found_by: Vec<&str> = group
                .controls
                .iter()
                .flat_map(|entry| [entry.title(), entry.keywords()])
                .collect();
            if alias.is_some() {
                found_by.push(query);
            }
            items.push(
                Item::new(
                    format!("setting:{}", group.destination.id()),
                    Category::Actions,
                    group.title,
                    subtitle,
                    tr("shell-open"),
                    group.category.icon(),
                    Some(target),
                )
                .search_terms(&found_by.join(" "))
                .with_settings_rank(group.rank),
            );
        }
        if let Some(id) =
            search::alias_target(query, self.search.model.category, &self.search.preferences)
            && let Some(route) = id.strip_prefix("setting:")
            && shows(route)
            && !items.iter().any(|item| item.id == *id)
        {
            // Explicit quick keys keep their saved destinations when controls are grouped.
            if let Some(section) = SearchDestination::section(route)
                && shows(section.category.page())
                && shows(section.route)
            {
                items.push(Item::new(
                    id.clone(),
                    Category::Actions,
                    tr(section.label),
                    section.category.title(),
                    tr("shell-open"),
                    section.category.icon(),
                    Some(Target::SettingsSection(section.route)),
                ));
            } else if let Some(entry) = settings_catalog::find(route)
                && shows(entry.category().page())
            {
                items.push(Item::new(
                    id.clone(),
                    Category::Actions,
                    entry.title(),
                    entry.category().title(),
                    tr("shell-open"),
                    entry.category().icon(),
                    Some(Target::Settings(entry.route)),
                ));
            } else if let Some(page) = settings_catalog::category(route)
                && shows(page.page())
            {
                items.push(Item::new(
                    id.clone(),
                    Category::Actions,
                    page.title(),
                    tr("shell-settings"),
                    tr("shell-open"),
                    page.icon(),
                    Some(Target::Settings(page.page())),
                ));
            }
        }
        let light = self.desired_settings.light;
        let tiled = self.snapshot.as_ref().is_some_and(|s| s.tiling);
        let dnd = self.desired_settings.notifications.policy.dnd;
        for (id, title, subtitle, icon, action) in [
            (
                "appearance",
                if light {
                    tr("shell-use-dark-appearance")
                } else {
                    tr("shell-use-light-appearance")
                },
                tr("shell-changes-this-desktop-s-theme"),
                "palette",
                DesktopAction::Light(!light),
            ),
            (
                "tiling",
                if tiled {
                    tr("shell-use-floating-windows")
                } else {
                    tr("shell-tile-desktop-windows")
                },
                tr("shell-changes-the-window-layout-of-this-desktop"),
                "panels-top-left",
                DesktopAction::Tiling(!tiled),
            ),
            (
                "dnd",
                if dnd {
                    tr("shell-turn-off-do-not-disturb")
                } else {
                    tr("shell-turn-on-do-not-disturb")
                },
                tr("shell-changes-notification-delivery-for-this-desktop"),
                "bell-off",
                DesktopAction::Dnd(!dnd),
            ),
            (
                "clipboard",
                tr("shell-clipboard-history"),
                "Super + V",
                "clipboard",
                DesktopAction::Clipboard,
            ),
            (
                "notifications",
                tr("shell-notification-center-2"),
                tr("shell-read-notifications-and-history"),
                "bell",
                DesktopAction::NotificationCenter,
            ),
            (
                "controls",
                tr("shell-control-center-2"),
                tr("shell-review-network-audio-and-power-controls"),
                "sliders-horizontal",
                DesktopAction::ControlCenter,
            ),
        ] {
            let verb = match action {
                DesktopAction::Light(_) | DesktopAction::Tiling(_) | DesktopAction::Dnd(_) => {
                    tr("shell-change")
                }
                _ => tr("shell-open"),
            };
            items.push(Item::new(
                format!("action:{id}"),
                Category::Actions,
                title,
                subtitle,
                verb,
                icon,
                Some(Target::Desktop(action)),
            ));
        }
        if self.system.dictation {
            items.push(
                Item::new(
                    "action:dictation",
                    Category::Actions,
                    tr("shell-dictation"),
                    tr("shell-speak-to-type"),
                    tr("shell-start"),
                    "mic",
                    Some(Target::Desktop(DesktopAction::Dictation)),
                )
                .search_terms(tr("shell-dictation-voice-typing-speech-quick-action"))
                .search_terms("dictation voice typing microphone"),
            );
        }
        items
    }
    pub(crate) fn search_recompute(&mut self) {
        if !self.search.showing {
            self.search.model.results.clear();
            self.search.model.selected = None;
            return;
        }
        if self.search.alias.is_some() {
            return;
        }
        if let Some(results) = self.search_tagged() {
            self.search.model.replace(results);
            return;
        }
        if self.search.model.query.trim().is_empty()
            && matches!(self.search.model.category, None | Some(Category::Apps))
        {
            let results = if self.search.blank_apps() {
                self.search.launcher.results()
            } else {
                Vec::new()
            };
            self.search.model.replace(results);
            self.search.model.selected = None;
            return;
        }
        self.search.context = Some((
            self.desired_settings.light,
            self.snapshot.as_ref().is_some_and(|s| s.tiling),
            self.desired_settings.notifications.policy.dnd,
        ));
        let begin = Instant::now();
        let commands = self.search_commands();
        let state = &self.search;
        let (query, category) = (&state.model.query, state.model.category);
        let mut ranked = search::rank(
            state
                .apps
                .iter()
                .chain(state.windows.iter())
                .chain(commands.iter()),
            query,
            category,
            &state.preferences,
        );
        if state.preferences.shows(Category::Files)
            && category.is_none_or(|category| category == Category::Files)
            && let Some(index) = &state.file_index
        {
            ranked.extend(index.find(query, search::MAX_RESULTS));
        }
        let (mut first, footer): (Vec<_>, Vec<_>) =
            search::utility_results(query, category, &state.preferences)
                .into_iter()
                .partition(|item| !item.is_elsewhere());
        if let Some(id) = search::alias_target(query, category, &state.preferences)
            && !ranked.iter().any(|(_, item)| &item.id == id)
        {
            first.insert(
                0,
                Item::new(
                    "alias-unavailable",
                    Category::Actions,
                    tr("shell-quick-key-unavailable"),
                    tr("shell-the-app-is-missing-or-its-search-source-is-disabled"),
                    tr("shell-unavailable"),
                    "keyboard",
                    None,
                ),
            );
        }
        let mut results = first;
        results.extend(search::arrange(ranked, category.is_none()));
        // What apps answer comes in later, so it goes below everything else.
        results.extend(state.provider_results.iter().cloned());
        if category.is_none() && self.desired_settings.assistant_enabled && !query.trim().is_empty()
        {
            let question = query.trim().to_owned();
            results.push(Item::new(
                "ask",
                Category::Actions,
                tr!("shell-ask-the-assistant-about", "arg0" => question.clone()),
                "",
                tr("shell-ask"),
                "ai.assistant",
                Some(Target::Ask(question)),
            ));
        }
        results.extend(footer);
        // With nothing found here, Enter searches the web as the row says.
        let fallback = results
            .first()
            .is_some_and(Item::is_elsewhere)
            .then(|| results.last().map(|item| item.id.clone()))
            .flatten();
        if self.search.model.selected.is_none()
            && !self.search.model.explicit_selection
            && fallback.is_some()
        {
            self.search.model.selected = fallback;
        }
        self.search.model.replace(results);
        self.search.last_query_us = begin.elapsed().as_micros();
    }
}
