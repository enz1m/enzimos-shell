use super::{
    model::{Closed, Key, Model},
    origin::Origin,
    payload::{Action, Draft, Urgency, text},
};
use crate::compositor::Compositor;
use enzimos_shell::i18n::tr;
use serde::Deserialize;
use std::{collections::BTreeMap, time::Instant};

pub(super) const SHOW: &str = "show";

#[derive(Deserialize)]
pub(super) struct Dialog {
    id: String,
    class: String,
    title: String,
}

impl Dialog {
    fn into_draft(self) -> Draft {
        let body = [self.title, self.class]
            .into_iter()
            .filter_map(|value| text(&value, 128, false).ok())
            .find(|value| !value.trim().is_empty())
            .unwrap_or_else(|| tr("shell-fullscreen-prompt-fallback").into());
        Draft {
            app_name: "enzimOS".into(),
            requested_icon: String::new(),
            desktop_entry: None,
            replaces: 0,
            summary: tr("shell-fullscreen-prompt-title").into(),
            body,
            actions: vec![Action {
                key: SHOW.into(),
                label: tr("shell-fullscreen-prompt-show").into(),
            }],
            reply: None,
            image: None,
            urgency: Urgency::Critical,
            resident: false,
            transient: true,
            suppress_sound: false,
            timeout_ms: 0,
            value: None,
            on_call: false,
            saved_file: None,
            ringing: false,
        }
    }
}

#[derive(Default)]
pub(super) struct Prompts(BTreeMap<u64, Option<Key>>);

impl Prompts {
    pub(super) fn sync(
        &mut self,
        model: &mut Model,
        dialogs: Vec<Dialog>,
        now: Instant,
        wall_ms: u64,
    ) -> Result<Vec<Closed>, String> {
        let dialogs: BTreeMap<_, _> = dialogs
            .into_iter()
            .filter_map(|dialog| Some((u64::from_str_radix(&dialog.id, 16).ok()?, dialog)))
            .collect();
        let mut closed = Vec::new();
        self.0.retain(|id, key| {
            let keep = dialogs.contains_key(id);
            if !keep && let Some(key) = key {
                closed.extend(model.dismiss(*key, wall_ms));
            }
            keep
        });
        for (id, dialog) in dialogs {
            if let std::collections::btree_map::Entry::Vacant(slot) = self.0.entry(id) {
                let posted = model.post(
                    Origin::internal("key-round")?,
                    dialog.into_draft(),
                    now,
                    wall_ms,
                    true,
                )?;
                slot.insert(posted.notification.map(|notice| notice.key));
                closed.extend(posted.closed);
            }
        }
        Ok(closed)
    }

    pub(super) fn id_for(&self, key: Key) -> Option<u64> {
        self.0
            .iter()
            .find_map(|(id, stored)| (*stored == Some(key)).then_some(*id))
    }
}

pub(super) async fn reveal(compositor: &Compositor, id: u64) -> Result<(), String> {
    let action = format!("hl.dsp.window.reveal_deferred_dialog({{window='stableid:{id:x}'}})");
    match compositor.request(&["dispatch", &action]).await {
        Ok(reply) if reply.trim() == "ok" => Ok(()),
        _ => Err(tr("shell-notification-action-is-unavailable-or-invalid").into()),
    }
}
