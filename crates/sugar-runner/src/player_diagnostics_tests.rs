use super::*;
use sugar_core::{ActionIntent, AttemptId, FrameSnapshot, LogicalPoint, PageVisit};

fn shot(sequence: u64, page: PageId) -> IncidentFrame {
    IncidentFrame {
        image: RgbaFrame::new(vec![0; sugar_vision::FRAME_BYTES]).unwrap(),
        diagnosis: Arc::new(Diagnosis {
            frame: FrameSnapshot::known(sequence, page),
            source_size: [1280, 720],
            proof: None,
            missing: Vec::new(),
            input_rotation: None,
            ocr_available: false,
            evidence: None,
            last_decision: None,
            transition: None,
            timing: None,
        }),
    }
}

fn click(sequence: u64, tag: ActionTag, x: u16, y: u16) -> EngineStep {
    EngineStep::Act(ActionIntent {
        action: tag,
        input: InputCommand::Tap(LogicalPoint::new(x, y)),
        attempt: AttemptId(sequence),
        transaction: None,
        visit: PageVisit(1),
    })
}

fn inspect(
    trace: &mut IncidentTrace,
    shot: &IncidentFrame,
    rules: &RoundObservation,
    step: EngineStep,
    fallback_ordinal: Option<usize>,
) -> Option<DiagnosticIncident> {
    trace.observe(IncidentObservation {
        now_ms: shot.diagnosis.frame.sequence * 500,
        season: Season::S3,
        visit: PageVisit(1),
        confirmed: shot.diagnosis.frame.is_complete(),
        postcondition: false,
        step: &step,
        image: &shot.image,
        diagnosis: &shot.diagnosis,
        rules,
        fallback_ordinal,
    })
}

fn ocr_shot(sequence: u64, page: PageId) -> IncidentFrame {
    let mut image = shot(sequence, page);
    Arc::make_mut(&mut image.diagnosis).ocr_available = true;
    image
}

#[test]
fn missing_title_is_compensated_only_after_a_sent_choice_and_observed_progress() {
    use sugar_core::route_events::EventTextReview;
    let mut rules = RoundObservation::default();
    let event = &mut rules.route.event;
    event.title = EventTitle::OcrAttempted;
    event.identity = EventIdentity::Verified;
    event.name = Some("计划的启示".into());
    event.text_review = Some(EventTextReview {
        title: None,
        options: vec![Some("铭刻记忆".into())],
        issue: None,
    });
    let idle = EngineStep::Wait(WaitReason::Idle);
    for sent in [
        DeliveryReport::Sent,
        DeliveryReport::NotSent,
        DeliveryReport::DeliveryUnknown,
    ] {
        let mut trace = IncidentTrace::default();
        assert!(
            inspect(
                &mut trace,
                &ocr_shot(1, PageId::Event),
                &rules,
                idle.clone(),
                None
            )
            .is_none()
        );
        assert!(
            inspect(
                &mut trace,
                &ocr_shot(2, PageId::Event),
                &rules,
                click(2, ActionTag::EventChoice, 640, 575),
                None
            )
            .is_none()
        );
        assert!(trace.delivery(AttemptId(2), sent, None).is_none());
        assert!(
            inspect(
                &mut trace,
                &ocr_shot(3, PageId::Loading),
                &rules,
                idle.clone(),
                None
            )
            .is_none()
        );
        let record = inspect(
            &mut trace,
            &ocr_shot(4, PageId::Route),
            &rules,
            idle.clone(),
            None,
        );
        assert_eq!(record.is_some(), sent == DeliveryReport::Sent);
        if let Some(record) = record {
            assert_eq!(record.details["outcome"], "advanced");
            assert_eq!(record.details["unreadFields"], json!(["事件标题"]));
            assert_eq!(record.frames.len(), 2);
            assert_eq!(record.frames[0].diagnosis.frame.sequence, 2);
        }
    }
}

#[test]
fn waiting_sample_cannot_hide_a_later_confirmed_stall() {
    let mut trace = IncidentTrace::default();
    let mut rules = RoundObservation::default();
    let event = &mut rules.route.event;
    event.title = EventTitle::OcrAttempted;
    event.text_review = Some(sugar_core::route_events::EventTextReview {
        title: None,
        options: vec![None],
        issue: Some(EventReviewIssue::IncompleteOptions),
    });
    let idle = EngineStep::Wait(WaitReason::Idle);
    assert!(
        inspect(
            &mut trace,
            &ocr_shot(1, PageId::Event),
            &rules,
            idle.clone(),
            None
        )
        .is_none()
    );
    let sample = inspect(&mut trace, &ocr_shot(15, PageId::Event), &rules, idle, None).unwrap();
    let recovery = EngineStep::Recover(RecoveryIntent {
        reason: Recovery::Watchdog,
        ticket: Some(AttemptId(42)),
    });
    let blocked = inspect(
        &mut trace,
        &ocr_shot(361, PageId::Event),
        &rules,
        recovery,
        None,
    )
    .expect("an earlier sample must not suppress recovery evidence");
    assert_ne!(blocked.key, sample.key);
    assert_eq!(sample.details["outcome"], "waiting");
    assert_eq!(blocked.details["outcome"], "blocked");
}

#[test]
fn fallback_keeps_first_sent_image_until_confirmed_departure_and_shares_the_event_capture() {
    use sugar_core::route_events::EventTextReview;
    let mut trace = IncidentTrace::default();
    let mut rules = RoundObservation::default();
    let event = &mut rules.route.event;
    event.identity = EventIdentity::Unknown;
    event.text_review = Some(EventTextReview {
        title: Some("计划的启示".into()),
        options: vec![None],
        issue: Some(EventReviewIssue::IncompleteOptions),
    });
    let idle = EngineStep::Wait(WaitReason::Idle);
    for seq in 1..=2 {
        assert!(
            inspect(
                &mut trace,
                &ocr_shot(seq, PageId::Event),
                &rules,
                idle.clone(),
                None
            )
            .is_none()
        );
    }
    for seq in [3, 4] {
        assert!(
            inspect(
                &mut trace,
                &ocr_shot(seq, PageId::Event),
                &rules,
                click(seq, ActionTag::EventChoice, 640, 575),
                Some(1)
            )
            .is_none()
        );
        assert!(
            trace
                .delivery(AttemptId(seq), DeliveryReport::Sent, None)
                .is_none()
        );
    }
    rules.route.event.title_folded = true;
    rules.route.event.selected = SelectionProof::Selected;
    assert!(
        inspect(
            &mut trace,
            &ocr_shot(5, PageId::Event),
            &rules,
            click(5, ActionTag::EventFallbackConfirm, 640, 683),
            Some(1)
        )
        .is_none()
    );
    assert!(
        trace
            .delivery(AttemptId(5), DeliveryReport::Sent, None)
            .is_none()
    );
    for (seq, page) in [
        (6, PageId::Event),
        (7, PageId::Unknown),
        (8, PageId::Confirmation),
    ] {
        assert!(inspect(&mut trace, &ocr_shot(seq, page), &rules, idle.clone(), None).is_none());
    }
    let incident = inspect(
        &mut trace,
        &ocr_shot(9, PageId::Route),
        &rules,
        idle.clone(),
        None,
    )
    .unwrap();
    assert_eq!(incident.details["kind"], "ocrFallback");
    assert_eq!(incident.details["action"], "EventFallbackConfirm");
    assert_eq!(incident.details["unreadFields"], json!(["选项1"]));
    assert_eq!(
        incident
            .frames
            .iter()
            .map(|shot| shot.diagnosis.frame.sequence)
            .collect::<Vec<_>>(),
        [3, 9]
    );
    assert!(inspect(&mut trace, &ocr_shot(10, PageId::Route), &rules, idle, None).is_none());
}

#[test]
fn receipt_fallback_requires_ocr_timeout_sent_and_new_page() {
    let rules = RoundObservation::default();
    let mut trace = IncidentTrace::default();
    let idle = EngineStep::Wait(WaitReason::Idle);
    for (seq, available, decision, delivery, expected) in [
        (
            1,
            true,
            NoticeDecision::CloseAfterReceiptRead,
            DeliveryReport::Sent,
            false,
        ),
        (
            3,
            true,
            NoticeDecision::ClosePrompt(LogicalPoint::new(640, 640)),
            DeliveryReport::Sent,
            false,
        ),
        (
            5,
            false,
            NoticeDecision::CloseAfterReceiptTimeout,
            DeliveryReport::Sent,
            false,
        ),
        (
            7,
            true,
            NoticeDecision::CloseAfterReceiptTimeout,
            DeliveryReport::NotSent,
            false,
        ),
        (
            9,
            true,
            NoticeDecision::CloseAfterReceiptTimeout,
            DeliveryReport::DeliveryUnknown,
            false,
        ),
        (
            11,
            true,
            NoticeDecision::CloseAfterReceiptTimeout,
            DeliveryReport::Sent,
            true,
        ),
        (
            13,
            true,
            NoticeDecision::CloseAfterReceiptTimeout,
            DeliveryReport::Sent,
            false,
        ),
        (
            81,
            true,
            NoticeDecision::CloseAfterReceiptTimeout,
            DeliveryReport::Sent,
            true,
        ),
    ] {
        let mut frame = shot(seq, PageId::Notice);
        let diagnosis = Arc::make_mut(&mut frame.diagnosis);
        diagnosis.ocr_available = available;
        diagnosis.record_notice_decision(decision.reason());
        assert!(
            inspect(
                &mut trace,
                &frame,
                &rules,
                click(seq, ActionTag::CloseNotice, 640, 640),
                None
            )
            .is_none()
        );
        assert!(trace.delivery(AttemptId(seq), delivery, None).is_none());
        assert!(inspect(&mut trace, &frame, &rules, idle.clone(), None).is_none());
        let reported = inspect(
            &mut trace,
            &shot(seq + 1, PageId::Route),
            &rules,
            idle.clone(),
            None,
        );
        assert_eq!(reported.is_some(), expected, "seq={seq}");
        if let Some(incident) = reported {
            assert_eq!(incident.details["deliveryReport"], "Sent");
            assert_eq!(incident.details["beforeSequence"], seq);
        }
    }
}

#[test]
fn takeover_and_failed_recovery_report_blocked_but_user_pause_does_not() {
    let mut trace = IncidentTrace::default();
    let frame = shot(1, PageId::Battle);
    let mut hold = |reason| {
        inspect(
            &mut trace,
            &frame,
            &RoundObservation::default(),
            EngineStep::HoldForUser(reason),
            None,
        )
    };
    for reason in [
        PauseReason::User,
        PauseReason::RunComplete,
        PauseReason::QualifiedPlanUnavailable,
        PauseReason::OctopusTargetFound,
        PauseReason::S5QualifiedFinalShop,
        PauseReason::BattleComplete,
        PauseReason::SortieComplete,
    ] {
        assert!(hold(reason).is_none());
    }
    let takeover = hold(PauseReason::BattleTakeover).unwrap();
    let failed = IncidentTrace::recovery_failed(Season::S5, Recovery::Watchdog, true, Some(frame));
    assert_eq!(takeover.details["outcome"], "blocked");
    assert_eq!(failed.details["outcome"], "blocked");
    assert_eq!(failed.details["retryScheduled"], true);
}

#[test]
fn recovery_keeps_unknown_or_stalled_page_only_for_actual_restart_requests() {
    let mut trace = IncidentTrace::default();
    for (seq, page, reason, ticket, expect) in [
        (1, PageId::Unknown, Recovery::StaticUnknown, None, false),
        (2, PageId::Unknown, Recovery::ClearRecognition, None, false),
        (3, PageId::Unknown, Recovery::StaticUnknown, Some(3), true),
        (4, PageId::Unknown, Recovery::StaticUnknown, Some(4), false),
        (5, PageId::Battle, Recovery::Watchdog, Some(5), true),
        (6, PageId::Loading, Recovery::Watchdog, Some(6), true),
        (7, PageId::Login, Recovery::Watchdog, Some(7), false),
        (8, PageId::Shop, Recovery::Watchdog, Some(8), true),
    ] {
        let mut frame = shot(seq, page);
        if page == PageId::Unknown {
            Arc::make_mut(&mut frame.diagnosis).frame = FrameSnapshot::unknown(seq, None);
        }
        let incident = inspect(
            &mut trace,
            &frame,
            &RoundObservation::default(),
            EngineStep::Recover(RecoveryIntent {
                reason,
                ticket: ticket.map(AttemptId),
            }),
            None,
        );
        assert_eq!(incident.is_some(), expect, "{seq}");
        if let Some(incident) = incident {
            assert_eq!(incident.details["kind"], "recoveryRequested");
            assert_eq!(incident.frames[0].diagnosis.frame.sequence, seq);
        }
    }
}

fn dispatch(
    trace: &mut IncidentTrace,
    page: PageId,
    sequence: u64,
    rules: &RoundObservation,
    step: EngineStep,
) -> Option<DiagnosticIncident> {
    let shot = shot(sequence, page);
    assert!(
        trace
            .observe(IncidentObservation {
                fallback_ordinal: None,
                now_ms: sequence * 1_000,
                season: Season::S4,
                visit: PageVisit(1),
                confirmed: true,
                postcondition: true,
                step: &step,
                image: &shot.image,
                diagnosis: &shot.diagnosis,
                rules,
            })
            .is_none()
    );
    trace.delivery(AttemptId(sequence), DeliveryReport::Sent, None)
}

#[test]
fn shop_cancel_loop_emits_one_key_with_matching_frames_and_real_changes_reset_it() {
    let mut trace = IncidentTrace::default();
    let mut shop = RoundObservation::default();
    shop.route.shop.credits = Some(500);
    shop.route.shop.refresh_price = Some(sugar_core::route_shop::RefreshPrice::Free);
    let mut modal = RoundObservation::default();
    modal.common.modal.safe_cancel = Some(LogicalPoint::new(395, 505));
    let mut records = Vec::new();
    for n in 1..=10 {
        let refresh = click(n * 2, ActionTag::ShopRefresh, 150, 674);
        records.extend(dispatch(&mut trace, PageId::Shop, n * 2, &shop, refresh));
        let cancel = click(n * 2 + 1, ActionTag::DismissModal, 395, 505);
        assert!(dispatch(&mut trace, PageId::Confirmation, n * 2 + 1, &modal, cancel).is_none());
    }
    assert_eq!(records.len(), 9);
    assert!(records.iter().all(|item| item.key == records[0].key));
    assert_eq!(
        records[0]
            .frames
            .iter()
            .map(|frame| frame.diagnosis.frame.sequence)
            .collect::<Vec<_>>(),
        [2, 3, 4]
    );
    for n in 11..=20 {
        shop.route.shop.credits = Some(n * 100);
        let seq = u64::from(n * 2);
        assert!(
            dispatch(
                &mut trace,
                PageId::Shop,
                seq,
                &shop,
                click(seq, ActionTag::ShopRefresh, 150, 674)
            )
            .is_none()
        );
        assert!(
            dispatch(
                &mut trace,
                PageId::Confirmation,
                seq + 1,
                &modal,
                click(seq + 1, ActionTag::DismissModal, 395, 505)
            )
            .is_none()
        );
    }
}

#[test]
fn waiting_for_battle_loading_or_normal_event_never_archives() {
    let mut trace = IncidentTrace::default();
    for page in [PageId::Battle, PageId::Loading, PageId::Event] {
        let shot = shot(1, page);
        for tick in 0..120 {
            assert!(
                trace
                    .observe(IncidentObservation {
                        fallback_ordinal: None,
                        now_ms: tick * 1_000,
                        season: Season::S4,
                        visit: PageVisit(1),
                        confirmed: true,
                        postcondition: false,
                        step: &EngineStep::Wait(WaitReason::Idle),
                        image: &shot.image,
                        diagnosis: &shot.diagnosis,
                        rules: &RoundObservation::default(),
                    })
                    .is_none()
            );
        }
    }
}

#[test]
fn blocked_event_has_bounded_recheck_windows_and_resets_on_recognition() {
    use sugar_core::route_events::{EventIdentity, EventReviewIssue, EventTextReview};
    let mut trace = IncidentTrace::default();
    let image = shot(1, PageId::Event);
    let mut event = RoundObservation::default();
    event.route.event.identity = EventIdentity::Unknown;
    event.route.event.require_verified_options = true;
    event.route.event.text_review = Some(EventTextReview {
        title: Some("勇气".into()),
        options: Vec::new(),
        issue: Some(EventReviewIssue::UnknownOrder),
    });
    let inspect = |trace: &mut IncidentTrace, event: &RoundObservation, now_ms: u64| {
        trace.observe(IncidentObservation {
            fallback_ordinal: None,
            now_ms,
            season: Season::S4,
            visit: PageVisit(1),
            confirmed: true,
            postcondition: false,
            step: &EngineStep::Wait(WaitReason::Idle),
            image: &image.image,
            diagnosis: &image.diagnosis,
            rules: event,
        })
    };
    let records = (0..20)
        .filter_map(|tick| inspect(&mut trace, &event, tick * 1000))
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].key, records[1].key);
    event.route.event.identity = EventIdentity::Verified;
    assert!(inspect(&mut trace, &event, 20_000).is_none());
    event.route.event.identity = EventIdentity::Unknown;
    event.route.event.text_review.as_mut().unwrap().title = Some("控制".into());
    assert!(inspect(&mut trace, &event, 21_000).is_none());
    assert!(inspect(&mut trace, &event, 22_000).is_none());
    assert_ne!(
        inspect(&mut trace, &event, 27_000).unwrap().key,
        records[0].key
    );
}

#[test]
fn event_training_samples_classify_and_deduplicate_confirmed_boards() {
    use sugar_core::route_events::{EventReviewIssue, EventTextReview};

    for (issue, options, kind) in [
        (
            Some(EventReviewIssue::IncompleteOptions),
            vec![None],
            "missedText",
        ),
        (
            Some(EventReviewIssue::ContradictingOrder),
            vec![Some("观察".into())],
            "conflictingRecognition",
        ),
        (
            Some(EventReviewIssue::UnknownOrder),
            vec![Some("观察".into()), Some("离开".into())],
            "optionVariant",
        ),
    ] {
        let mut trace = IncidentTrace::default();
        let mut rules = RoundObservation::default();
        let event = &mut rules.route.event;
        event.title = EventTitle::OcrAttempted;
        event.require_verified_options = true;
        event.identity = EventIdentity::Unknown;
        event.text_review = Some(EventTextReview {
            title: Some("试验事件".into()),
            options,
            issue,
        });
        let mut observe = |sequence, visit, now_ms, confirmed| {
            let frame = shot(sequence, PageId::Event);
            trace.observe(IncidentObservation {
                fallback_ordinal: None,
                now_ms,
                season: Season::S4,
                visit: PageVisit(visit),
                confirmed,
                postcondition: false,
                step: &EngineStep::Wait(WaitReason::Idle),
                image: &frame.image,
                diagnosis: &frame.diagnosis,
                rules: &rules,
            })
        };
        assert!(observe(1, 1, 0, false).is_none());
        let first = observe(2, 1, 100, true);
        let second = observe(3, 1, 500, true);
        let sample = match (first, second) {
            (Some(sample), None) | (None, Some(sample)) => sample,
            other => panic!("{kind} expected one sample, got {other:?}"),
        };
        assert_eq!(sample.details["sample"], kind);
        assert_eq!(sample.frames.len(), 1);
        assert!(observe(4, 1, 900, true).is_none());
        let repeat = observe(5, 2, 1_100, true)
            .or_else(|| observe(6, 2, 1_500, true))
            .unwrap();
        assert_eq!(repeat.key, sample.key);
    }
}

#[test]
fn normal_event_confirmation_and_folding_do_not_archive() {
    use sugar_core::route_events::{EventReviewIssue, EventTextReview, SelectionProof};

    let mut trace = IncidentTrace::default();
    let mut observe = |sequence, title, folded, selected| {
        let frame = shot(sequence, PageId::Event);
        let mut rules = RoundObservation::default();
        let event = &mut rules.route.event;
        event.title = title;
        event.title_folded = folded;
        if selected {
            event.selected = SelectionProof::Selected;
            event.selected_ordinal = Some(2);
        }
        event.text_review = Some(EventTextReview {
            title: Some("蜕皮的痕迹".into()),
            options: vec![Some("观察皮奥".into()), None, Some("凝视碎片".into())],
            issue: Some(EventReviewIssue::IncompleteOptions),
        });
        trace.observe(IncidentObservation {
            fallback_ordinal: None,
            now_ms: sequence * 500,
            season: Season::S4,
            visit: PageVisit(1),
            confirmed: true,
            postcondition: false,
            step: &EngineStep::Wait(WaitReason::Idle),
            image: &frame.image,
            diagnosis: &frame.diagnosis,
            rules: &rules,
        })
    };
    assert!(observe(1, EventTitle::Collapsed, false, false).is_none());
    assert!(observe(2, EventTitle::Collapsed, true, true).is_none());
    assert!(observe(3, EventTitle::Verified, false, true).is_none());
    assert!(observe(4, EventTitle::Verified, false, true).is_none());
    assert!(observe(5, EventTitle::Verified, true, false).is_none());
}

#[test]
fn same_unadvanced_delivered_action_and_actual_driver_failure_have_distinct_keys() {
    let mut trace = IncidentTrace::default();
    for n in 1..=4 {
        let result = dispatch(
            &mut trace,
            PageId::Formation,
            n,
            &RoundObservation::default(),
            click(n, ActionTag::TeamEnter, 100, 200),
        );
        assert_eq!(result.is_some(), n == 4);
        if let Some(record) = result {
            assert!(record.key.contains("unadvanced"));
        }
    }
    for seq in 5..=7 {
        let shot = shot(seq, PageId::Formation);
        let step = click(seq, ActionTag::TeamEnter, 100, 200);
        trace.observe(IncidentObservation {
            fallback_ordinal: None,
            now_ms: seq * 1000,
            season: Season::S4,
            visit: PageVisit(1),
            confirmed: true,
            postcondition: true,
            step: &step,
            image: &shot.image,
            diagnosis: &shot.diagnosis,
            rules: &RoundObservation::default(),
        });
        let result = trace.delivery(AttemptId(seq), DeliveryReport::TimedOut, None);
        assert_eq!(result.is_some(), seq == 7);
        if let Some(record) = result {
            assert!(record.key.contains("TimedOut"));
        }
    }
}

#[tokio::test]
async fn player_diagnostics_does_not_report_a_cancel_loop_for_confirmed_refreshes() {
    use crate::{Control, ObservedFrame, Observer, RunEvent, Runner};
    use std::time::Duration;
    use sugar_core::{
        EngineConfig, EventQuotas, GoalActor, GoalConfig, GoalKind, GoalLedger, GoalSection,
        GoalTarget, Performance, Rotation,
        round::{Round, RoundConfig},
        route_shop::{RefreshPrice, ShelfCategory, ShopItem},
    };
    use sugar_driver::{Delivery, DeviceDriver, Operation, Point, Swipe, TimedDriver};

    struct LoopReplay {
        originals: [RgbaFrame; 2],
        in_modal: bool,
    }

    impl DeviceDriver for LoopReplay {
        fn capture_rgba(&mut self) -> Operation<'_, RgbaFrame> {
            Box::pin(async { Ok(self.originals[usize::from(self.in_modal)].clone()) })
        }

        fn tap<'a>(&'a mut self, point: Point, delivery: &'a Delivery) -> Operation<'a, ()> {
            Box::pin(async move {
                if point == [1150, 674] && !self.in_modal {
                    assert!(delivery.try_mark_sent());
                    return Ok(());
                }
                assert_eq!(
                    point,
                    if self.in_modal {
                        [843, 454]
                    } else {
                        SHOP_REFRESH.0
                    }
                );
                assert!(delivery.try_mark_sent());
                self.in_modal = !self.in_modal;
                Ok(())
            })
        }

        fn swipe_with_hold<'a>(&'a mut self, _: Swipe<'a>, _: &'a Delivery) -> Operation<'a, ()> {
            unreachable!("no swipe in this replay")
        }

        fn touch_up<'a>(&'a mut self, _: &'a Delivery) -> Operation<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn foreground_package(&mut self) -> Operation<'_, Option<String>> {
            Box::pin(async { Ok(Some(crate::CN_GAME_PACKAGE.into())) })
        }
    }

    struct ShopFixture;

    impl Observer for ShopFixture {
        fn clear(&mut self) {}

        fn observe(
            &mut self,
            image: &RgbaFrame,
            sequence: u64,
            _: &RoundConfig,
            _: &GoalLedger,
        ) -> anyhow::Result<ObservedFrame> {
            let is_modal = image.bytes()[0] == 1;
            let page = if is_modal {
                PageId::Confirmation
            } else {
                PageId::Shop
            };
            let mut rules = RoundObservation::default();
            if is_modal {
                rules.common.modal.safe_cancel = Some(LogicalPoint::new(435, 454));
            } else {
                rules.route.shop.refresh_available = Some(true);
                rules.route.shop.refresh_price = Some(RefreshPrice::Free);
                rules.route.shop.items = [ShopItem {
                    category: Some(ShelfCategory::Other),
                    ..ShopItem::default()
                }; 5];
                rules.route.shop.credits = Some(500);
            }
            Ok(ObservedFrame {
                diagnosis: Diagnosis {
                    frame: FrameSnapshot::known(sequence, page),
                    source_size: image.source_size(),
                    proof: None,
                    missing: vec![],
                    input_rotation: Some(Rotation::Normal),
                    ocr_available: false,
                    evidence: None,
                    last_decision: None,
                    transition: None,
                    timing: None,
                },
                rules,
            })
        }
    }

    let mut config = RoundConfig::default();
    config.routes.shop.enabled = true;
    config.routes.shop.neutral_target = true;
    let goals = GoalLedger::new(GoalConfig {
        actor: GoalActor::Top,
        section: GoalSection::FullFlow,
        opening_chapter: false,
        linked_s3: false,
        quotas: EventQuotas::default(),
        targets: vec![GoalTarget::collection(
            GoalKind::Card,
            "商店卡牌目标",
            vec!["拦截".into()],
            1,
            true,
        )],
    });
    let round = Round::new(
        EngineConfig {
            performance: Performance::Fast,
            ..EngineConfig::default()
        },
        config,
        goals,
        0,
    );
    let driver = LoopReplay {
        originals: [0, 1]
            .map(|code| RgbaFrame::new(vec![code; sugar_vision::FRAME_BYTES]).unwrap()),
        in_modal: false,
    };
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(driver, Duration::from_secs(1)),
        ShopFixture,
        round,
    );
    let actor = tokio::spawn(runner.with_player_diagnostics().run());
    channels.control.send(Control::Start).await.unwrap();
    let confirmation_count = tokio::time::timeout(Duration::from_secs(15), async {
        let mut confirmations = 0;
        loop {
            match channels.events.recv().await.unwrap() {
                RunEvent::DiagnosticIncident(incident) => {
                    assert!(!incident.key.ends_with(":cancelLoop"));
                }
                RunEvent::Decision(EngineStep::Act(action), ..) => match action.action {
                    ActionTag::DismissModal => confirmations += 1,
                    ActionTag::LeaveShop => break confirmations,
                    _ => {}
                },
                _ => {}
            }
        }
    })
    .await
    .expect("an unchanged shelf should lead to leaving after bounded free refreshes");
    assert_eq!(confirmation_count, 2);
    channels.control.send(Control::Stop).await.unwrap();
    actor.await.unwrap();
}
