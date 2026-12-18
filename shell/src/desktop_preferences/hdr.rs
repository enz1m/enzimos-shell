use super::*;
use std::time::Duration;

impl ColorSupport {
    pub(super) fn using_hdr(&self, p: &CompositorPreferences) -> bool {
        self.pq && self.mode == "hdr" && p.hdr_enabled.contains(&self.key)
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

    async fn wait_for_profile(
        &self,
        output: &ColorSupport,
        white: Option<u16>,
    ) -> Result<(), String> {
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let outputs = self.color_support().await?;
            let Some(current) = outputs.iter().find(|c| output.same(c)) else {
                break;
            };
            if white.map_or_else(
                || {
                    current.driver_hdr.is_some()
                        && !current.ten_bit
                        && !current.active_pq
                        && !current.bt2020
                        && current.mode == "srgb"
                },
                |w| current.hdr_ready(w),
            ) {
                return Ok(());
            }
        }
        Err(tr("shell-colour-modes-were-rejected").into())
    }

    async fn restore_sdr(
        &self,
        output: &ColorSupport,
        p: &CompositorPreferences,
    ) -> Result<(), String> {
        // A hotplug during activation must not reset a replacement monitor.
        if !self
            .color_support()
            .await?
            .iter()
            .any(|current| output.same(current) && current.manageable())
        {
            return Ok(());
        }
        // The renderer only clears HDR metadata while the monitor still allows HDR.
        self.profile_request(&format!("hl.monitor({{output = \"{}\", cm = \"srgb\", bitdepth = 8, supports_hdr = 1, supports_wide_color = 1, sdr_max_luminance = 80, min_luminance = -1, max_luminance = -1, max_avg_luminance = -1}})",output.name)).await?;
        self.wait_for_profile(output, None).await?;
        let mut rule = String::new();
        output.rule(&mut rule, output.target(p));
        self.profile_request(&rule).await
    }

    pub async fn sync_hdr(
        &self,
        p: &CompositorPreferences,
        store: &crate::settings::Store,
    ) -> Result<(), String> {
        for output in self.color_support().await? {
            if !output.manageable() {
                continue;
            }
            if output.pq && p.hdr_enabled.contains(&output.key) {
                let white = output.white(p);
                if output.hdr_ready(white) {
                    continue;
                }
                if !output.bad_link
                    && self.profile_request(&output.hdr_rule(white)).await.is_ok()
                    && self.wait_for_profile(&output, Some(white)).await.is_ok()
                {
                    continue;
                }
                let reset = self.restore_sdr(&output, p).await;
                {
                    let store = store.clone();
                    let change =
                        crate::settings::Change::Display(DisplayChange::Hdr(output.key, false));
                    tokio::task::spawn_blocking(move || store.update(change))
                        .await
                        .map_err(|_| tr("shell-settings-writer-stopped"))??;
                }
                reset?;
                return Err(tr("shell-hdr-failed").into());
            } else if output.mode == "hdr" || output.active_pq {
                self.restore_sdr(&output, p).await?;
            }
        }
        Ok(())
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
    assert!(!o.using_hdr(&p));
    p.set_display(&DisplayChange::Hdr(o.key.clone(), true));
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
    p.set_display(&DisplayChange::Hdr(o.key.clone(), false));
    assert!(color_lua(&p, &[o]).contains("edid"));
}
