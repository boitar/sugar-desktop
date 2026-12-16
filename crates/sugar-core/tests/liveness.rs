use sugar_core::*;

const POINT: [u16; 2] = [640, 360];

fn frame(seq: u64, page: PageId, mode: Option<u64>) -> FrameSnapshot {
    if page == PageId::Unknown {
        FrameSnapshot::unknown(seq, mode.map(MotionFingerprint))
    } else {
        FrameSnapshot::known(seq, page).with_board(BoardFingerprint(1))
    }
}

fn source_for(tag: ActionTag) -> PageId {
    match tag {
        ActionTag::Reconnect => PageId::NetworkDialog,
        ActionTag::DismissModal | ActionTag::PopupPreference => PageId::Confirmation,
        ActionTag::CloseNotice | ActionTag::CloseInterrupt | ActionTag::DesireReceiptClose => {
            PageId::Notice
        }
        ActionTag::CloseAnnouncement => PageId::Announcement,
        ActionTag::CloseCardDetail => PageId::CardDetail,
        ActionTag::FlashEffectChoose
        | ActionTag::FlashEffectSkip
        | ActionTag::BorrowedFlashSkip => PageId::FlashEffect,
        ActionTag::BottomConfirm => PageId::ItemReceipt,
        ActionTag::ExtraRewardCancel | ActionTag::RemovalMemoryLimitCancel => PageId::Confirmation,
        ActionTag::DiceCancel => PageId::Dice,
        ActionTag::ClinicCancel => PageId::Clinic,
        ActionTag::SettlementContinue => PageId::Settlement,
        _ => PageId::Shop,
    }
}

#[test]
fn every_nonirreversible_action_reaches_recovery_or_debug_hold() {
    let mut cases = 0;
    for &tag in ActionTag::ALL
        .iter()
        .filter(|tag| tag.policy().effect != EffectKind::IrreversibleTx)
    {
        for mode in [RunMode::Formal, RunMode::Debug] {
            let mut engine = Engine::new(
                EngineConfig {
                    mode,
                    ..EngineConfig::default()
                },
                0,
            );
            let (mut seq, mut terminal) = (0, false);
            if tag == ActionTag::UnknownSafeTap {
                for i in 1..=2 {
                    engine.on_frame(i, frame(i, PageId::Route, None), |_| RuleDecision::Idle);
                }
                for second in 1..=181 {
                    let step = engine.on_frame(
                        2 + second * 1000,
                        frame(second + 2, PageId::Unknown, Some(9)),
                        |_| RuleDecision::Idle,
                    );
                    if matches!(
                        step,
                        EngineStep::Recover(RecoveryIntent {
                            reason: Recovery::StaticUnknown | Recovery::Watchdog,
                            ..
                        }) | EngineStep::HoldForUser(PauseReason::UnknownInDebug)
                    ) {
                        terminal = true;
                        break;
                    }
                }
            } else {
                let page = source_for(tag);
                let spec = if tag.policy().receipt == ReceiptPolicy::None {
                    ActionSpec::input(tag, POINT, Completion::Page(PageId::Route)).unwrap()
                } else {
                    ActionSpec::transaction(tag, POINT, TransactionId(3)).unwrap()
                };
                let mut sends = 0;
                for now in (0..=180_100).step_by(100) {
                    seq += 1;
                    let step = engine.on_frame(now, frame(seq, page, None), |_| {
                        RuleDecision::Offer(spec.clone())
                    });
                    match step {
                        EngineStep::Act(intent) => {
                            sends += 1;
                            engine.step(
                                now,
                                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                            );
                        }
                        EngineStep::Recover(RecoveryIntent {
                            reason: Recovery::Watchdog,
                            ..
                        })
                        | EngineStep::HoldForUser(
                            PauseReason::ActionNeedsUser | PauseReason::StalledInDebug,
                        ) => {
                            terminal = true;
                            break;
                        }
                        _ => {}
                    }
                }
                assert!(sends > 0, "{tag:?} was never sent in {mode:?}");
                assert_eq!(
                    engine.active_receipt_count(),
                    0,
                    "{tag:?} leaked a transient receipt"
                );
            }
            assert!(terminal, "{tag:?} missed watchdog in {mode:?}");
            cases += 1;
        }
    }
    assert_eq!(cases, 2 * (ActionTag::ALL.len() - 13));
    println!("{cases} nonirreversible liveness subcases");
}

#[test]
fn three_fast_navigation_retries_then_backoff_and_original_watchdog() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let spec =
        ActionSpec::input(ActionTag::Navigate, POINT, Completion::Page(PageId::Route)).unwrap();
    let page = PageId::Shop;
    let mut attempts = Vec::new();
    let mut backoff = None;
    let mut recovery = None;
    for (i, now) in (0..=181_000).step_by(100).enumerate() {
        let step = engine.on_frame(now, frame(i as u64, page, None), |_| {
            RuleDecision::Offer(spec.clone())
        });
        match step {
            EngineStep::Act(intent) => {
                attempts.push(now);
                engine.step(
                    now,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
            EngineStep::Wait(WaitReason::BackoffUntil(until)) => {
                backoff.get_or_insert(until);
            }
            EngineStep::Recover(RecoveryIntent {
                reason: Recovery::Watchdog,
                ..
            }) => {
                recovery = Some(now);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(&attempts[..5], &[100, 3100, 6100, 9100, 18100]);
    assert_eq!(backoff, Some(18100));
    assert_eq!(recovery, Some(180100));
}

#[test]
fn startup_retries_a_hidden_home_without_waiting_for_the_watchdog() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let unknown = |seq| frame(seq, PageId::Unknown, Some(seq));
    assert_eq!(
        engine.on_frame(2_999, unknown(1), |_| RuleDecision::Idle),
        EngineStep::Wait(WaitReason::Unknown)
    );
    for (sequence, now, report) in [
        (2, 3_000, DeliveryReport::NotSent),
        (3, 6_000, DeliveryReport::Sent),
        (4, 9_000, DeliveryReport::Sent),
    ] {
        let step = engine.on_frame(now, unknown(sequence), |_| RuleDecision::Idle);
        let EngineStep::Act(ActionIntent {
            attempt,
            action: ActionTag::UnknownSafeTap,
            input: InputCommand::Tap(point),
            transaction: None,
            ..
        }) = step
        else {
            panic!("startup at {now} ms: {step:?}");
        };
        assert_eq!(point, LogicalPoint::new(640, 30));
        engine.step(now + 1, EngineEvent::Delivery(attempt, report));
    }
    assert_eq!(
        engine.on_frame(12_000, unknown(5), |_| RuleDecision::Idle),
        EngineStep::Wait(WaitReason::Unknown)
    );
}

#[test]
fn startup_tap_is_blocked_after_recognition_or_on_an_incomplete_frame() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let mut incomplete = frame(1, PageId::Unknown, Some(1));
    incomplete.quality = FrameQuality::Incomplete;
    assert_eq!(
        engine.on_frame(3_000, incomplete, |_| RuleDecision::Idle),
        EngineStep::Wait(WaitReason::Unknown)
    );
    engine.on_frame(3_100, frame(2, PageId::Home, None), |_| RuleDecision::Idle);
    assert_eq!(
        engine.on_frame(3_200, frame(3, PageId::Unknown, Some(1)), |_| {
            RuleDecision::Idle
        }),
        EngineStep::Wait(WaitReason::Unknown)
    );
}

#[test]
fn static_unknown_recovers_after_input_releases_even_if_a_result_is_pending() {
    for protected in [false, true] {
        let mut engine = Engine::new(EngineConfig::default(), 0);
        let offer = if protected {
            RuleDecision::Offer(
                ActionSpec::transaction(ActionTag::RemovalConfirm, POINT, TransactionId(1))
                    .unwrap(),
            )
        } else {
            RuleDecision::Idle
        };
        engine.on_frame(1, frame(1, PageId::Removal, None), |_| RuleDecision::Idle);
        let initial = engine.on_frame(2, frame(2, PageId::Removal, None), |_| offer);
        if let EngineStep::Act(intent) = initial {
            engine.step(
                3,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::DeliveryUnknown),
            );
        }
        let mut milestones = Vec::new();
        for i in 1..=51 {
            let result =
                engine.on_frame(2 + i * 1000, frame(2 + i, PageId::Unknown, Some(1)), |_| {
                    RuleDecision::Idle
                });
            match result {
                EngineStep::Recover(RecoveryIntent {
                    reason: Recovery::ClearRecognition,
                    ..
                }) => milestones.push((i, 0)),
                EngineStep::Act(ActionIntent {
                    action: ActionTag::UnknownSafeTap,
                    ..
                }) => milestones.push((i, 1)),
                EngineStep::Act(ActionIntent {
                    action: ActionTag::RecoveryBack,
                    input: InputCommand::Back,
                    ..
                }) => milestones.push((i, 3)),
                EngineStep::Recover(RecoveryIntent {
                    reason: Recovery::StaticUnknown,
                    ..
                }) => milestones.push((i, 2)),
                _ => {}
            }
        }
        assert_eq!(milestones, [(11, 0), (16, 1), (26, 1), (36, 3), (51, 2)]);
        assert_eq!(engine.active_receipt_count(), 0);
    }
}

#[test]
fn pause_watchdog_allows_business_retries_then_stops_without_unknown_inputs() {
    let mut engine = Engine::new(
        EngineConfig {
            watchdog: Watchdog::Pause,
            ..Default::default()
        },
        0,
    );
    let route = |seq| frame(seq, PageId::Route, None);
    let action = || {
        RuleDecision::Offer(
            ActionSpec::input(ActionTag::RouteSelect, POINT, Completion::Departed).unwrap(),
        )
    };
    engine.on_frame(100, route(1), |_| action());
    let attempt = match engine.on_frame(200, route(2), |_| action()) {
        EngineStep::Act(intent) => intent.attempt,
        other => panic!("{other:?}"),
    };
    engine.step(201, EngineEvent::Delivery(attempt, DeliveryReport::NotSent));
    let retry = match engine.on_frame(450, route(3), |_| action()) {
        EngineStep::Act(intent) => intent.attempt,
        other => panic!("{other:?}"),
    };
    engine.step(451, EngineEvent::Delivery(retry, DeliveryReport::Sent));
    for i in 1..=50 {
        let now = 450 + i * 1000;
        assert_eq!(
            engine.on_frame(now, frame(3 + i, PageId::Unknown, Some(1)), |_| panic!(
                "unknown frame"
            )),
            EngineStep::Wait(WaitReason::Unknown)
        );
    }
    let stalled = engine.on_frame(51_450, frame(54, PageId::Unknown, Some(1)), |_| {
        panic!("no recovery input")
    });
    assert_eq!(
        stalled,
        EngineStep::HoldForUser(PauseReason::ActionNeedsUser)
    );
    assert_eq!(
        engine.on_frame(52_450, route(55), |_| panic!("user must resume")),
        EngineStep::HoldForUser(PauseReason::ActionNeedsUser)
    );
}

#[test]
fn a_single_recognition_candidate_does_not_restart_unknown_recovery() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let route = |seq| frame(seq, PageId::Route, None);
    for seq in 1..=2 {
        engine.on_frame(seq * 100, route(seq), |_| RuleDecision::Idle);
    }
    let mut actual = Vec::new();
    for tick in 1..=17 {
        let seq = tick + 2;
        let picture = if tick == 14 {
            frame(seq, PageId::Safety, None)
        } else {
            frame(seq, PageId::Unknown, Some(1))
        };
        let at = 200 + tick * 1_000;
        let result = engine.on_frame(at, picture, |_| RuleDecision::Idle);
        match result {
            EngineStep::Recover(RecoveryIntent {
                reason: Recovery::ClearRecognition,
                ..
            }) => actual.push((tick, "clear")),
            EngineStep::Act(intent) => {
                assert_eq!(intent.action, ActionTag::UnknownSafeTap);
                actual.push((tick, "tap"));
                engine.step(
                    at + 1,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
            _ => {}
        }
    }
    assert_eq!(actual, [(11, "clear"), (16, "tap")]);
    let known = |seq| frame(seq, PageId::Safety, None);
    assert_eq!(
        engine.on_frame(17_450, known(20), |_| panic!("candidate is unverified")),
        EngineStep::Wait(WaitReason::Confirming)
    );
    let step = engine.on_frame(17_700, known(21), |_| {
        RuleDecision::Offer(
            ActionSpec::input(ActionTag::SafetySkip, POINT, Completion::Departed).unwrap(),
        )
    });
    assert!(matches!(step, EngineStep::Act(intent) if intent.action == ActionTag::SafetySkip));
}

#[test]
fn late_recovery_requires_consecutive_playable_frames_and_cancels_next_stop() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let EngineStep::Recover(RecoveryIntent {
        ticket: Some(ticket),
        ..
    }) = engine.on_frame(180_001, frame(1, PageId::Unknown, None), |_| {
        RuleDecision::Idle
    })
    else {
        panic!("expected host recovery")
    };
    let due = 207_001;
    let waiting = EngineStep::Wait(WaitReason::BackoffUntil(due));
    assert_eq!(
        engine.step(192_001, EngineEvent::RecoveryFinished(ticket, false)),
        waiting
    );
    for (index, page) in [
        PageId::Login,
        PageId::Unknown,
        PageId::Login,
        PageId::Loading,
        PageId::Loading,
        PageId::Notice,
        PageId::Notice,
        PageId::Login,
        PageId::Home,
        PageId::Home,
        PageId::Home,
    ]
    .into_iter()
    .enumerate()
    {
        let mut view = frame(index as u64 + 2, page, None);
        view.flags.overlay_incomplete = index == 9;
        assert_eq!(
            engine.on_frame(193_000 + 200 * index as u64, view, |_| panic!(
                "unverified frame"
            )),
            waiting
        );
    }
    for (seq, at) in [(13, 195_200), (14, due), (15, due + 500)] {
        assert_eq!(
            engine.on_frame(at, frame(seq, PageId::Home, None), |_| RuleDecision::Idle),
            EngineStep::Wait(WaitReason::Idle)
        );
    }
}

#[test]
fn delayed_host_recovery_waits_for_the_full_budget_then_rejects_late_reports() {
    let start = 180_001;
    for reply in [true, false] {
        let mut engine = Engine::new(EngineConfig::default(), 0);
        let stalled = |seq| frame(seq, PageId::Unknown, None);
        let EngineStep::Recover(RecoveryIntent {
            ticket: Some(ticket),
            ..
        }) = engine.on_frame(start, stalled(1), |_| RuleDecision::Idle)
        else {
            panic!("expected watchdog recovery")
        };
        assert_eq!(
            engine.on_frame(start + 20_000, stalled(2), |_| panic!("recovery in flight")),
            EngineStep::Wait(WaitReason::Recovering)
        );
        let report = EngineEvent::RecoveryFinished(ticket, true);
        if reply {
            assert_eq!(
                engine.step(start + 24_000, report),
                EngineStep::Wait(WaitReason::Confirming)
            );
        } else {
            let expires = start + RECOVERY_TIMEOUT_MS;
            assert_eq!(
                engine.on_frame(expires, stalled(3), |_| panic!("missing report")),
                EngineStep::Wait(WaitReason::BackoffUntil(expires + 15_000))
            );
            assert_eq!(
                engine.step(expires + 1, report),
                EngineStep::Wait(WaitReason::StaleInput)
            );
        }
    }
}

#[test]
fn login_and_reconnect_are_not_progress_when_restart_returns_to_the_same_stall() {
    for progressed in [false, true] {
        let mut engine = Engine::new(EngineConfig::default(), 0);
        let mut now = 0;
        let mut seq = 0;
        let mut observe = |engine: &mut Engine, page, now| {
            seq += 1;
            engine.on_frame(now, frame(seq, page, None), |_| RuleDecision::Idle)
        };
        for attempt in 0..3 {
            if attempt > 0 {
                for page in [PageId::Login, PageId::NetworkDialog] {
                    for _ in 0..2 {
                        now += 200;
                        observe(&mut engine, page, now);
                    }
                }
                if progressed {
                    for _ in 0..2 {
                        now += 200;
                        observe(&mut engine, PageId::Route, now);
                    }
                }
            }
            for _ in 0..2 {
                now += 200;
                observe(&mut engine, PageId::TrainingCard, now);
            }
            now += 180_001;
            let step = observe(&mut engine, PageId::TrainingCard, now);
            if attempt == 2 && !progressed {
                assert_eq!(
                    step,
                    EngineStep::HoldForUser(PauseReason::RecoveryExhausted)
                );
                break;
            }
            let EngineStep::Recover(RecoveryIntent {
                ticket: Some(ticket),
                reason: Recovery::Watchdog,
            }) = step
            else {
                panic!("{step:?}")
            };
            now += 1;
            engine.step(now, EngineEvent::RecoveryFinished(ticket, true));
        }
    }
}

#[test]
fn restart_ack_waits_for_fresh_screen_and_transport_failure_backs_off() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    for i in 1..=2 {
        engine.on_frame(i, frame(i, PageId::Shop, None), |_| RuleDecision::Idle);
    }
    let stalled = |seq| frame(seq, PageId::Unknown, None);
    let EngineStep::Recover(RecoveryIntent {
        ticket: Some(first),
        ..
    }) = engine.on_frame(180_002, stalled(3), |_| RuleDecision::Idle)
    else {
        panic!("watchdog must recover")
    };
    let (mut now, mut seq, mut ticket) = (180_003, 3, first);
    for delay in [15_000, 60_000, 180_000, 180_000, 180_000] {
        let due = now + delay;
        assert_eq!(
            engine.step(now, EngineEvent::RecoveryFinished(ticket, false)),
            EngineStep::Wait(WaitReason::BackoffUntil(due))
        );
        seq += 1;
        assert_eq!(
            engine.on_frame(due - 1, stalled(seq), |_| RuleDecision::Idle),
            EngineStep::Wait(WaitReason::BackoffUntil(due))
        );
        seq += 1;
        let EngineStep::Recover(RecoveryIntent {
            ticket: Some(next), ..
        }) = engine.on_frame(due, stalled(seq), |_| RuleDecision::Idle)
        else {
            panic!("backoff must expire")
        };
        ticket = next;
        now = due + 1;
    }
    engine.step(now, EngineEvent::RecoveryFinished(ticket, true));
    let loaded = |seq| frame(seq, PageId::Login, None);
    assert_eq!(
        engine.on_frame(now + 1, stalled(seq + 1), |_| RuleDecision::Idle),
        EngineStep::Wait(WaitReason::Recovering)
    );
    assert_eq!(
        engine.on_frame(now + 2, loaded(seq + 2), |_| RuleDecision::Idle),
        EngineStep::Wait(WaitReason::Confirming)
    );
    assert_eq!(
        engine.on_frame(now + 3, loaded(seq + 3), |_| RuleDecision::Idle),
        EngineStep::Wait(WaitReason::Idle)
    );
}

#[test]
fn crystal_cancel_only_charges_attempts_that_may_have_reached_the_device() {
    for possibly_sent in [
        DeliveryReport::Sent,
        DeliveryReport::DeliveryUnknown,
        DeliveryReport::TimedOut,
    ] {
        let mut engine = Engine::new(EngineConfig::default(), 0);
        let point = LogicalPoint::new(423, 484);
        let crystal = |sequence| {
            let mut frame = FrameSnapshot::known(sequence, PageId::Confirmation);
            frame.flags.crystal_spend = Some(CrystalSpend::Cancel(point));
            frame
        };
        let never = |_| panic!("crystal guard must preempt business rules");
        engine.on_frame(1, crystal(1), never);
        for (index, report) in [
            DeliveryReport::NotSent,
            DeliveryReport::NotSent,
            possibly_sent,
            possibly_sent,
        ]
        .into_iter()
        .enumerate()
        {
            let index = index as u64;
            let now = 2 + 1_000 * index;
            let EngineStep::Act(intent) = engine.on_frame(now, crystal(index + 2), never) else {
                panic!("cancel attempt {index} was incorrectly blocked after {report:?}");
            };
            assert_eq!(intent.action, ActionTag::CrystalCancel);
            assert_eq!(intent.input, InputCommand::Tap(point));
            engine.step(now + 10, EngineEvent::Delivery(intent.attempt, report));
            // An old or conflicting report cannot refund the same attempt twice.
            engine.step(
                now + 11,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::NotSent),
            );
        }
        assert_eq!(
            engine.on_frame(4_002, crystal(6), never),
            EngineStep::HoldForUser(PauseReason::CrystalSpendGuard)
        );
    }
}

#[test]
fn visible_crystal_cancel_with_permanent_pre_send_failure_stops() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let never = |_| panic!("a crystal dialog must always preempt business rules");
    let crystal = |sequence| {
        let mut frame = FrameSnapshot::known(sequence, PageId::Confirmation);
        frame.flags.crystal_spend = Some(CrystalSpend::Cancel(LogicalPoint::new(423, 484)));
        frame
    };
    engine.on_frame(1, crystal(1), never);
    for index in 0..5 {
        let now = 2 + 1_000 * index;
        let EngineStep::Act(intent) = engine.on_frame(now, crystal(index + 2), never) else {
            panic!("failed before the guard deadline");
        };
        assert_eq!(intent.action, ActionTag::CrystalCancel);
        engine.step(
            now + 1,
            EngineEvent::Delivery(intent.attempt, DeliveryReport::NotSent),
        );
    }
    assert_eq!(
        engine.on_frame(5_002, crystal(7), never),
        EngineStep::HoldForUser(PauseReason::CrystalSpendGuardBlocked)
    );
}

#[test]
fn notice_after_a_charge_cancel_is_not_a_failed_charge_cancel() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let mut cancels = 0;
    for seq in 1..=2 {
        let mut frame = FrameSnapshot::known(seq, PageId::Confirmation);
        frame.flags.crystal_spend = Some(CrystalSpend::Cancel([448, 570].into()));
        if let EngineStep::Act(intent) = engine.on_frame(seq * 100, frame, |_| unreachable!()) {
            assert_eq!(intent.action, ActionTag::CrystalCancel);
            cancels += 1;
            engine.step(
                210,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
            );
        }
    }
    assert_eq!(cancels, 1);
    let mut visited = false;
    for seq in 3..=10 {
        let step = engine.on_frame(seq * 800, FrameSnapshot::known(seq, PageId::Notice), |_| {
            visited = true;
            RuleDecision::Idle
        });
        assert!(!matches!(step, EngineStep::HoldForUser(_)));
    }
    assert!(visited);
}

#[test]
fn crystal_cancel_requires_fresh_evidence_and_a_persistent_dialog_stops() {
    let mut engine = Engine::new(EngineConfig::default(), 0);
    let cancel = LogicalPoint::new(423, 484);
    let crystal = |sequence| {
        let mut frame = FrameSnapshot::known(sequence, PageId::Confirmation);
        frame.flags.crystal_spend = Some(CrystalSpend::Cancel(cancel));
        frame
    };
    let never = |_| panic!("business rule must not run while the crystal dialog is visible");
    assert_eq!(
        engine.on_frame(1, crystal(1), never),
        EngineStep::Wait(WaitReason::Confirming)
    );
    for (at, seq) in [(2, 2), (1_002, 4)] {
        assert!(
            matches!(engine.on_frame(at, crystal(seq), never), EngineStep::Act(ActionIntent { action: ActionTag::CrystalCancel, input: InputCommand::Tap(point), transaction: None, .. }) if point == cancel)
        );
    }
    assert_eq!(
        engine.on_frame(2_002, crystal(5), never),
        EngineStep::HoldForUser(PauseReason::CrystalSpendGuard)
    );
    assert_eq!(
        engine.step(2_003, EngineEvent::Resume),
        EngineStep::Wait(WaitReason::Confirming)
    );
    assert_eq!(
        engine.on_frame(2_004, FrameSnapshot::known(6, PageId::Confirmation), never),
        EngineStep::Wait(WaitReason::Confirming)
    );
    assert_eq!(
        engine.on_frame(2_005, FrameSnapshot::known(7, PageId::Notice), never),
        EngineStep::Wait(WaitReason::Confirming)
    );
    assert_eq!(
        engine.on_frame(2_006, FrameSnapshot::known(8, PageId::Route), never),
        EngineStep::Wait(WaitReason::Confirming)
    );
    assert_eq!(
        engine.on_frame(2_007, FrameSnapshot::known(9, PageId::Route), |_| {
            RuleDecision::Idle
        }),
        EngineStep::Wait(WaitReason::Idle)
    );
}

#[test]
fn stalled_non_spending_entry_or_route_can_exit_when_the_button_survives_its_last_retry() {
    for (page, tag) in [
        (PageId::Formation, ActionTag::TeamEnter),
        (PageId::Route, ActionTag::RouteSelect),
        (PageId::CodexSlot, ActionTag::CodexOpen),
        (PageId::CodexSlot, ActionTag::CodexReplace),
    ] {
        for watchdog in [Watchdog::Recover, Watchdog::Disabled] {
            let mut engine = Engine::new(
                EngineConfig {
                    watchdog,
                    ..Default::default()
                },
                0,
            );
            let spec = ActionSpec::input(tag, POINT, Completion::Departed).unwrap();
            let mut sends = 0;
            let mut exited = false;
            for n in 1..=64 {
                let now = n * 250;
                let step = engine.on_frame(now, frame(n, page, None), |_| {
                    RuleDecision::Offer(spec.clone())
                });
                match step {
                    EngineStep::Act(intent) if intent.action == tag => {
                        sends += 1;
                        engine.step(
                            now + 2,
                            EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                        );
                    }
                    EngineStep::Act(intent) if intent.action == ActionTag::RecoveryBack => {
                        assert_eq!(watchdog, Watchdog::Recover);
                        exited = true;
                        break;
                    }
                    EngineStep::HoldForUser(PauseReason::ActionNeedsUser) => {
                        assert_eq!(watchdog, Watchdog::Disabled);
                        exited = true;
                        break;
                    }
                    EngineStep::Wait(_) => (),
                    other => panic!("{tag:?}: {other:?}"),
                }
            }
            assert!(exited, "stuck on {tag:?}");
            assert_eq!(sends, 2);
        }
    }
}
