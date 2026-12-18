use super::*;
use std::time::Duration;

const START_LIMIT: Duration = Duration::from_secs(8);
const KEEP_LIMIT: Duration = Duration::from_secs(20);

impl ColorSupport {
    pub(super) fn using_hdr(&self, p: &CompositorPreferences) -> bool {
        self.mode == "hdr" || self.active_pq || p.wants_hdr(&self.key)
    }

    pub fn white(&self, preferences: &CompositorPreferences) -> u16 {
        let ceiling = self.white_limit();
        preferences
            .sdr_white
            .get(&self.key)
            .copied()
            .unwrap_or(203)
            .clamp(80, ceiling)
    }

    pub fn white_limit(&self) -> u16 {
        if self.peak >= 100 {
            self.peak.min(400)
        } else {
            400
        }
    }

    fn hdr_rule(&self, white: u16) -> String {
        let mut metadata = String::new();
        if (80..=10000).contains(&self.peak) {
            let _ = write!(
                metadata,
                ", max_luminance = {}, min_luminance = {:.4}",
                self.peak,
                f64::from(self.minimum) / 10000.
            );
            if self.average > 0 && self.average <= self.peak {
                let _ = write!(metadata, ", max_avg_luminance = {}", self.average);
            }
        }
        format!(
            "hl.monitor({{output = \"{}\", cm = \"hdr\", bitdepth = 10, supports_hdr = 1, supports_wide_color = 1, sdr_max_luminance = {white}{metadata}}})",
            self.name
        )
    }

    pub fn hdr_ready(&self, white: u16) -> bool {
        self.mode == "hdr"
            && self.wide_override == Some(1)
            && self.ten_bit
            && self.active_pq
            && self.bt2020
            && !self.bad_link
            && self.sdr_white == white
    }
}

impl crate::compositor::Compositor {
    async fn profile_request(&self, lua: &str) -> Result<(), String> {
        if !lua.is_empty()
            && self
                .request_within(
                    &["eval", &format!("{lua}\nreturn \"ok\"")],
                    Duration::from_secs(8),
                )
                .await?
                .trim()
                != "ok"
        {
            return Err(tr("shell-colour-modes-were-rejected").into());
        }
        Ok(())
    }

    pub async fn sync_hdr(
        &self,
        p: &CompositorPreferences,
        store: &crate::settings::Store,
        safety: &mut HdrSafety,
    ) -> Result<(), String> {
        safety.pending = true;
        let outputs = self.color_support().await?;
        safety.reserved.clear();
        let mut pending = false;
        let mut changes = vec![];
        if let Some(t) = &p.hdr_trial
            && !outputs.iter().any(|o| t.valid(o))
        {
            safety.disconnect(&t.key);
            changes.push((DisplayChange::FinishHdr(t.clone(), false), None));
        }
        // The plugin synchronously drops overrides on disconnect. Never send
        // recovery commands to another generation, even with an identical EDID.
        for (key, state) in &mut safety.states {
            if state.connection == 0 {
                continue;
            }
            if let Some(o) = outputs.iter().find(|o| o.connection == state.connection) {
                // An unreadable identity does not authorize a write, nor does
                // it prove that an outstanding reset can be forgotten.
                if o.key.is_empty() || o.disabled {
                    pending = true;
                } else if o.key != *key {
                    state.disconnect();
                }
            } else if outputs.iter().any(|o| o.key == *key && o.connection == 0) {
                pending = true;
            } else {
                state.disconnect();
            }
        }
        for snapshot in outputs {
            if snapshot.key.is_empty() || snapshot.disabled || snapshot.connection == 0 {
                pending |= snapshot.forced() || p.wants_hdr(&snapshot.key);
                continue;
            }
            if !p.wants_hdr(&snapshot.key)
                && !snapshot.forced()
                && !safety.states.contains_key(&snapshot.key)
            {
                continue;
            }
            safety.reserved.insert(snapshot.key.clone());
            let Ok(now) = self.color_support().await else {
                pending = true;
                continue;
            };
            let Some(o) = now.iter().find(|o| snapshot.same(o)) else {
                // Keep recovery armed across an incomplete second read.
                pending = true;
                continue;
            };
            let state = safety.states.entry(o.key.clone()).or_default();
            let step = state.step(o, p, Instant::now());
            if let Some(change) = step.change {
                let keep = matches!(change, DisplayChange::FinishHdr(_, true)).then(|| o.clone());
                changes.push((change, keep));
            }
            pending |= step.pending;
            if !step.pending {
                safety.reserved.remove(&snapshot.key);
            }
            if let Some(command) = step.command {
                // A failed IPC reply is ambiguous. Only the next fresh read
                // can complete a transition, never an "ok" from the writer.
                let _ = self.profile_request(&command).await;
            }
        }
        for (change, keep) in changes {
            let store = store.clone();
            let saved = tokio::task::spawn_blocking(move || {
                store.update(crate::settings::Change::Display(change))
            })
            .await
            .map_err(|_| tr("shell-settings-writer-stopped"))??;
            // Do not wait for another unlocked telemetry pass to retire Keep.
            if let Some(o) = keep
                && let Some(state) = safety.states.get_mut(&o.key)
                && let Some(cancel) = state.persisted(&o, &saved.compositor)
            {
                let _ = self.profile_request(&cancel).await;
            }
        }
        safety.pending = pending;
        Ok(())
    }
}

use std::collections::BTreeMap;
use std::time::Instant;

fn nonce() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}
static SESSION: std::sync::LazyLock<u64> = std::sync::LazyLock::new(nonce);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HdrTrial {
    pub key: String,
    session: u64,
    connection: u64,
    pub id: u64,
    pub(super) keep: bool,
}
impl HdrTrial {
    pub fn new(o: &ColorSupport) -> Self {
        Self {
            key: o.key.clone(),
            session: o.session,
            connection: o.connection,
            id: nonce(),
            keep: false,
        }
    }
    fn valid(&self, o: &ColorSupport) -> bool {
        self.session == *SESSION
            && self.connection != 0
            && self.connection == o.connection
            && self.key == o.key
    }
}
impl CompositorPreferences {
    pub fn wants_hdr(&self, key: &str) -> bool {
        self.hdr_enabled.contains(key) || self.hdr_trial.as_ref().is_some_and(|t| t.key == key)
    }
}
impl ColorSupport {
    fn forced(&self) -> bool {
        self.mode == "hdr" || self.active_pq || self.wide_override == Some(1)
    }
    fn guarded(&self, command: String) -> String {
        format!(
            r#"local p=hl.plugin.enzui_sidebar_scene
if not p or not p.colour_state or p.colour_state()["@live:{}"] ~= "{}" then return "stale" end
{}"#,
            self.name, self.connection, command
        )
    }
    // Activation and ordinary profile changes still require @live. Only
    // cancellation and the fixed SDR fallback may run behind a lock screen.
    fn stop_trial(&self, reset: bool) -> String {
        format!(
            r#"local p=hl.plugin.enzui_sidebar_scene
if not p or not p.colour_state or p.colour_state()["@connection:{}"] ~= "{}" then return "stale" end
{}
{}"#,
            self.name,
            self.connection,
            self.cancel_deadline(),
            if reset {
                self.clear_rule()
            } else {
                String::new()
            }
        )
    }
    fn needs_clear(&self, p: &CompositorPreferences) -> bool {
        // After the forced 8-bit step the current format can belong to
        // a directly scanned-out SDR client, including a 10-bit game.
        let client_format = self.direct_scanout && self.matches_mode(self.target(p));
        self.driver_hdr != Some(true)
            || !self.signal_clear
            || (self.ten_bit && !client_format)
            || self.active_pq
            || self.bt2020
            || self.mode == "hdr"
            || self.bad_link
    }
    fn deadline(&self, delay: Duration) -> String {
        format!(
            r#"local name,generation,timeout = "{}","{}",{}
local function reset() {} end
{}
"#,
            self.name,
            self.connection,
            delay.as_millis(),
            self.clear_rule(),
            include_str!("hdr_timeout.lua")
        )
    }
    fn cancel_deadline(&self) -> String {
        format!(
            r#"if enzui_hdr_deadlines then enzui_hdr_deadlines["{}"] = nil end"#,
            self.name
        )
    }
    fn clear_rule(&self) -> String {
        format!(
            "hl.monitor({{output = \"{}\", cm = \"srgb\", bitdepth = 8, supports_hdr = 1, supports_wide_color = 1, sdr_max_luminance = 80, min_luminance = -1, max_luminance = -1, max_avg_luminance = -1}})",
            self.name
        )
    }
    pub fn hdr_message(&self) -> Option<&'static str> {
        match self.hdr_note.as_str() {
            "recovering" => Some("shell-hdr-recovering"),
            "restored" => Some("shell-hdr-failed"),
            "disconnected" => Some("shell-hdr-disconnected"),
            _ => None,
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct HdrSafety {
    pub pending: bool,
    states: BTreeMap<String, State>,
    reserved: std::collections::BTreeSet<String>,
}
impl HdrSafety {
    // Unlock and DPMS-on need not emit a new monitor configuration event.
    // Keep the existing retry subscription alive for skipped SDR changes.
    pub fn observe_profiles(&mut self, p: &CompositorPreferences, outputs: &[ColorSupport]) {
        self.pending |= outputs.iter().any(|o| {
            o.paused
                && !o.disabled
                && !o.key.is_empty()
                && o.wide_override.is_some()
                && !o.using_hdr(p)
                && !o.matches_mode(o.target(p))
        });
    }
    // Hold back only the outputs that are between HDR and SDR. Another
    // display can still change its profile even if a link never recovers.
    pub fn profile_targets(&self, p: &CompositorPreferences) -> CompositorPreferences {
        let mut targets = p.clone();
        targets.hdr_enabled.extend(self.reserved.iter().cloned());
        targets
    }
    fn disconnect(&mut self, key: &str) {
        self.states.insert(
            key.into(),
            State {
                note: "disconnected",
                ..Default::default()
            },
        );
    }
    pub fn annotate(&self, outputs: &mut Vec<ColorSupport>) {
        for o in outputs.iter_mut() {
            o.session = *SESSION;
            if let Some(state) = self.states.get(&o.key) {
                o.hdr_note = state.note.into();
                if let Some(deadline) = state.confirm {
                    o.confirm_seconds =
                        deadline.saturating_duration_since(Instant::now()).as_secs();
                    o.trial_id = state.trial;
                }
            }
        }
        if self
            .states
            .iter()
            .any(|(key, s)| s.note == "disconnected" && !outputs.iter().any(|o| &o.key == key))
        {
            outputs.push(ColorSupport {
                hdr_note: "disconnected".into(),
                ..Default::default()
            });
        }
    }
}
#[derive(Default, Clone, Debug)]
struct State {
    connection: u64,
    trial: u64,
    starting: Option<Instant>,
    confirm: Option<Instant>,
    active: bool,
    recovering: bool,
    failed: bool,
    note: &'static str,
}
#[derive(Default)]
struct Step {
    command: Option<String>,
    change: Option<DisplayChange>,
    pending: bool,
}
impl State {
    fn disconnect(&mut self) {
        let notify = self.recovering || self.starting.is_some() || self.confirm.is_some();
        *self = Self {
            note: if notify { "disconnected" } else { "" },
            ..Default::default()
        };
    }
    fn persisted(&mut self, o: &ColorSupport, saved: &CompositorPreferences) -> Option<String> {
        if self.connection != o.connection || !saved.hdr_enabled.contains(&o.key) {
            return None;
        }
        self.confirm.take().map(|_| o.stop_trial(false))
    }
    fn expired(&self, now: Instant) -> bool {
        self.confirm.is_some_and(|deadline| now >= deadline)
            || self
                .starting
                .is_some_and(|start| now.duration_since(start) >= START_LIMIT)
    }
    fn step(&mut self, o: &ColorSupport, p: &CompositorPreferences, now: Instant) -> Step {
        let trial = p.hdr_trial.as_ref().filter(|t| t.valid(o));
        let wanted = trial.is_some() || p.hdr_enabled.contains(&o.key);
        let mut step = Step {
            pending: true,
            ..Default::default()
        };
        if self.connection != o.connection {
            *self = Self {
                connection: o.connection,
                note: self.note,
                ..Default::default()
            };
        }
        if o.paused && o.connection != 0 && !o.key.is_empty() && !o.disabled {
            if let Some(t) = trial
                && self.trial == t.id
                && self.expired(now)
            {
                self.failed = true;
                self.recovering = true;
                self.confirm = None;
                self.starting = None;
                step.change = Some(DisplayChange::FinishHdr(t.clone(), false));
            }
            if self.recovering
                || (!wanted && (self.active || o.forced() || self.starting.is_some()))
            {
                self.note = "recovering";
                if o.needs_clear(p) {
                    step.command = Some(o.stop_trial(true));
                }
            }
            if trial.is_none() {
                self.starting = None;
            }
            return step;
        }
        if !o.manageable() || o.connection == 0 {
            if trial.is_none() {
                self.starting = None;
            }
            if self.recovering || (!wanted && (self.active || o.forced())) {
                self.note = "recovering";
            }
            return step;
        }
        if let Some(t) = trial
            && self.trial != t.id
            && !self.recovering
        {
            *self = Self {
                connection: o.connection,
                trial: t.id,
                ..Default::default()
            };
        }
        if wanted && !self.recovering && !self.failed {
            let white = o.white(p);
            let expired = self.expired(now);
            // Missing properties can never authorize activation or prove a
            // reset. They must not restart either clock or prevent Off.
            if o.driver_hdr.is_none() && !expired {
                if self.confirm.is_none() && (self.active || o.forced()) {
                    self.starting.get_or_insert(now);
                }
                return step;
            }
            if o.pq && !expired && o.hdr_ready(white) {
                self.starting = None;
                self.note = "";
                self.active = true;
                if let Some(t) = trial {
                    if t.keep && self.confirm.is_some() {
                        step.change = Some(DisplayChange::FinishHdr(t.clone(), true));
                    } else if self.confirm.is_none() {
                        self.confirm = Some(now + KEEP_LIMIT);
                        step.command = Some(o.guarded(o.deadline(KEEP_LIMIT)));
                    }
                } else {
                    if self.confirm.take().is_some() {
                        step.command = Some(o.guarded(o.cancel_deadline()));
                    }
                    step.pending = false;
                }
                return step;
            }
            if o.pq && !expired && !o.bad_link {
                if self.starting.is_none() {
                    self.starting = Some(now);
                    let mut command = String::new();
                    if trial.is_some() && self.confirm.is_none() {
                        command = o.deadline(START_LIMIT);
                    }
                    command.push_str(&o.hdr_rule(white));
                    step.command = Some(o.guarded(command));
                }
                return step;
            }
            self.failed = true;
            self.recovering = true;
        }
        if self.failed && wanted {
            step.change = Some(if let Some(t) = trial {
                DisplayChange::FinishHdr(t.clone(), false)
            } else {
                DisplayChange::HdrOff(o.key.clone())
            });
        }
        self.recovering |=
            self.active || o.forced() || self.starting.is_some() || self.confirm.is_some();
        self.starting = None;
        self.confirm = None;
        if self.recovering {
            self.note = "recovering";
            // Keep HDR support enabled until the renderer has cleared the blob.
            if o.needs_clear(p) {
                step.command = Some(o.stop_trial(true));
                return step;
            }
            if !o.matches_mode(o.target(p)) {
                let mut rule = String::new();
                o.rule(&mut rule, o.target(p));
                step.command = Some(o.guarded(rule));
                return step;
            }
            self.active = false;
            self.recovering = false;
            self.note = if self.failed { "restored" } else { "" };
        }
        step.pending = step.change.is_some();
        step
    }
}
#[test]
fn pq_requires_verified_signalling_and_restores_sdr_preferences() {
    let mut p = CompositorPreferences::default();
    let bytes = include_bytes!("fixtures/embedded-cta.edid");
    let mut o = describe_color("DP-1", "hdr", true, edid::parse(bytes), Some(true));
    assert!(o.pq);
    let mut missing = o.clone();
    missing.key.clear();
    assert!(!missing.manageable() && !missing.same(&missing.clone()));
    let mut legacy = o.clone();
    legacy.read_policy("DP-1=hdr:1,@kms=legacy");
    assert!(!legacy.pq && !legacy.hdr && legacy.driver_hdr == Some(false));
    let mut icc = o.clone();
    icc.read_policy("DP-1=icc");
    assert!(!icc.pq);
    let mut no_triangle = *bytes;
    no_triangle[25..35].fill(0);
    no_triangle[127] = no_triangle[..127]
        .iter()
        .fold(0u8, |s, b| s.wrapping_sub(*b));
    no_triangle[162] = 28;
    no_triangle[254] = no_triangle[129..254]
        .iter()
        .fold(0u8, |s, b| s.wrapping_sub(*b));
    let unknown = edid::parse(&no_triangle);
    assert!(unknown.pq && unknown.gamut.is_none() && !unknown.key.is_empty());
    assert_eq!((o.peak, o.average), (1060, 500));
    assert!(!describe_color("DP-1", "hdr", true, edid::parse(bytes), Some(false)).pq);
    assert!(o.using_hdr(&p)); // Only HDR recovery may change an active PQ output.
    p.hdr_enabled.insert(o.key.clone());
    assert!(color_lua(&p, std::slice::from_ref(&o)).is_empty());
    assert!(!o.hdr_ready(203));
    o.wide_override = Some(1);
    o.active_pq = true;
    o.bt2020 = true;
    o.ten_bit = true;
    o.sdr_white = 203;
    assert!(o.hdr_ready(203));
    o.bad_link = true;
    assert!(!o.hdr_ready(203));
    p.set_display(&DisplayChange::SdrWhite(o.key.clone(), 150));
    assert_eq!(o.white(&p), 150);
    p.set_display(&DisplayChange::HdrOff(o.key.clone()));
    o.mode = "srgb".into();
    o.active_pq = false;
    assert!(color_lua(&p, &[o]).contains("edid"));
}

#[cfg(test)]
mod safety_tests {
    use super::*;
    fn fixture() -> (CompositorPreferences, ColorSupport, HdrTrial) {
        let mut o = describe_color(
            "DP-1",
            "edid",
            true,
            edid::parse(include_bytes!("fixtures/embedded-cta.edid")),
            Some(true),
        );
        o.signal_clear = true;
        o.session = *SESSION;
        o.read_policy("DP-1=edid:-1,@connection:DP-1=7,@live:DP-1=7");
        let mut p = CompositorPreferences::default();
        let t = HdrTrial::new(&o);
        p.set_display(&DisplayChange::TryHdr(t.clone()));
        (p, o, t)
    }
    fn ready(o: &mut ColorSupport) {
        o.mode = "hdr".into();
        o.wide_override = Some(1);
        o.active_pq = true;
        o.ten_bit = true;
        o.bt2020 = true;
        o.sdr_white = 203;
        o.signal_clear = false;
    }
    #[test]
    fn replacement_cannot_inherit_or_receive_stale_rules() {
        let (p, o, t) = fixture();
        let cmd = State::default()
            .step(&o, &p, Instant::now())
            .command
            .unwrap();
        assert!(cmd.contains(r#"["@live:DP-1"] ~= "7""#));
        let mut replacement = o.clone();
        replacement.connection += 1;
        assert!(!o.same(&replacement) && !t.valid(&replacement));
        replacement.key.clear();
        assert!(
            State::default()
                .step(&replacement, &p, Instant::now())
                .command
                .is_none()
        );
        let lifecycle = include_str!("../../../compositor/SidebarLifecycle.inc");
        let listener = lifecycle.split_once("monitorRemovedListener =").unwrap().1;
        assert!(
            listener
                .split_once("if (monitor != output)")
                .unwrap()
                .0
                .contains("forgetColourRule(monitor->m_name)")
        );
    }
    #[test]
    fn off_retries_until_link_blob_and_profile_are_verified() {
        let (mut p, mut o, _) = fixture();
        ready(&mut o);
        p.set_display(&DisplayChange::HdrOff(o.key.clone()));
        let mut state = State::default();
        let now = Instant::now();
        for _ in 0..2 {
            let retry = state.step(&o, &p, now);
            assert!(retry.pending && retry.command.unwrap().contains("bitdepth = 8"));
        }
        let (_, mut reset, _) = fixture();
        reset.signal_clear = false; // unreadable, not cleared
        assert!(state.step(&reset, &p, now).pending);
        reset.signal_clear = true;
        reset.bad_link = true;
        assert!(state.step(&reset, &p, now).pending);
        reset.bad_link = false;
        reset.mode = "srgb".into();
        reset.wide_override = Some(1);
        assert!(
            state
                .step(&reset, &p, now)
                .command
                .unwrap()
                .contains("edid")
        );
        assert!(!state.step(&fixture().1, &p, now).pending);
    }
    #[test]
    fn failed_activation_survives_reload_and_distinguishes_disconnect() {
        let (mut p, mut o, _) = fixture();
        let mut safety = HdrSafety::default();
        let state = safety.states.entry(o.key.clone()).or_default();
        let now = Instant::now();
        assert!(state.step(&o, &p, now).command.is_some());
        o.signal_clear = false;
        let failure = state.step(&o, &p, now + Duration::from_secs(9));
        p.set_display(&failure.change.unwrap());
        assert!(!p.wants_hdr(&o.key));
        let mut display = vec![o.clone()];
        safety.annotate(&mut display);
        assert_eq!(display[0].hdr_message(), Some("shell-hdr-recovering"));
        o.signal_clear = true;
        for _ in 0..2 {
            safety.states.get_mut(&o.key).unwrap().step(&o, &p, now);
            safety.annotate(&mut display);
            let reloaded: Vec<ColorSupport> =
                serde_json::from_value(serde_json::json!(display)).unwrap();
            assert_eq!(reloaded[0].hdr_message(), Some("shell-hdr-failed"));
        }
        safety.disconnect(&o.key);
        display.clear();
        safety.annotate(&mut display);
        assert_eq!(display[0].hdr_message(), Some("shell-hdr-disconnected"));
    }
    #[test]
    fn interrupted_trial_expires_and_only_verified_keep_persists() {
        let (mut p, mut o, t) = fixture();
        let mut restart: CompositorPreferences =
            serde_json::from_value(serde_json::json!(p)).unwrap();
        assert!(restart.hdr_enabled.is_empty());
        restart.hdr_trial.as_mut().unwrap().session ^= 1;
        assert!(
            State::default()
                .step(&o, &restart, Instant::now())
                .command
                .is_none()
        );
        let mut state = State::default();
        let now = Instant::now();
        assert!(state.step(&o, &p, now).command.is_some());
        ready(&mut o);
        assert!(state.step(&o, &p, now + Duration::from_secs(3)).pending);
        let mut timeout = state.clone();
        let revert = timeout.step(&o, &p, now + Duration::from_secs(24));
        assert!(revert.command.unwrap().contains("bitdepth = 8"));
        p.set_display(&DisplayChange::KeepHdr(t));
        assert!(p.hdr_enabled.is_empty());
        p.set_display(
            &state
                .step(&o, &p, now + Duration::from_secs(4))
                .change
                .unwrap(),
        );
        assert!(p.hdr_trial.is_none() && p.hdr_enabled.contains(&o.key));
        o.paused = true;
        let cancel = state.persisted(&o, &p).unwrap();
        assert!(cancel.contains("@connection:DP-1") && !cancel.contains("hl.monitor"));
        assert!(state.confirm.is_none());
        let later = now + Duration::from_secs(30);
        assert!(state.step(&o, &p, later).command.is_none());
        o.paused = false;
        let kept = state.step(&o, &p, later);
        assert!(kept.change.is_none() && kept.command.is_none() && !kept.pending);
    }
    #[test]
    fn sdr_keeps_automatic_scanout() {
        assert!(
            include_str!("../../../config/hyprland.lua")
                .contains("direct_scanout = \"auto\", cm_auto_hdr = 0")
        );
    }
    #[test]
    fn lock_and_power_off_defer_failure_and_resume_fresh() {
        let (mut p, mut o, _) = fixture();
        p.hdr_trial = None;
        p.hdr_enabled.insert(o.key.clone());
        let mut state = State::default();
        let now = Instant::now();
        state.step(&o, &p, now);
        o.read_policy("DP-1=edid:-1,@connection:DP-1=7");
        o.bad_link = true;
        let locked = state.step(&o, &p, now + Duration::from_secs(30));
        assert!(locked.pending && locked.command.is_none() && locked.change.is_none());
        let asleep = color_support(&serde_json::json!([{"name":"DP-1","dpmsStatus":false}]));
        assert!(asleep[0].paused);
        let resumed = state.step(&fixture().1, &p, now + Duration::from_secs(45));
        assert!(resumed.change.is_none() && resumed.command.unwrap().contains("bitdepth = 10"));
    }

    #[test]
    fn missing_drm_cannot_cancel_deadlines_or_off() {
        for (confirm, off) in [(false, false), (true, false), (true, true), (false, true)] {
            let (mut p, mut o, _) = fixture();
            let now = Instant::now();
            let mut state = State::default();
            let start = state.step(&o, &p, now).command.unwrap();
            ready(&mut o);
            if confirm {
                let prompt = state.step(&o, &p, now + Duration::from_secs(2));
                assert!(prompt.command.unwrap().contains("20000"));
            }
            o.driver_hdr = None;
            o.pq = false;
            o.active_pq = false;
            o.bt2020 = false;
            if off {
                p.set_display(&DisplayChange::HdrOff(o.key.clone()));
            } else {
                let wait = state.step(&o, &p, now + Duration::from_secs(4));
                assert!(wait.pending && wait.command.is_none());
            }
            let at = now
                + Duration::from_secs(if off {
                    4
                } else if confirm {
                    23
                } else {
                    9
                });
            let expired = state.step(&o, &p, at);
            assert!(expired.pending && expired.command.unwrap().contains("bitdepth = 8"));
            assert!(start.contains("hl.timer") && start.contains("8000"));
            if let Some(change) = expired.change {
                p.set_display(&change);
            }
            assert!(!p.wants_hdr(&o.key));
            let (_, mut reset, _) = fixture();
            reset.driver_hdr = None;
            reset.pq = false;
            assert!(state.step(&reset, &p, at).pending);
            assert_eq!(state.note, "recovering");
            reset.driver_hdr = Some(true);
            assert!(!state.step(&reset, &p, at).pending);
            assert!(!state.recovering);
        }
    }
    #[test]
    fn locked_sdr_hotplug_retries_without_an_hdr_choice() {
        let p = CompositorPreferences::default();
        let (_, mut o, _) = fixture();
        o.mode = "srgb".into();
        o.pq = false;
        o.read_policy("DP-1=srgb:0,@connection:DP-1=7");
        let mut safety = HdrSafety::default();
        let outputs = std::slice::from_ref(&o);
        assert!(color_lua(&p, outputs).is_empty());
        safety.observe_profiles(&p, outputs);
        assert!(safety.pending);
        o.paused = false;
        o.read_policy("DP-1=srgb:0,@connection:DP-1=7,@live:DP-1=7");
        assert!(color_lua(&p, &[o]).contains("edid"));
        let mut next = HdrSafety::default();
        next.observe_profiles(&p, &[fixture().1]);
        assert!(!next.pending);
    }

    #[test]
    fn ten_bit_sdr_scanout_does_not_restart_recovery() {
        let (mut p, mut o, _) = fixture();
        ready(&mut o);
        p.set_display(&DisplayChange::HdrOff(o.key.clone()));
        let mut state = State::default();
        let now = Instant::now();
        assert!(
            state
                .step(&o, &p, now)
                .command
                .unwrap()
                .contains("bitdepth = 8")
        );
        let (_, mut reset, _) = fixture();
        reset.mode = "srgb".into();
        reset.wide_override = Some(1);
        // The forced clearing step must still use an 8-bit buffer.
        reset.ten_bit = true;
        assert!(
            state
                .clone()
                .step(&reset, &p, now)
                .command
                .unwrap()
                .contains("bitdepth = 8")
        );
        reset.ten_bit = false;
        assert!(
            state
                .step(&reset, &p, now)
                .command
                .unwrap()
                .contains("edid")
        );
        let observed = color_support(
            &serde_json::json!([{"name":"DP-1","currentFormat":"XRGB2101010","directScanoutTo":"7fab12"}]),
        );
        let mut game = observed[0].clone();
        game.key = o.key.clone();
        game.natural = Some("edid".into());
        game.mode = "edid".into();
        game.read_policy("DP-1=edid:-1,@connection:DP-1=7,@live:DP-1=7");
        game.driver_hdr = Some(true);
        game.signal_clear = true;
        assert!(game.ten_bit && game.direct_scanout);
        let mut uncleared = game.clone();
        uncleared.signal_clear = false;
        assert!(
            state
                .clone()
                .step(&uncleared, &p, now)
                .command
                .unwrap()
                .contains("bitdepth = 8")
        );
        for _ in 0..3 {
            let settled = state.step(&game, &p, now);
            assert!(!settled.pending && settled.command.is_none());
        }
        game.active_pq = true;
        game.signal_clear = false;
        assert!(
            state
                .step(&game, &p, now)
                .command
                .unwrap()
                .contains("bitdepth = 8")
        );
    }
    #[test]
    fn trial_expiry_can_only_reset_the_original_locked_connection() {
        for confirm in [false, true] {
            let (mut p, mut o, _) = fixture();
            let now = Instant::now();
            let mut state = State::default();
            let start = state.step(&o, &p, now);
            ready(&mut o);
            let timer = if confirm {
                state.step(&o, &p, now + Duration::from_secs(2))
            } else {
                start
            };
            o.paused = true;
            let expired = state.step(&o, &p, now + Duration::from_secs(24));
            let reset = expired.command.unwrap();
            assert!(reset.contains("@connection:DP-1") && reset.contains("bitdepth = 8"));
            assert!(!reset.contains("bitdepth = 10"));
            assert!(!timer.command.unwrap().contains(r#"state["@live:"#));
            p.set_display(&expired.change.unwrap());
            assert!(!p.wants_hdr(&o.key));
            o.connection += 1;
            o.key.clear();
            assert!(state.step(&o, &p, now).command.is_none());
        }
    }
}
