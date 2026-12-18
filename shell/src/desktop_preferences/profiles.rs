use super::*;

impl ColorSupport {
    pub(super) fn target(&self, p: &CompositorPreferences) -> &str {
        if self.profile(p) == "natural" {
            self.natural.as_deref().unwrap_or("srgb")
        } else {
            "srgb"
        }
    }

    pub(super) fn matches_mode(&self, mode: &str) -> bool {
        self.mode == mode || (self.mode == "auto" && mode == "srgb")
    }

    pub(super) fn rule(&self, lua: &mut String, mode: &str) {
        if valid_output_name(&self.name)
            && matches!(
                mode,
                "srgb" | "edid" | "adobe" | "dp3" | "wide" | "auto" | "hdr" | "hdredid" | "dcip3"
            )
        {
            // EDID mode uses native RGB. The renderer otherwise signals BT.2020 for custom primaries.
            let wide = if mode == "edid" { -1 } else { 0 };
            let _ = writeln!(
                lua,
                "hl.monitor({{output = \"{}\", cm = \"{mode}\", supports_wide_color = {wide}}})",
                self.name
            );
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.name == other.name && self.key == other.key && !other.disabled
    }
}

pub(super) fn transition(
    before: &[ColorSupport],
    now: &[ColorSupport],
    p: &CompositorPreferences,
    rollback: bool,
) -> Option<String> {
    let mut lua = String::new();
    for old in before
        .iter()
        .filter(|o| !o.disabled && !o.matches_mode(o.target(p)))
    {
        let Some(current) = now.iter().find(|c| old.same(c)) else {
            if rollback {
                continue;
            }
            return None;
        };
        let target = if rollback { &old.mode } else { old.target(p) };
        if !current.matches_mode(target) {
            current.rule(&mut lua, target);
        }
    }
    Some(lua)
}

impl crate::compositor::Compositor {
    pub async fn sync_profiles(
        &self,
        p: &CompositorPreferences,
    ) -> Result<Vec<ColorSupport>, String> {
        let before = self.color_support().await?;
        let lua = color_lua(p, &before);
        if lua.is_empty() {
            return Ok(before);
        }
        let mut now = before.clone();
        for rollback in [false, true] {
            let command = if rollback {
                // Reassert even unchanged presets. The failed batch can still
                // have queued a refresh or changed the signalling override.
                let mut restore = String::new();
                for old in before.iter().filter(|o| !o.disabled && !o.matches_mode(o.target(p))) {
                    if now.iter().any(|c| old.same(c)) {
                        old.rule(&mut restore, &old.mode);
                    }
                }
                restore
            } else {
                lua.clone()
            };
            let accepted = command.is_empty()
                || self
                    .request_within(
                        &["eval", &format!("{command}return \"ok\"")],
                        std::time::Duration::from_secs(8),
                    )
                    .await
                    .is_ok_and(|s| s.trim() == "ok");
            for _ in 0..10 {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                let Ok(current) = self.color_support().await else {
                    continue;
                };
                now = current;
                if !accepted {
                    break;
                }
                match transition(&before, &now, p, rollback) {
                    Some(pending) if pending.is_empty() && !rollback => return Ok(now),
                    Some(pending) if !pending.is_empty() => continue,
                    _ => break,
                }
            }
        }
        let mut outputs = self.color_support().await?;
        for output in &mut outputs {
            output.failed = before
                .iter()
                .any(|o| o.same(output) && !o.matches_mode(o.target(p)));
        }
        Ok(outputs)
    }
}
