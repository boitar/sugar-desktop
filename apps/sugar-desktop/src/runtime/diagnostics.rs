use std::collections::VecDeque;

use serde_json::{Value, json};
use sugar_runner::{FrameTiming, InputTiming, TimingEvent};

use super::RuntimeEvent;

const PRIOR_INPUT_LIMIT: usize = 4;

#[derive(Default)]
pub(super) struct History {
    frames: VecDeque<FrameTiming>,
    inputs: VecDeque<InputTiming>,
    events: VecDeque<RuntimeEvent>,
    dropped: u64,
}

fn push<T>(queue: &mut VecDeque<T>, value: T, limit: usize) {
    if queue.len() == limit {
        queue.pop_front();
    }
    queue.push_back(value);
}

impl History {
    pub(super) fn timing(&mut self, event: &TimingEvent) {
        match event {
            TimingEvent::Frame(frame) => push(&mut self.frames, frame.clone(), 256),
            TimingEvent::Input(input) => push(&mut self.inputs, input.clone(), 80),
        }
    }

    pub(super) fn event(&mut self, event: &RuntimeEvent) {
        if event.kind != "status" {
            push(&mut self.events, event.clone(), 128);
        }
    }

    pub(super) fn dropped(&mut self, count: u64) {
        self.dropped = self.dropped.saturating_add(count);
    }

    pub(super) fn snapshot(&self, saved: Option<&FrameTiming>) -> Value {
        self.timeline(saved, false, None)
    }

    pub(super) fn for_incident(
        &self,
        saved: Option<&FrameTiming>,
        run_start: Option<(u64, u64)>,
    ) -> Value {
        self.timeline(saved.or_else(|| self.frames.back()), true, run_start)
    }

    fn timeline(
        &self,
        saved: Option<&FrameTiming>,
        incident: bool,
        run_start: Option<(u64, u64)>,
    ) -> Value {
        let start_us = run_start.map_or(0, |(_, offset)| offset);
        let minimum_us = saved.map_or(0, |saved| saved.capture_end_us.saturating_sub(30_000_000));
        let frames: Vec<_> = self
            .frames
            .iter()
            .filter(|frame| {
                saved.is_some_and(|saved| {
                    frame.session_start_unix_us == saved.session_start_unix_us
                        && frame.capture_end_us >= minimum_us.max(start_us)
                        && frame.capture_end_us < saved.capture_end_us
                        && frame
                            .sequence
                            .zip(saved.sequence)
                            .is_none_or(|(frame, saved)| frame < saved)
                })
            })
            .collect();
        let matching_inputs = self.inputs.iter().filter(|input| {
            saved.is_some_and(|saved| {
                input.session_start_unix_us == saved.session_start_unix_us
                    && input.dispatch_start_us >= start_us
                    && input
                        .sequence
                        .zip(saved.sequence)
                        .is_some_and(|(source, sequence)| {
                            source < sequence && input.dispatch_start_us <= saved.capture_end_us
                                || source == sequence && saved.attempt_id == Some(input.attempt_id)
                        })
            })
        });
        let inputs: Vec<_> = matching_inputs
            .clone()
            .filter(|input| input.dispatch_start_us >= minimum_us)
            .collect();
        let mut prior_inputs: Vec<_> = matching_inputs
            .rev()
            .filter(|input| input.dispatch_start_us < minimum_us)
            .take(PRIOR_INPUT_LIMIT)
            .collect();
        prior_inputs.reverse();
        let same_frame = inputs.iter().rev().find(|input| {
            saved.is_some_and(|saved| {
                saved.sequence == input.sequence && saved.attempt_id == Some(input.attempt_id)
            })
        });
        let captured_ms = saved.map(|frame| {
            frame
                .session_start_unix_us
                .saturating_add(frame.capture_end_us)
                / 1000
        });
        let recent = captured_ms
            .unwrap_or_else(super::model::epoch_ms)
            .saturating_sub(30_000);
        // Events have millisecond precision. Exclude the boundary millisecond
        // when it contains both time before Start and time in the new run.
        let recent = recent.max(run_start.map_or(0, |(epoch, offset)| {
            epoch.saturating_add(offset).div_ceil(1000)
        }));
        let events = self.events.iter().filter(|event| {
            event.time_ms >= recent && captured_ms.is_none_or(|captured| {
                event.time_ms <= captured || saved.and_then(|frame| frame.sequence).is_some_and(|sequence| {
                    event.data["frame"]["sequence"].as_u64() == Some(sequence)
                })
            })
        }).map(|event| {
            if incident && matches!(event.kind, "error" | "connection" | "diagnostic" | "control") {
                // Runtime errors may contain local paths or device serials.
                json!({"timeMs": event.time_ms, "kind": event.kind, "stage": event.data["stage"]})
            } else {
                json!(event)
            }
        }).collect::<Vec<_>>();
        json!({
            "previousFrames": frames,
            "recentInputs": inputs,
            "priorInputs": prior_inputs,
            "lastInput": inputs.last().or_else(|| prior_inputs.last()),
            "savedFrameInput": same_frame,
            "recentSessionEvents": events,
            "droppedRunnerEvents": self.dropped,
        })
    }
}

pub(super) fn frame_timing(timing: &FrameTiming) -> Value {
    let difference = |start: Option<u64>, end: Option<u64>| {
        start
            .zip(end)
            .and_then(|(start, end)| end.checked_sub(start))
    };
    json!({
        "timestamps": timing,
        "durationUs": {
            "scheduleLate": timing.capture_start_us.saturating_sub(timing.capture_due_us),
            "capture": timing.capture_end_us.saturating_sub(timing.capture_start_us),
            "observerQueue": difference(Some(timing.capture_end_us), timing.observer_start_us),
            "recognition": difference(timing.observer_start_us, timing.observer_end_us),
            "observerReturn": difference(timing.observer_end_us, timing.observation_received_us),
            "decision": difference(timing.decision_start_us, timing.decision_end_us),
        }
    })
}

pub(super) fn frame_description(diagnosis: &sugar_runner::Diagnosis) -> Value {
    use sugar_core::{CrystalSpend, EngineStep, WaitReason};

    let frame = diagnosis.frame;
    let decision = diagnosis.last_decision.as_ref().map(|decision| {
        let mut value = match &decision.step {
            EngineStep::Wait(WaitReason::BackoffUntil(until)) => json!({
                "kind": "wait", "reason": "BackoffUntil", "untilRunnerMs": until,
            }),
            EngineStep::Wait(reason) => {
                json!({"kind": "wait", "reason": format!("{reason:?}")})
            }
            EngineStep::Act(intent) => json!({
                "kind": "action", "action": format!("{:?}", intent.action),
                "input": format!("{:?}", intent.input),
                "attemptId": intent.attempt.0.to_string(),
                "transactionId": intent.transaction.map(|id| id.0.to_string()),
            }),
            EngineStep::HoldForUser(reason) => {
                json!({"kind": "pause", "reason": format!("{reason:?}")})
            }
            EngineStep::Collected(receipt) => json!({
                "kind": "receipt", "transactionId": receipt.transaction.0.to_string(),
                "action": format!("{:?}", receipt.action),
            }),
            EngineStep::Recover(intent) => {
                json!({"kind": "recovery", "reason": format!("{:?}", intent.reason)})
            }
        };
        value["domain"] = decision.domain.label().into();
        value["sourceSequence"] = decision.sequence.into();
        value["forSavedFrame"] = (decision.sequence == frame.sequence).into();
        if decision.sequence != frame.sequence
            && let Some(evidence) = &decision.modal_evidence
        {
            value["previousFrameEvidence"] = json!(evidence.as_ref());
        }
        value
    });
    json!({
        "sequence": frame.sequence,
        "pageId": frame.page.raw(),
        "subtype": frame.subtype,
        "sceneTransition": diagnosis.transition,
        "sourceSize": diagnosis.source_size,
        "inputRotation": diagnosis.input_rotation.map(|rotation| format!("{rotation:?}")),
        "proof": diagnosis.proof,
        "missing": diagnosis.missing,
        "ocrAvailable": diagnosis.ocr_available,
        "complete": frame.is_complete(),
        "recognizerRotation": frame.rotation.map(|rotation| format!("{rotation:?}")),
        "networkRetry": frame.flags.network_retry,
        "overlayIncomplete": frame.flags.overlay_incomplete,
        "blankFlash": frame.flags.blank_flash,
        "timing": diagnosis.timing.as_deref().map(frame_timing),
        "crystalGuard": frame.flags.crystal_spend.map(|guard| match guard {
            CrystalSpend::Cancel(point) => json!({"state": "cancelOnly", "cancelPoint": point.0}),
            CrystalSpend::ConfirmOnly => json!({"state": "noSafeCancel"}),
        }),
        "evidence": diagnosis.evidence.as_deref(),
        "lastDecision": decision,
    })
}

#[cfg(test)]
mod tests {
    use super::super::incidents::{Evidence, Store};
    use super::*;
    use std::{fs::File, sync::Arc};
    use sugar_runner::DiagnosticIncident;

    #[test]
    fn run_export_timeline_excludes_previous_starts_on_the_same_connection() {
        const SECOND: u64 = 1_000_000;
        const SESSION: u64 = 100 * SECOND;
        for (run_start, capture) in [
            (4 * SECOND + 123, 8 * SECOND),
            (45 * SECOND + 123, 80 * SECOND),
        ] {
            let mut history = History::default();
            for (seq, at, action) in [
                (10, run_start - SECOND, "PreviousS3"),
                (20, run_start + SECOND, "BeforePauseS5"),
                (30, capture - SECOND, "AfterResumeS5"),
                (40, capture + SECOND, "NextTask"),
            ] {
                history.timing(&TimingEvent::Frame(FrameTiming {
                    session_start_unix_us: SESSION,
                    sequence: Some(seq),
                    capture_end_us: at,
                    ..FrameTiming::default()
                }));
                history.event(&RuntimeEvent {
                    time_ms: (SESSION + at) / 1000,
                    session_id: Some("same-connection".into()),
                    kind: "decision",
                    detail: action.into(),
                    data: json!({"sequence": seq}),
                });
                if seq != 30 {
                    history.timing(&TimingEvent::Input(InputTiming {
                        session_start_unix_us: SESSION,
                        sequence: Some(seq),
                        attempt_id: seq,
                        transaction_id: None,
                        page_visit: seq,
                        action: action.into(),
                        logical_input: "Back".into(),
                        source_page_id: Some(17),
                        source_proof: None,
                        context: None,
                        dispatch_start_us: at,
                        foreground_start_us: None,
                        foreground_end_us: None,
                        driver_start_us: Some(at),
                        report_us: at + 1,
                        report: "Sent".into(),
                        crossed_delivery_boundary: true,
                        rejection: None,
                        driver_error: None,
                    }));
                }
            }
            let saved = FrameTiming {
                session_start_unix_us: SESSION,
                sequence: Some(31),
                capture_end_us: capture,
                ..FrameTiming::default()
            };
            let mut timeline = history.for_incident(Some(&saved), Some((SESSION, run_start)));
            timeline["sessionId"] = json!("same-connection");
            let directory = tempfile::tempdir().unwrap();
            let store = Store::new(directory.path().into());
            let record = Evidence::Scene(Arc::new(DiagnosticIncident {
                key: "new-run".into(),
                title: "S5".into(),
                frames: vec![],
                details: json!({"runStartUs":run_start, "task":{"season":"S5"}}),
            }))
            .archive(&store, 1, timeline)
            .unwrap();
            let zip_path = store.export_run(&record.id).unwrap();
            let mut zip = zip::ZipArchive::new(File::open(zip_path).unwrap()).unwrap();
            let timeline: Value = serde_json::from_reader(
                zip.by_name(&format!("{}/timeline.json", record.id))
                    .unwrap(),
            )
            .unwrap();
            let sequences = |field: &str| {
                timeline[field]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| row["sequence"].as_u64().unwrap())
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                sequences("previousFrames"),
                if capture < 30 * SECOND {
                    vec![20, 30]
                } else {
                    vec![30]
                }
            );
            assert_eq!(
                sequences("recentInputs"),
                if capture < 30 * SECOND {
                    vec![20]
                } else {
                    vec![]
                }
            );
            assert_eq!(
                sequences("priorInputs"),
                if capture < 30 * SECOND {
                    vec![]
                } else {
                    vec![20]
                }
            );
            assert_eq!(timeline["lastInput"]["sequence"], 20);
            let events = timeline["recentSessionEvents"].as_array().unwrap();
            assert!(
                events
                    .iter()
                    .any(|event| event["detail"] == "AfterResumeS5")
            );
            assert!(
                events
                    .iter()
                    .all(|event| event["detail"] != "PreviousS3" && event["detail"] != "NextTask")
            );
        }
    }

    #[test]
    fn saved_timeline_excludes_later_frames_and_marks_only_the_matching_input() {
        let mut history = History::default();
        let frame = |session, seq| FrameTiming {
            session_start_unix_us: session,
            sequence: Some(seq),
            capture_end_us: seq * 100,
            attempt_id: Some(seq),
            ..FrameTiming::default()
        };
        for (session, seq) in [(5, 2), (5, 3), (9, 1), (5, 4)] {
            history.timing(&TimingEvent::Frame(frame(session, seq)));
            history.timing(&TimingEvent::Input(InputTiming {
                session_start_unix_us: session,
                sequence: Some(seq),
                attempt_id: seq,
                transaction_id: None,
                page_visit: 1,
                action: "Navigate".into(),
                logical_input: "Tap(LogicalPoint([640, 360]))".into(),
                source_page_id: Some(17),
                source_proof: None,
                context: None,
                dispatch_start_us: seq * 100,
                foreground_start_us: None,
                foreground_end_us: None,
                driver_start_us: Some(seq * 101),
                report_us: seq * 102,
                report: "Sent".into(),
                crossed_delivery_boundary: true,
                rejection: None,
                driver_error: None,
            }));
        }
        let saved = frame(5, 3);
        let snapshot = history.snapshot(Some(&saved));
        assert_eq!(snapshot["previousFrames"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["previousFrames"][0]["sequence"], 2);
        assert_eq!(snapshot["recentInputs"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot["savedFrameInput"]["attemptId"], 3);
        assert_eq!(snapshot["lastInput"]["report"], "Sent");
        let no_action = FrameTiming {
            attempt_id: None,
            ..saved
        };
        assert!(history.snapshot(Some(&no_action))["savedFrameInput"].is_null());
    }

    #[test]
    fn a_late_diagnostic_keeps_startup_delivery_and_excludes_unrelated_inputs() {
        let mut history = History::default();
        for (session, sequence, attempt, seconds, reason) in [
            (100, 10, 1, 3, Some("ForegroundUnavailable")),
            (100, 20, 2, 6, Some("StaleFrame")),
            (100, 30, 3, 9, None),
            (200, 10, 4, 3, None),
            (100, 500, 5, 55, None),
        ] {
            history.timing(&TimingEvent::Input(InputTiming {
                session_start_unix_us: session,
                sequence: Some(sequence),
                attempt_id: attempt,
                transaction_id: None,
                page_visit: 0,
                action: "UnknownSafeTap".into(),
                logical_input: "Tap(LogicalPoint([640, 30]))".into(),
                source_page_id: Some(5),
                source_proof: Some("no-source-rule-matched".into()),
                context: Some("startupWake"),
                dispatch_start_us: seconds * 1_000_000,
                foreground_start_us: None,
                foreground_end_us: None,
                driver_start_us: None,
                report_us: seconds * 1_000_000 + 10,
                report: if reason.is_some() { "NotSent" } else { "Sent" }.into(),
                crossed_delivery_boundary: reason.is_none(),
                rejection: reason.map(str::to_owned),
                driver_error: None,
            }));
        }
        let saved = FrameTiming {
            session_start_unix_us: 100,
            sequence: Some(461),
            capture_end_us: 53_000_000,
            ..FrameTiming::default()
        };
        let timeline = history.for_incident(Some(&saved), None);
        assert_eq!(timeline["recentInputs"], json!([]));
        let prior = timeline["priorInputs"].as_array().unwrap();
        assert_eq!(prior.len(), 3);
        assert_eq!(prior[0]["rejection"], "ForegroundUnavailable");
        assert_eq!(prior[1]["rejection"], "StaleFrame");
        assert_eq!(prior[2]["context"], "startupWake");
        assert_eq!(timeline["lastInput"]["attemptId"], 3);
    }
}
