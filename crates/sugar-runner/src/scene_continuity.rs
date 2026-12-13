use std::time::{Duration, Instant};

use serde::Serialize;
use sugar_core::PageId;

use crate::Diagnosis;

const PAGE_GRACE: Duration = Duration::from_millis(1500);
// The longest observed Battle → Unknown → Battle dropout was 6.532 seconds.
const BATTLE_GRACE: Duration = Duration::from_secs(7);

/// A short gap in page recognition. This is display metadata, never a rule input.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneTransition {
    Identifying,
    PageChange,
    Battle,
}

#[cfg(test)]
mod tests {
    use sugar_core::{
        CrystalSpend, Engine, EngineConfig, EngineStep, FrameSnapshot, MotionFingerprint, Recovery,
        RuleDecision, WaitReason,
    };

    use super::*;

    fn diagnosis(frame: FrameSnapshot) -> Diagnosis {
        Diagnosis {
            frame,
            transition: None,
            source_size: [1280, 720],
            proof: None,
            missing: vec![],
            input_rotation: None,
            ocr_available: false,
            evidence: None,
            last_decision: None,
            timing: None,
        }
    }

    #[test]
    fn observed_battle_dropouts_keep_context_until_battle_or_settlement_is_back() {
        // The gaps and destination pages come from the saved 0.2.14 performance trace.
        for (gap_ms, next) in [
            (105, PageId::Battle),
            (3465, PageId::Battle),
            (3259, PageId::Settlement),
            (6532, PageId::Battle),
        ] {
            let start = Instant::now();
            let mut display = SceneContinuity::default();
            display.annotate(
                &mut diagnosis(FrameSnapshot::known(1, PageId::Battle)),
                start,
            );
            let raw = FrameSnapshot::unknown(2, Some(MotionFingerprint(42)));
            let mut unknown = diagnosis(raw);
            display.annotate(&mut unknown, start + Duration::from_millis(gap_ms - 1));
            assert_eq!(unknown.transition, Some(SceneTransition::Battle));
            assert_eq!(unknown.frame, raw);
            let mut known = diagnosis(FrameSnapshot::known(3, next));
            display.annotate(&mut known, start + Duration::from_millis(gap_ms));
            assert_eq!(known.transition, None);
            assert_eq!(known.frame.page, next);
        }
    }

    #[test]
    fn repeated_unrecognized_frames_expire_and_still_reach_real_recovery() {
        let mut display = SceneContinuity::default();
        let mut engine = Engine::new(EngineConfig::default(), 0);
        let start = Instant::now();
        for (sequence, ms) in [(1, 0), (2, 150)] {
            let mut known = diagnosis(FrameSnapshot::known(sequence, PageId::Battle));
            display.annotate(&mut known, start + Duration::from_millis(ms));
            engine.on_frame(ms, known.frame, |_| RuleDecision::Idle);
        }
        for (sequence, ms, phase) in [
            (3, 300, Some(SceneTransition::Battle)),
            (4, 7149, Some(SceneTransition::Battle)),
            (5, 7150, None),
        ] {
            let mut unknown = diagnosis(FrameSnapshot::unknown(
                sequence,
                Some(MotionFingerprint(42)),
            ));
            display.annotate(&mut unknown, start + Duration::from_millis(ms));
            assert_eq!(unknown.transition, phase);
            assert_eq!(
                engine.on_frame(ms, unknown.frame, |_| panic!("unknown frame ran a rule")),
                EngineStep::Wait(WaitReason::Unknown)
            );
        }
        let last = FrameSnapshot::unknown(6, Some(MotionFingerprint(42)));
        assert!(
            matches!(engine.on_frame(50_300, last, |_| panic!("unknown frame ran a rule")),
            EngineStep::Recover(intent) if intent.reason == Recovery::StaticUnknown)
        );
    }

    #[test]
    fn startup_and_page_change_are_brief_and_never_hide_safety_evidence() {
        let mut display = SceneContinuity::default();
        let start = Instant::now();
        let mut unknown = diagnosis(FrameSnapshot::unknown(1, None));
        display.annotate(&mut unknown, start);
        assert_eq!(unknown.transition, Some(SceneTransition::Identifying));
        display.annotate(&mut unknown, start + PAGE_GRACE);
        assert_eq!(unknown.transition, None);

        let next = start + Duration::from_secs(2);
        display.annotate(&mut diagnosis(FrameSnapshot::known(2, PageId::Route)), next);
        display.annotate(&mut unknown, next + Duration::from_millis(700));
        assert_eq!(unknown.transition, Some(SceneTransition::PageChange));
        unknown.frame.flags.crystal_spend = Some(CrystalSpend::ConfirmOnly);
        display.annotate(&mut unknown, next + Duration::from_millis(800));
        assert_eq!(unknown.transition, None);
        unknown.frame.flags.crystal_spend = None;
        unknown.frame.flags.network_retry = true;
        display.annotate(&mut unknown, next + Duration::from_millis(900));
        assert_eq!(unknown.transition, None);
        unknown.frame.flags.network_retry = false;
        display.annotate(&mut unknown, next + PAGE_GRACE);
        assert_eq!(unknown.transition, None);
    }
}

#[derive(Default)]
pub struct SceneContinuity {
    first_frame: Option<Instant>,
    last_complete: Option<(PageId, Instant)>,
}

impl SceneContinuity {
    pub fn annotate(&mut self, diagnosis: &mut Diagnosis, captured_at: Instant) {
        let frame = diagnosis.frame;
        let first = *self.first_frame.get_or_insert(captured_at);
        if frame.is_complete() {
            self.last_complete = Some((frame.page, captured_at));
        }
        diagnosis.transition = None;
        if frame.page != PageId::Unknown
            || frame.flags.network_retry
            || frame.flags.crystal_spend.is_some()
        {
            return;
        }

        let (transition, since, grace) = match self.last_complete {
            Some((PageId::Battle, at)) => (SceneTransition::Battle, at, BATTLE_GRACE),
            Some((_, at)) => (SceneTransition::PageChange, at, PAGE_GRACE),
            None => (SceneTransition::Identifying, first, PAGE_GRACE),
        };
        if captured_at.saturating_duration_since(since) < grace {
            diagnosis.transition = Some(transition);
        }
    }
}
