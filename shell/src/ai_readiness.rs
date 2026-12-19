//! Whether on-device AI is still being set up, for the Assistant: the
//! first-login model download and the speed test that follows it.

use crate::ai_calibration_activity::Running;
use crate::ai_recommended::BATCH;
use crate::local_ai::{
    self,
    download::{Phase, Reading},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// The download job started and is reading the model catalog.
    Preparing,
    Downloading {
        percent: u8,
    },
    /// The speed test is running; the model is busy until it ends.
    Optimizing {
        step: u64,
        total: u64,
    },
    /// The download stopped before a text model arrived; its reason.
    Failed(String),
}

/// `batch` is the recommended download's record, `calibration` a running
/// speed test and `text_model` whether a local text model is registered.
#[must_use]
pub fn decide(
    batch: Option<&Reading>,
    calibration: Option<Running>,
    text_model: bool,
) -> Readiness {
    if let Some(Running { step, total, .. }) = calibration {
        return Readiness::Optimizing { step, total };
    }
    if text_model {
        return Readiness::Ready;
    }
    match batch.map(|reading| &reading.phase) {
        Some(Phase::Queued) => Readiness::Preparing,
        Some(Phase::Downloading { done, total }) => Readiness::Downloading {
            percent: if *total == 0 {
                0
            } else {
                (done.saturating_mul(100) / total).min(100) as u8
            },
        },
        Some(Phase::Verifying) => Readiness::Downloading { percent: 100 },
        Some(Phase::Failed(reason)) => Readiness::Failed(reason.clone()),
        _ => Readiness::Ready,
    }
}

/// Reads the current state; blocks briefly on the AI service. Without local
/// AI, or with no setup under way, the Assistant is ready as it is.
#[must_use]
pub fn read() -> Readiness {
    if !local_ai::enabled() {
        return Readiness::Ready;
    }
    let batch = local_ai::download::reading(BATCH);
    let text_model = local_ai::read_inference().is_ok_and(|inference| !inference.models.is_empty());
    decide(
        batch.as_ref(),
        crate::ai_calibration_activity::current(),
        text_model,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(phase: Phase) -> Reading {
        Reading {
            model: BATCH.to_owned(),
            phase,
            worker: 1,
            start: 1,
        }
    }

    #[test]
    fn the_assistant_waits_only_for_what_it_needs() {
        let downloading = batch(Phase::Downloading {
            done: 42,
            total: 100,
        });
        assert_eq!(
            decide(Some(&downloading), None, false),
            Readiness::Downloading { percent: 42 }
        );
        // A text model that already arrived is enough, while voice and photo
        // models still download.
        assert_eq!(decide(Some(&downloading), None, true), Readiness::Ready);
        assert_eq!(
            decide(Some(&batch(Phase::Queued)), None, false),
            Readiness::Preparing
        );
        assert_eq!(
            decide(
                None,
                Some(Running {
                    step: 3,
                    total: 7,
                    run: None
                }),
                true
            ),
            Readiness::Optimizing { step: 3, total: 7 }
        );
        assert_eq!(
            decide(Some(&batch(Phase::Failed("offline".into()))), None, false),
            Readiness::Failed("offline".into())
        );
        // An old failure no longer matters once a model is installed.
        assert_eq!(
            decide(Some(&batch(Phase::Failed("offline".into()))), None, true),
            Readiness::Ready
        );
        assert_eq!(decide(None, None, false), Readiness::Ready);
    }
}
