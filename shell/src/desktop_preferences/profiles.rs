use super::*;

// Once a digest has been observed on multiple connectors it cannot identify
// one unit by itself, even after the second unit is unplugged or after reboot.
pub(super) fn disambiguate(outputs: &mut [ColorSupport], directory: &std::path::Path) {
    use sha2::{Digest, Sha256};
    let mut counts = std::collections::BTreeMap::new();
    for o in outputs.iter() {
        *counts.entry(o.key.clone()).or_insert(0) += 1;
    }
    for o in outputs.iter_mut().filter(|o| !o.key.is_empty()) {
        let marker = directory.join(&o.key);
        if counts[&o.key] > 1 {
            if std::fs::create_dir_all(&marker).is_err() {
                o.failed = true;
            }
        } else if !marker.is_dir() {
            continue;
        }
        o.key = format!("{:x}", Sha256::digest(format!("{}:{}", o.key, o.name)));
    }
}

impl ColorSupport {
    pub(super) fn read_policy(&mut self, states: &str) {
        if states.trim().split(',').any(|entry| entry == "@kms=legacy") {
            self.pq = false;
            self.hdr = false;
            self.driver_hdr = Some(false);
        }
        let tag = |prefix: &str| {
            states.trim().split(',').find_map(|s| {
                let (name, value) = s.strip_prefix(prefix)?.split_once('=')?;
                (name == self.name)
                    .then(|| value.parse::<u64>().ok())
                    .flatten()
            })
        };
        self.connection = tag("@connection:").unwrap_or_default();
        self.paused |= self.connection != 0 && tag("@live:") != Some(self.connection);
        self.pq &= self.connection != 0;
        let value = states
            .trim()
            .split(',')
            .filter_map(|s| s.split_once('='))
            .find(|(name, _)| *name == self.name)
            .map(|(_, v)| v);
        self.wide_override = value
            .and_then(|v| v.split_once(':'))
            .and_then(|(mode, wide)| {
                (mode == self.mode && !mode.is_empty())
                    .then(|| wide.parse().ok())
                    .flatten()
            });
        if self.wide_override.is_none() {
            self.pq = false;
            self.mode = if value == Some("icc") { "icc" } else { "" }.into();
        }
    }

    pub(super) fn manageable(&self) -> bool {
        !self.key.is_empty()
            && !self.disabled
            && !self.paused
            && !self.failed
            && self.wide_override.is_some()
            && matches!(
                self.mode.as_str(),
                "srgb" | "edid" | "adobe" | "dp3" | "wide" | "dcip3" | "hdr"
            )
    }

    pub fn applied_profile(&self) -> Option<&'static str> {
        if self.failed || self.disabled {
            return None;
        }
        if self.matches_mode("srgb") {
            Some("vibrant")
        } else if self
            .natural
            .as_deref()
            .is_some_and(|mode| self.matches_mode(mode))
        {
            Some("natural")
        } else {
            None
        }
    }

    pub(super) fn target(&self, p: &CompositorPreferences) -> &str {
        if self.profile(p) == "natural" {
            self.natural.as_deref().unwrap_or("srgb")
        } else {
            "srgb"
        }
    }

    pub(super) fn matches_mode(&self, mode: &str) -> bool {
        self.mode == mode && self.wide_override == Some(if mode == "edid" { -1 } else { 0 })
    }

    pub(super) fn rule(&self, lua: &mut String, mode: &str) {
        self.rule_with_policy(lua, mode, if mode == "edid" { -1 } else { 0 });
    }
    fn rule_with_policy(&self, lua: &mut String, mode: &str, wide: i32) {
        if valid_output_name(&self.name)
            && matches!(
                mode,
                "srgb" | "edid" | "adobe" | "dp3" | "wide" | "auto" | "hdr" | "hdredid" | "dcip3"
            )
        {
            // EDID mode uses native RGB. The renderer otherwise signals BT.2020 for custom primaries.

            let _ = writeln!(
                lua,
                "hl.monitor({{output = \"{}\", cm = \"{mode}\", supports_hdr = 0, supports_wide_color = {wide}}})",
                self.name
            );
        }
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        !self.key.is_empty()
            && self.name == other.name
            && self.connection == other.connection
            && self.key == other.key
            && !other.disabled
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
        .filter(|o| o.manageable() && !o.using_hdr(p) && !o.matches_mode(o.target(p)))
    {
        let Some(current) = now.iter().find(|c| old.same(c)) else {
            if rollback {
                continue;
            }
            return None;
        };
        let target = if rollback { &old.mode } else { old.target(p) };
        if !current.manageable() {
            return None;
        }
        if rollback {
            if current.mode != old.mode || current.wide_override != old.wide_override {
                old.rule_with_policy(&mut lua, target, old.wide_override?);
            }
        } else if !current.matches_mode(target) {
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
        sync(
            p,
            || self.color_support(),
            |command: String| async move {
                self.request_within(
                    &["eval", &format!("{command}return \"ok\"")],
                    std::time::Duration::from_secs(8),
                )
                .await
                .is_ok_and(|s| s.trim() == "ok")
            },
        )
        .await
    }
}

async fn sync<
    R: Future<Output = Result<Vec<ColorSupport>, String>> + Send,
    W: Future<Output = bool> + Send,
>(
    p: &CompositorPreferences,
    mut read: impl FnMut() -> R + Send,
    mut write: impl FnMut(String) -> W + Send,
) -> Result<Vec<ColorSupport>, String> {
    let before = read().await?;
    let lua = color_lua(p, &before);
    if lua.is_empty() {
        return Ok(before);
    }
    let changed =
        |o: &&ColorSupport| o.manageable() && !o.using_hdr(p) && !o.matches_mode(o.target(p));
    if write(lua).await {
        for _ in 0..10 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let Ok(now) = read().await else { continue };
            match transition(&before, &now, p, false) {
                Some(pending) if pending.is_empty() => return Ok(now),
                None => break,
                _ => {}
            }
        }
    }
    // Never use the pre-apply snapshot as evidence that the same monitor
    // remains attached. Reassert even unchanged rules after a rejected batch.
    let unavailable = || {
        let mut unknown = before.clone();
        for output in &mut unknown {
            output.failed = changed(&&*output);
            output.mode.clear();
            output.wide_override = None;
        }
        Ok(unknown)
    };
    let Ok(mut now) = read().await else {
        return unavailable();
    };
    let mut restore = String::new();
    for old in before.iter().filter(changed) {
        if now.iter().any(|c| old.same(c) && c.manageable()) {
            old.rule_with_policy(
                &mut restore,
                &old.mode,
                old.wide_override.unwrap_or_default(),
            );
        }
    }
    if !restore.is_empty() {
        let accepted = write(restore).await;
        for _ in 0..10 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let Ok(snapshot) = read().await else {
                return unavailable();
            };
            now = snapshot;
            if !accepted || transition(&before, &now, p, true).is_some_and(|lua| lua.is_empty()) {
                break;
            }
        }
    }
    for o in &mut now {
        o.failed |= before.iter().filter(changed).any(|old| old.same(o));
    }
    Ok(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;
    fn screen(name: &str, mode: &str) -> ColorSupport {
        let mut panel = edid::parse(include_bytes!("fixtures/embedded-cta.edid"));
        // The same plausible serial can be programmed into multiple units.
        panel.serial = true;
        describe_color(name, mode, true, panel, Some(true))
    }
    #[tokio::test]
    async fn missing_identity_never_authorises_a_profile_write_or_rollback() {
        let mut missing = screen("DP-1", "edid");
        missing.key.clear();
        missing.natural = None;
        let mut writes = 0;
        sync(
            &CompositorPreferences::default(),
            || ready(Ok(vec![missing.clone()])),
            |_| {
                writes += 1;
                ready(false)
            },
        )
        .await
        .unwrap();
        assert_eq!(writes, 0);
        assert!(!missing.same(&missing.clone()));
        let mut old_plugin = screen("DP-1", "srgb");
        old_plugin.read_policy("");
        assert!(!old_plugin.manageable());
        assert_eq!(old_plugin.applied_profile(), None);
    }

    #[test]
    fn duplicated_serial_is_sticky_but_unique_serial_can_move() {
        let dir = tempfile::tempdir().unwrap();
        let a = screen("DP-1", "srgb");
        let b = screen("DP-2", "srgb");
        let mut solo = [b.clone()];
        disambiguate(&mut solo, dir.path());
        assert_eq!(solo[0].key, a.key);
        let mut pair = [a.clone(), b.clone()];
        disambiguate(&mut pair, dir.path());
        assert_ne!(pair[0].key, pair[1].key);
        disambiguate(&mut solo, dir.path());
        let mut p = CompositorPreferences::default();
        p.color_modes.insert(solo[0].key.clone(), "vibrant".into());
        let mut reversed = [b, a];
        disambiguate(&mut reversed, dir.path());
        assert_eq!(reversed[0].profile(&p), "vibrant");
        assert_eq!(reversed[1].profile(&p), "natural");
    }

    #[tokio::test]
    async fn sync_needs_explicit_policy_and_fresh_identity() {
        let mut p = CompositorPreferences::default();
        let initial = screen("DP-1", "edid");
        p.color_modes.insert(initial.key.clone(), "vibrant".into());
        for (preset, state) in [
            ("", "srgb:0"),
            ("srgb", "icc"),
            ("wide", "wide:0"),
            ("srgb", "srgb:-1"),
        ] {
            let mut observed = screen("DP-1", preset);
            observed.read_policy(&format!("DP-1={state}"));
            assert_eq!(observed.applied_profile(), None);
            let mut reads = [initial.clone(), observed.clone()].into_iter();
            let mut writes = Vec::new();
            let result = sync(
                &p,
                || ready(Ok(vec![reads.next().unwrap_or_else(|| observed.clone())])),
                |cmd| {
                    writes.push(cmd);
                    ready(writes.len() == 1)
                },
            )
            .await
            .unwrap();
            assert!(result[0].failed);
            assert_eq!(result[0].applied_profile(), None);
            if observed.manageable() {
                assert!(writes[1].contains("edid"));
            } else {
                assert_eq!(writes.len(), 1);
            }
        }
        let mut replacement = initial.clone();
        replacement.key = "replacement".into();
        let mut reads = 0;
        let mut writes = 0;
        let result = sync(
            &p,
            || {
                reads += 1;
                ready(match reads {
                    1 => Ok(vec![initial.clone()]),
                    2..=11 => Err("timeout".into()),
                    _ => Ok(vec![replacement.clone()]),
                })
            },
            |_| {
                writes += 1;
                ready(true)
            },
        )
        .await
        .unwrap();
        assert_eq!(writes, 1);
        assert_eq!(result[0].key, "replacement");
        let mut first = Some(initial);
        let mut commands = 0;
        let result = sync(
            &p,
            || {
                ready(
                    first
                        .take()
                        .map(|o| vec![o])
                        .ok_or_else(|| "timeout".into()),
                )
            },
            |_| {
                commands += 1;
                ready(false)
            },
        )
        .await
        .unwrap();
        assert_eq!(commands, 1);
        assert!(result[0].failed && result[0].applied_profile().is_none());
    }
}
