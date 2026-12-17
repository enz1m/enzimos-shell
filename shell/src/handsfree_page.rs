//! Settings › Hands-free: the switch, the model source (only sources that can see the screen), the
//! separate consent for a cloud source, how it behaves, and what it sends where.

use super::{Message, send};
use crate::settings_app::{Message as ParentMessage, SettingsApp, settings_row};
use enzui_shell::handsfree_config::{Preferences, Switch};
use enzui_shell::i18n::tr;
use enzui_shell::local_ai::{Change, Failure, Gateway, Provider};
use enzui_shell::tr;
use enzui_widgets::combo_box::enz_combo_box;
use iced::{Element, widget::column};

type Rows<'a> = iced::widget::Column<'a, ParentMessage>;

/// What a provider is called in the list, with where it runs.
fn source_title(provider: &Provider) -> String {
    let name = provider
        .label
        .clone()
        .unwrap_or_else(|| provider.id.clone());
    let place = match provider.location.as_str() {
        "device" => tr("handsfree-source-device"),
        "server" => tr("handsfree-source-server"),
        _ => tr("handsfree-source-cloud"),
    };
    format!("{name} · {place}")
}

impl SettingsApp {
    pub(crate) fn handsfree_page<'a>(&'a self, body: Rows<'a>) -> Rows<'a> {
        let preferences = self.local_ai.handsfree.unwrap_or_default();
        body.push(self.handsfree_switch_card(preferences))
            .push(self.handsfree_source_card())
            .push(self.handsfree_privacy_card())
            .push(self.handsfree_behaviour_card(preferences))
    }

    fn handsfree_switch_card<'a>(&'a self, preferences: Preferences) -> Element<'a, ParentMessage> {
        let live = self.controls_live() && self.local_ai.handsfree.is_some();
        // Turning it on does nothing useful until a model source is chosen; say so on the switch.
        let has_source = matches!(&self.local_ai.gateway,
            Some(Ok(gateway)) if !gateway.handsfree_provider.is_empty());
        let detail = if has_source {
            tr("handsfree-switch-detail")
        } else {
            tr("handsfree-switch-needs-source")
        };
        let mut rows = column![
            self.mark_setting(
                "handsfree/on",
                settings_row(tr("handsfree-switch"))
                    .subtitle(detail)
                    .subtitle_wrap(true)
                    .icon("mic")
                    .switch(preferences.enabled, move |on| send(Message::HandsFree(
                        Switch::Enabled,
                        on
                    )))
                    .enabled(live)
                    .into_element(),
            )
        ]
        .spacing(2);
        if let Some(error) = &self.local_ai.handsfree_error {
            rows = rows.push(
                settings_row(tr("handsfree-not-saved"))
                    .subtitle(error.clone())
                    .subtitle_wrap(true)
                    .icon("alert-triangle")
                    .into_element(),
            );
        }
        self.section_card_for("handsfree/on", rows)
            .title(tr("handsfree-intro-title"))
            .description(tr("handsfree-page-description"))
            .into_element()
    }

    fn handsfree_source_card<'a>(&'a self) -> Element<'a, ParentMessage> {
        let rows = match &self.local_ai.gateway {
            None => column![
                settings_row(tr("shell-checking"))
                    .icon("loader")
                    .enabled(false)
                    .into_element()
            ],
            Some(Err(failure)) => column![
                settings_row(tr("handsfree-source-unavailable"))
                    .subtitle(match failure {
                        Failure::Unavailable =>
                            tr("handsfree-source-unavailable-detail").to_owned(),
                        other => other.message(enzui_shell::local_ai::Service::Gateway),
                    })
                    .subtitle_wrap(true)
                    .icon("alert-triangle")
                    .into_element()
            ],
            Some(Ok(gateway)) => self.handsfree_source_rows(gateway),
        };
        self.section_card_for("handsfree/source", rows.spacing(2))
            .title(tr("handsfree-source-title"))
            .description(tr("handsfree-source-description"))
            .into_element()
    }

    fn handsfree_source_rows<'a>(&'a self, gateway: &Gateway) -> Rows<'a> {
        let live = gateway.persistent && self.local_ai.busy.is_none() && self.controls_live();
        let sources: Vec<&Provider> = gateway
            .providers
            .iter()
            .filter(|p| p.enabled && p.vision)
            .collect();
        if sources.is_empty() {
            return column![
                settings_row(tr("handsfree-source-none-available"))
                    .subtitle(tr("handsfree-source-none-available-detail"))
                    .subtitle_wrap(true)
                    .icon("eye-off")
                    .into_element()
            ];
        }
        // The list starts with "None": hands-free never picks a source by itself.
        let ids: Vec<String> = std::iter::once(String::new())
            .chain(sources.iter().map(|p| p.id.clone()))
            .collect();
        let titles: Vec<String> = std::iter::once(tr("handsfree-source-choose").to_owned())
            .chain(sources.iter().map(|p| source_title(p)))
            .collect();
        let selected = ids.iter().position(|id| *id == gateway.handsfree_provider);
        let choices = ids.clone();
        let picker = enz_combo_box("", titles, None, |_| ParentMessage::Noop)
            .aria_label(tr("handsfree-source-title"))
            .on_select_index(move |index| {
                choices
                    .get(index)
                    .cloned()
                    .map_or(ParentMessage::Noop, |id| {
                        send(Message::Set(Change::HandsfreeProvider(id)))
                    })
            })
            .selected_index(selected.or(Some(0)))
            .enabled(live)
            .width(280)
            .id("handsfree-source".into())
            .into_element();
        let mut rows = column![
            self.mark_setting(
                "handsfree/source",
                settings_row(tr("handsfree-source-row"))
                    .subtitle(tr("handsfree-source-row-detail"))
                    .subtitle_wrap(true)
                    .icon("scan-eye")
                    .control(picker)
                    .into_element(),
            )
        ]
        .spacing(2);
        let chosen = sources.iter().find(|p| p.id == gateway.handsfree_provider);
        if let Some(cloud) = chosen.filter(|p| p.location == "cloud") {
            let name = cloud.label.clone().unwrap_or_else(|| cloud.id.clone());
            rows = rows.push(
                settings_row(tr!("handsfree-cloud-consent", "provider" => name.clone()))
                    .subtitle(tr!("handsfree-cloud-consent-detail", "provider" => name))
                    .subtitle_wrap(true)
                    .icon("cloud")
                    .switch(gateway.handsfree_cloud_consent, |allowed| {
                        send(Message::Set(Change::HandsfreeCloudConsent(allowed)))
                    })
                    .enabled(live)
                    .into_element(),
            );
        }
        rows
    }

    fn handsfree_behaviour_card<'a>(
        &'a self,
        preferences: Preferences,
    ) -> Element<'a, ParentMessage> {
        let live = self.controls_live() && self.local_ai.handsfree.is_some();
        let switch = |title: &'static str,
                      detail: &'static str,
                      icon: &'static str,
                      on: bool,
                      which: Switch| {
            settings_row(tr(title))
                .subtitle(tr(detail))
                .subtitle_wrap(true)
                .icon(icon)
                .switch(on, move |value| send(Message::HandsFree(which, value)))
                .enabled(live)
                .into_element()
        };
        let rows = column![
            switch(
                "handsfree-act-while-speaking",
                "handsfree-act-while-speaking-detail",
                "zap",
                preferences.act_while_speaking,
                Switch::ActWhileSpeaking,
            ),
            switch(
                "handsfree-careful-check",
                "handsfree-careful-check-detail",
                "shield-check",
                preferences.careful_check,
                Switch::CarefulCheck,
            ),
            switch(
                "handsfree-spoken-replies",
                "handsfree-spoken-replies-detail",
                "volume-2",
                preferences.voice,
                Switch::Voice,
            ),
            switch(
                "handsfree-diagnostics",
                "handsfree-diagnostics-detail",
                "bug",
                preferences.diagnostics,
                Switch::Diagnostics,
            ),
        ]
        .spacing(2);
        self.section_card_for("handsfree/behaviour", rows)
            .title(tr("handsfree-behaviour-title"))
            .into_element()
    }

    fn handsfree_privacy_card<'a>(&'a self) -> Element<'a, ParentMessage> {
        let rows = column![
            settings_row(tr("handsfree-privacy-sends"))
                .subtitle(tr("handsfree-privacy-sends-detail"))
                .subtitle_wrap(true)
                .icon("send")
                .into_element(),
            settings_row(tr("handsfree-privacy-local"))
                .subtitle(tr("handsfree-privacy-local-detail"))
                .subtitle_wrap(true)
                .icon("audio-lines")
                .into_element(),
            settings_row(tr("handsfree-privacy-limits"))
                .subtitle(tr("handsfree-privacy-limits-detail"))
                .subtitle_wrap(true)
                .icon("ban")
                .into_element(),
        ]
        .spacing(2);
        self.section_card_for("handsfree/privacy", rows)
            .title(tr("handsfree-privacy-title"))
            .into_element()
    }
}
