use std::{
    env, fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use sugar_core::{
    ActionTag, DeliveryReport, EngineEvent, EngineStep, FrameSnapshot, GoalLedger, InputCommand,
    LogicalPoint, PageId, Recovery, WaitReason,
    round::{Round, RoundConfig},
    route_events::{EventIdentity, EventTitle},
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_driver::{ReplayDelivery, ReplayDriver, TimedDriver};
use sugar_ocr_onnx::LocalOcr;
use sugar_runner::{
    CN_GAME_PACKAGE, Control, InputRejection, LiveObserver, ObservedFrame, Observer, RunEvent,
    Runner,
};
use sugar_vision::{Config, RgbaFrame};
use tokio::time::timeout;

fn local(name: &str) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}"))
}

fn frame(name: &str) -> RgbaFrame {
    let pixels = image::open(local("SUGAR_AUDIT_ROUTE_DIR").join(name))
        .unwrap()
        .into_rgba8();
    assert_eq!(pixels.dimensions(), (1280, 720));
    RgbaFrame::new(pixels.into_raw()).unwrap()
}

enum Fault {
    None,
    CloseAnchor(Arc<AtomicBool>),
    EventBinding,
}

#[test]
#[ignore = "local CN interrupt, story and purchase dialog captures"]
fn interrupt_banner_requires_arrow_and_stops_retrying_on_persistent_error() {
    let (mut observer, mut round) = ready(Fault::None);
    let original = image::open(local("SUGAR_INTERRUPT_FRAME"))
        .unwrap()
        .into_rgba8();
    let mut masked = original.clone();
    for y in 600..640 {
        for x in 620..660 {
            masked.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
        }
    }
    for (i, pixels) in [
        masked,
        image::RgbaImage::new(1280, 720),
        image::open(local("SUGAR_STORY_FRAME"))
            .unwrap()
            .into_rgba8(),
        image::open(local("SUGAR_PAID_FRAME")).unwrap().into_rgba8(),
        image::open(local("SUGAR_CRYSTAL_FRAME"))
            .unwrap()
            .into_rgba8(),
    ]
    .into_iter()
    .enumerate()
    {
        let image = RgbaFrame::new(pixels.into_raw()).unwrap();
        let seen = observer
            .observe(&image, i as u64 + 1, &round.config, &round.goals)
            .unwrap();
        assert_ne!(
            seen.diagnosis.proof.as_deref(),
            Some("interrupt-tap"),
            "negative {i}"
        );
    }
    let image = RgbaFrame::new(original.into_raw()).unwrap();
    let mut taps = Vec::new();
    let mut recovered = false;
    for i in 0..=40 {
        let now = i * 250;
        let seen = observer
            .observe(&image, i + 6, &round.config, &round.goals)
            .unwrap();
        let frame = seen.diagnosis.frame;
        assert_eq!(frame.page, PageId::Notice, "{frame:?}");
        assert_eq!(seen.diagnosis.proof.as_deref(), Some("interrupt-tap"));
        match round.on_frame(now, frame, &seen.rules).engine {
            EngineStep::Act(a) => {
                assert_eq!(a.input, InputCommand::Tap(LogicalPoint::new(640, 653)));
                taps.push(now);
                round.control(
                    now + 1,
                    EngineEvent::Delivery(a.attempt, DeliveryReport::Sent),
                );
            }
            EngineStep::Recover(r) if r.reason == Recovery::Watchdog => {
                recovered = true;
                break;
            }
            EngineStep::Wait(_) => {}
            other => panic!("{other:?}"),
        }
    }
    eprintln!("interrupt taps {taps:?}");
    assert_eq!(taps.len(), 2);
    assert!(taps[0] <= 500 && recovered);
}

#[test]
#[ignore = "local CN route, dialog and incident frames"]
fn survey_dialog_replays_both_false_cancels_and_respects_real_overlays() {
    let (mut observer, mut round) = ready(Fault::None);
    let compact = frame("frame-1796889139372-0.png");
    let opening = frame("frame-1796889150721-1.png");
    let incident = |name: &str| {
        let pixels = image::open(local("SUGAR_MAP_INCIDENT").join(name))
            .unwrap()
            .into_rgba8();
        RgbaFrame::new(pixels.into_raw()).unwrap()
    };
    let first = incident("frame-01.png");
    let last = incident("frame-02.png");
    let mut cancels = 0;
    let mut resumed = false;
    for (i, (now, image)) in [
        (0, &compact),
        (200, &compact),
        (950, &opening),
        (1200, &opening),
        (1500, &opening),
        (1900, &opening),
        (3300, &first),
        (3550, &first),
        (3900, &last),
        (4300, &last),
        (5100, &last),
        (6200, &last),
        (7200, &last),
    ]
    .into_iter()
    .enumerate()
    {
        let seen = observer
            .observe(image, i as u64 + 1, &round.config, &round.goals)
            .unwrap();
        if now >= 3300 {
            let mut corrected = seen.diagnosis.frame;
            if corrected.page == PageId::NetworkDialog {
                assert!(round.correct_survey_dialog(&mut corrected, &seen.rules));
                let mut retry = seen.diagnosis.frame;
                retry.flags.network_retry = true;
                assert!(!round.correct_survey_dialog(&mut retry, &seen.rules));
                let mut missing = seen.rules.clone();
                missing.route.survey_view = None;
                let mut weak = seen.diagnosis.frame;
                assert!(!round.correct_survey_dialog(&mut weak, &missing));
            }
            assert_eq!(corrected.page, PageId::ExpandedMap);
            assert_eq!(corrected.rotation, Some(sugar_core::Rotation::Normal));
        }
        let step = round.on_frame(now, seen.diagnosis.frame, &seen.rules);
        eprintln!(
            "{now} {:?} {:?} {:?}",
            seen.diagnosis.frame.page,
            seen.rules.route.survey_view.as_ref().map(|v| v.links.len()),
            step.engine
        );
        if let EngineStep::Act(a) = step.engine {
            if now >= 3300 {
                cancels += usize::from(a.action == ActionTag::DismissModal);
                resumed |= matches!(a.action, ActionTag::Scroll | ActionTag::Navigate);
            }
            round.control(
                now + 1,
                EngineEvent::Delivery(a.attempt, DeliveryReport::Sent),
            );
        }
    }
    assert_eq!(cancels, 0);
    assert!(resumed);
    for (seq, name) in [(14, "SUGAR_PAID_FRAME"), (15, "SUGAR_CRYSTAL_FRAME")] {
        let pixels = image::open(local(name)).unwrap().into_rgba8();
        let image = RgbaFrame::new(pixels.into_raw()).unwrap();
        let seen = observer
            .observe(&image, seq, &round.config, &round.goals)
            .unwrap();
        let mut frame = seen.diagnosis.frame;
        assert!(!round.correct_survey_dialog(&mut frame, &seen.rules));
        assert!(seen.rules.route.survey_view.is_none());
        if seq == 15 {
            assert!(frame.flags.crystal_spend.is_some(), "{frame:?}");
        } else {
            assert!(
                matches!(frame.page, PageId::Confirmation | PageId::NetworkDialog),
                "{frame:?}"
            );
        }
    }
    let mut selected = false;
    let (mut observer, mut round) = ready(Fault::None);
    round.set_route_navigation(false);
    for seq in 1..=12 {
        let seen = observer
            .observe(&compact, seq, &round.config, &round.goals)
            .unwrap();
        assert!(!seen.rules.route.survey_enabled);
        if let EngineStep::Act(a) = round
            .on_frame(seq * 250, seen.diagnosis.frame, &seen.rules)
            .engine
        {
            assert_eq!(a.action, ActionTag::RouteSelect);
            selected = true;
            break;
        }
    }
    assert!(selected);
}

#[test]
#[ignore = "requires the three local S3 route-node captures and portable runtime bundle"]
fn real_node_details_never_reach_the_network_dialog_rule() {
    for name in [
        "frame-1796915841144-0.png",
        "frame-1796915859502-1.png",
        "frame-1796915876176-2.png",
    ] {
        let (mut observer, mut round) = ready(Fault::None);
        let compact = frame("frame-1796889139372-0.png");
        let details = frame(name);
        let expanded = frame("frame-1796889150721-1.png");
        let mut dismissal = false;
        let mut back = false;
        for (idx, (now, image)) in [
            (0, &compact),
            (200, &compact),
            (950, &details),
            (1_150, &details),
            (1_450, &details),
            (2_500, &details),
            (3_200, &expanded),
            (3_450, &expanded),
        ]
        .into_iter()
        .enumerate()
        {
            let seen = observer
                .observe(image, idx as u64 + 1, &round.config, &round.goals)
                .unwrap();
            if std::ptr::eq(image, &details) {
                assert_eq!(seen.diagnosis.frame.page, PageId::ExpandedMap, "{name}");
                assert_eq!(
                    seen.diagnosis.proof.as_deref(),
                    Some("route-map-node-details")
                );
                assert!(seen.rules.route.survey_view.is_none());
            } else {
                assert!(!seen.rules.route.survey_node_details);
            }
            let result = round.on_frame(now, seen.diagnosis.frame, &seen.rules);
            if let EngineStep::Act(intent) = result.engine {
                assert_ne!(intent.action, ActionTag::DismissModal);
                match intent.input {
                    InputCommand::Tap(point) if point == LogicalPoint::new(1210, 665) => {
                        assert!(!dismissal && std::ptr::eq(image, &details));
                        dismissal = true;
                    }
                    InputCommand::Back => {
                        assert!(dismissal && !back && std::ptr::eq(image, &details));
                        back = true;
                    }
                    _ => {}
                }
                round.control(
                    now + 1,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
        }
        assert!(dismissal, "{name} did not try to dismiss the details");
        assert!(back, "{name} did not try bounded recovery when held open");
    }
}

struct FaultObserver {
    live: LiveObserver<LocalOcr>,
    fault: Fault,
}

impl Observer for FaultObserver {
    fn clear(&mut self) {
        self.live.clear();
    }

    fn observe(
        &mut self,
        image: &RgbaFrame,
        sequence: u64,
        config: &RoundConfig,
        goals: &GoalLedger,
    ) -> anyhow::Result<ObservedFrame> {
        let mut seen = self.live.observe(image, sequence, config, goals)?;
        match &self.fault {
            Fault::CloseAnchor(lose_page) if seen.diagnosis.frame.page == PageId::ExpandedMap => {
                // Retain the real foreground witness; only same-page exit recognition failed.
                seen.rules.season.s1.expanded_controls_verified = false;
                if lose_page.load(Ordering::Relaxed) {
                    seen.diagnosis.frame =
                        FrameSnapshot::unknown(sequence, seen.diagnosis.frame.motion);
                }
            }
            Fault::EventBinding if seen.diagnosis.frame.page == PageId::Event => {
                // Real scene and layout, but the catalog's required follow-up did not bind.
                let event = &mut seen.rules.route.event;
                event.identity = EventIdentity::Ambiguous;
                event.stage = None;
                event.title = EventTitle::Unread;
                event.fixed = None;
                event.title_preset = None;
                event.configured_followup = true;
                event.fallback_panels.clear();
            }
            _ => {}
        }
        Ok(seen)
    }
}

fn ready(fault: Fault) -> (FaultObserver, Round) {
    let mut live = LiveObserver::load_local(local("SUGAR_AUDIT_ASSETS"), Config::default(), None)
        .unwrap()
        .with_route_survey();
    let catalog = SettingsCatalog::new(live.assets()).unwrap();
    let data = fs::read(local("SUGAR_AUDIT_SETTINGS")).unwrap();
    let mut run = SugarSettings::decode_active(&data, &catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    live.prepare(&mut run.round);
    run.round.routes.map.farming = true;
    run.round.routes.event.enabled = true;
    run.round.routes.event.declare_battle = false;
    run.round.disable_route_survey = false;
    live.configure_vision(Config {
        season: run.effective_season.map(i64::from),
        ..Config::default()
    });
    (
        FaultObserver { live, fault },
        Round::new(run.engine, run.round, GoalLedger::new(run.goals), 0),
    )
}

#[tokio::test]
#[ignore = "requires the local CN route captures and portable runtime bundle"]
async fn real_map_frames_disabled_survey_back_is_gated_and_does_not_tap_the_lost_anchor() {
    for (lose_page, package, expected) in [
        (false, CN_GAME_PACKAGE, DeliveryReport::Sent),
        (true, CN_GAME_PACKAGE, DeliveryReport::Sent),
        (true, "offline.foreign-foreground", DeliveryReport::NotSent),
    ] {
        map_close_with_fault(lose_page, package, expected).await;
    }
}

async fn map_close_with_fault(lose_page: bool, package: &str, expected: DeliveryReport) {
    let obscured = Arc::new(AtomicBool::new(false));
    let (observer, round) = ready(Fault::CloseAnchor(Arc::clone(&obscured)));
    let compact = frame("frame-1796889139372-0.png");
    let expanded = frame("frame-1796889150721-1.png");
    let frames = (0..2)
        .map(|_| compact.clone())
        .chain((0..30).map(|_| expanded.clone()))
        .collect();
    let driver = ReplayDriver::new(frames, Some(package.to_owned()))
        .with_simulated_delivery([ReplayDelivery::Sent, ReplayDelivery::Sent]);
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(driver, Duration::from_secs(2)),
        observer,
        round,
    );
    let task = tokio::spawn(runner.run());
    channels.control.send(Control::Start).await.unwrap();
    timeout(Duration::from_secs(10), async {
        let mut expanded_seen = false;
        let mut expected_delivery = None;
        let mut foreground_rejected = false;
        loop {
            match channels.events.recv().await.unwrap() {
                RunEvent::Decision(EngineStep::Wait(WaitReason::Idle), _, Some(route), _)
                    if !expanded_seen && route.reason.contains("展开地图，读取") =>
                {
                    // Idle here means Round confirmed the map; a first candidate frame is insufficient.
                    if channels
                        .status
                        .borrow()
                        .page
                        .is_some_and(|page| page.page == PageId::ExpandedMap)
                    {
                        expanded_seen = true;
                        channels
                            .control
                            .send(Control::RouteNavigation(false))
                            .await
                            .unwrap();
                        obscured.store(lose_page, Ordering::Relaxed);
                    }
                }
                RunEvent::Decision(EngineStep::Act(intent), ..)
                    if intent.action == ActionTag::RecoveryBack =>
                {
                    assert!(expanded_seen);
                    expected_delivery = Some(intent.attempt);
                }
                RunEvent::Delivery { attempt, report } if Some(attempt) == expected_delivery => {
                    assert_eq!(report, expected);
                    assert_eq!(foreground_rejected, report == DeliveryReport::NotSent);
                    break;
                }
                RunEvent::InputRejected { attempt, reason }
                    if Some(attempt) == expected_delivery =>
                {
                    assert_eq!(reason, InputRejection::ForeignForeground);
                    foreground_rejected = true;
                }
                RunEvent::Decision(EngineStep::Act(intent), ..) => {
                    assert_eq!(
                        intent.action,
                        ActionTag::Navigate,
                        "unexpected map input {intent:?}"
                    );
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    channels.control.send(Control::Stop).await.unwrap();
    task.await.unwrap();
}

#[test]
#[ignore = "requires the local CN event capture and portable runtime bundle"]
fn real_event_with_failed_binding_rechecks_only_a_bounded_number_of_times() {
    use sugar_core::{BoardFingerprint, route_events::FallbackPanel};
    // The same foreground can have panel text, only panel geometry, or neither.
    // Step the game clock; a wall-clock runner timeout is not a recovery policy.
    let (mut observer, initial) = ready(Fault::EventBinding);
    let image = frame("frame-1796882859387-0.png");
    let seen = observer
        .observe(&image, 1, &initial.config, &initial.goals)
        .unwrap();
    assert_eq!(seen.diagnosis.frame.page, PageId::Event);
    assert_eq!(seen.diagnosis.frame.subtype, Some(1));
    for (panel, available) in [(true, false), (false, false), (true, true)] {
        let (_, mut round) = ready(Fault::None);
        let mut rules = seen.rules.clone();
        let event = &mut rules.route.event;
        event.panel_boards.clear();
        event.partial = false;
        if panel {
            event.panel_boards.push(Some(BoardFingerprint(1)));
        }
        if available {
            event.fallback_panels.push(FallbackPanel {
                available: true,
                safe_exit: false,
                title: Some(BoardFingerprint(2)),
            });
        }
        let mut backs = 0;
        let mut reviewed = 0;
        let mut done = false;
        for seq in 1..=110 {
            let now = (seq - 1) * 500;
            let frame = FrameSnapshot {
                sequence: seq,
                ..seen.diagnosis.frame
            };
            let step = round.on_frame(now, frame, &rules);
            match step.engine {
                EngineStep::Recover(r) if r.reason == Recovery::RecheckFrame => {
                    reviewed += 1;
                    assert!(reviewed <= 3);
                }
                EngineStep::Recover(r) => {
                    assert!(!available && r.ticket.is_some());
                    assert_eq!(r.reason, Recovery::StaticUnknown);
                    assert_eq!(backs, usize::from(!panel));
                    assert_eq!(
                        step.event_decision.unwrap().recovery_reason,
                        Some("事件后续阶段未绑定")
                    );
                    done = true;
                    break;
                }
                EngineStep::Act(a) if available => {
                    assert_eq!(a.action, ActionTag::EventChoice);
                    assert_eq!(a.input, InputCommand::Tap(LogicalPoint::new(640, 575)));
                    assert!(now <= 3000);
                    done = true;
                    break;
                }
                EngineStep::Act(a) => {
                    assert!(!panel && backs == 0 && now >= 12000);
                    assert_eq!(a.action, ActionTag::RecoveryBack);
                    assert_eq!(a.input, InputCommand::Back);
                    backs += 1;
                    round.control(
                        now + 1,
                        EngineEvent::Delivery(a.attempt, DeliveryReport::Sent),
                    );
                }
                EngineStep::Wait(_) => {}
                other => panic!("{other:?}"),
            }
        }
        eprintln!("panel={panel} available={available} backs={backs} reviews={reviewed}");
        assert!(done && reviewed > 0);
    }
}
