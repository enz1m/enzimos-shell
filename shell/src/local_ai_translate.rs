//! Settings › AI › Translation: try an installed translation model.
use super::{Message as ParentMessage, local_ai_settings, settings_row};
use enzimos_shell::i18n::tr;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    combo_box::enz_combo_box,
    text_field::enz_text_field_owned,
};
use iced::{
    Element, Task,
    widget::{column, row},
};
use std::collections::HashMap;
use zbus::zvariant::OwnedValue;

/// One installed translation direction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pair {
    pub source: String,
    pub target: String,
}

#[derive(Default)]
pub(super) struct State {
    pairs: Vec<Pair>,
    pair: usize,
    text: String,
    busy: bool,
    result: Option<Result<(String, u128), String>>,
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Pairs(Vec<Pair>),
    Pair(usize),
    Text(String),
    Run,
    Done(Result<(String, u128), String>),
}

fn send(message: Message) -> ParentMessage {
    ParentMessage::LocalAi(local_ai_settings::Message::Translate(message))
}

/// The language's own name for the codes the catalog offers.
pub(super) fn language(code: &str) -> String {
    match code {
        "en" => "English",
        "de" => "Deutsch",
        "fr" => "Français",
        "es" => "Español",
        "it" => "Italiano",
        "pl" => "Polski",
        "nl" => "Nederlands",
        "pt" => "Português",
        "sv" => "Svenska",
        "hu" => "Magyar",
        other => return other.to_owned(),
    }
    .to_owned()
}

fn sample(language: &str) -> &'static str {
    match language {
        "de" => "Bitte speichern Sie Ihre Änderungen, bevor Sie das Fenster schließen.",
        "fr" => "Veuillez enregistrer vos modifications avant de fermer la fenêtre.",
        "es" => "Guarde los cambios antes de cerrar la ventana.",
        _ => "Please save your changes before you close the window.",
    }
}

/// The Settings channel to the AI broker, or the session bus as a fallback.
async fn connection() -> Result<(zbus::Connection, bool), String> {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let socket = std::path::Path::new(&runtime).join("enzimos-ai/trusted.sock");
        if let Ok(stream) = tokio::net::UnixStream::connect(socket).await
            && let Ok(connection) = zbus::connection::Builder::unix_stream(stream)
                .p2p()
                .build()
                .await
        {
            return Ok((connection, true));
        }
    }
    zbus::Connection::session()
        .await
        .map(|connection| (connection, false))
        .map_err(|error| error.to_string())
}

async fn client() -> Result<enzui_ai::Client, String> {
    connection()
        .await
        .map(|(connection, _)| enzui_ai::Client::with_connection(connection))
}

/// Installed directions from `Translation.ListLanguagePairs`.
pub(super) fn refresh() -> Task<ParentMessage> {
    Task::perform(
        async {
            let (connection, trusted) = connection().await.ok()?;
            let reply = connection
                .call_method(
                    (!trusted).then_some(enzui_ai::BUS_NAME),
                    enzui_ai::OBJECT_PATH,
                    Some("dev.enzim.AI1.Translation"),
                    "ListLanguagePairs",
                    &(HashMap::<&str, zbus::zvariant::Value<'_>>::new(),),
                )
                .await
                .ok()?;
            let pairs: Vec<HashMap<String, OwnedValue>> = reply.body().deserialize().ok()?;
            let text = |entry: &HashMap<String, OwnedValue>, key: &str| {
                entry
                    .get(key)
                    .and_then(|value| String::try_from(value.clone()).ok())
                    .unwrap_or_default()
            };
            Some(
                pairs
                    .iter()
                    .filter(|entry| {
                        entry
                            .get("installed")
                            .and_then(|value| bool::try_from(value).ok())
                            .unwrap_or(false)
                    })
                    .map(|entry| Pair {
                        source: text(entry, "source"),
                        target: text(entry, "target"),
                    })
                    .collect::<Vec<_>>(),
            )
        },
        |pairs| send(Message::Pairs(pairs.unwrap_or_default())),
    )
}

impl State {
    pub(super) fn update(&mut self, message: Message) -> Task<ParentMessage> {
        match message {
            Message::Pairs(pairs) => {
                let current = self.pairs.get(self.pair).cloned();
                self.pairs = pairs;
                self.pair = current
                    .and_then(|pair| self.pairs.iter().position(|p| *p == pair))
                    .unwrap_or(0);
                if self.text.is_empty()
                    && let Some(pair) = self.pairs.get(self.pair)
                {
                    self.text = sample(&pair.source).to_owned();
                }
                Task::none()
            }
            Message::Pair(index) => {
                let previous = self.pairs.get(self.pair).map(|pair| sample(&pair.source));
                self.pair = index.min(self.pairs.len().saturating_sub(1));
                if self.text.is_empty() || previous == Some(self.text.as_str()) {
                    self.text = self
                        .pairs
                        .get(self.pair)
                        .map_or("", |pair| sample(&pair.source))
                        .to_owned();
                }
                self.result = None;
                Task::none()
            }
            Message::Text(text) => {
                self.text = text;
                Task::none()
            }
            Message::Run => {
                let Some(pair) = self.pairs.get(self.pair).cloned() else {
                    return Task::none();
                };
                if self.busy || self.text.trim().is_empty() {
                    return Task::none();
                }
                self.busy = true;
                self.result = None;
                let text = self.text.clone();
                Task::perform(
                    async move {
                        let started = std::time::Instant::now();
                        let client = client().await?;
                        let pending = client
                            .translate(
                                &[text.as_str()],
                                &pair.target,
                                enzui_ai::Options::new().set("source", pair.source.as_str()),
                            )
                            .await
                            .map_err(|error| error.to_string())?;
                        let result = pending.result().await.map_err(|error| error.to_string())?;
                        Ok((
                            result.translations.join("\n"),
                            started.elapsed().as_millis(),
                        ))
                    },
                    |result| send(Message::Done(result)),
                )
            }
            Message::Done(result) => {
                self.busy = false;
                self.result = Some(result);
                Task::none()
            }
        }
    }

    /// The test rows, when a translation model is installed.
    pub(super) fn rows<'a>(&self, live: bool) -> Option<Element<'a, ParentMessage>> {
        if self.pairs.is_empty() {
            return None;
        }
        let directions = self
            .pairs
            .iter()
            .map(|pair| format!("{} → {}", language(&pair.source), language(&pair.target)))
            .collect::<Vec<_>>();
        let direction = enz_combo_box("", directions, None, |_| send(Message::Pair(0)))
            .id("ai-translation-direction".into())
            .aria_label(tr("ai-translation-direction"))
            .on_select_index(|index| send(Message::Pair(index)))
            .selected_index(Some(self.pair))
            .enabled(live && !self.busy)
            .width(220)
            .into_element();
        let field = enz_text_field_owned(
            tr("ai-translation-try-text"),
            "",
            self.text.clone(),
            |text| send(Message::Text(text)),
        )
        .id(iced::widget::Id::new("ai-translation-text"))
        .on_submit(send(Message::Run))
        .into_element();
        let run = enz_button(
            tr(if self.busy {
                "ai-translation-translating"
            } else {
                "ai-translation-translate"
            }),
            send(Message::Run),
        )
        .kind(ButtonKind::Secondary)
        .enabled(live && !self.busy && !self.text.trim().is_empty())
        .into_element();
        let mut rows = column![
            settings_row(tr("ai-translation-try"))
                .subtitle(tr("ai-translation-try-summary"))
                .subtitle_wrap(true)
                .icon("languages")
                .control(direction)
                .into_element(),
            row![field, run]
                .spacing(8)
                .align_y(iced::Alignment::End)
                .padding([4, 12]),
        ]
        .spacing(2);
        if let Some(result) = &self.result {
            rows = rows.push(match result {
                Ok((text, ms)) => settings_row(text.clone())
                    .subtitle(enzimos_shell::tr!("ai-translation-took", "arg0" => ms.to_string()))
                    .subtitle_wrap(true)
                    .into_element(),
                Err(error) => settings_row(tr("ai-translation-failed"))
                    .subtitle(error.clone())
                    .subtitle_wrap(true)
                    .into_element(),
            });
        }
        Some(rows.into())
    }
}
