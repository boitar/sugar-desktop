//! Offline integration replay. SUGAR_BATTLE_CORPUS points to the read-only
//! mainland capture archive, SUGAR_BATTLE_ZIP to local runtime-data.zip.
//! No live backend, IPC or external OCR model is involved.
use std::{path::PathBuf, sync::mpsc, time::Duration};
use sugar_assets::Assets;
use sugar_core::{
    ActionTag, DeliveryReport, EngineStep, GoalLedger, PageId, PauseReason,
    combat::{CombatConfig, Priority, Strategy, Target, TaskMode},
    round::Round,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_driver::{
    Delivery, DeviceDriver, Operation, Point, ReplayDelivery, ReplayDriver, Swipe, TimedDriver,
};
use sugar_runner::{
    CN_GAME_PACKAGE, Control, LiveObserver, RunConfiguration, RunEvent, RunState, Runner,
};
use sugar_vision::{Config, RgbaFrame, StubOcr};

const BASIC: &str = "assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png";
const FOUR: &str = "checks/evidence/20261122-s5-reliable-completion/国服/1795402569-1d3f8d61/操作后/004738-000435.png";
#[path = "fixtures/hand.rs"]
mod hand;
use hand::{AFTER, BEFORE};
const DECLARE: &str =
    "checks/evidence/20261125-two-round-collection/cn-battle-start-stall-original.png";
const REWARD: &str = "checks/evidence/20261122-s5-reliable-completion/国服/1795416213-c78d0694/操作前/005446-000080.png";

fn capture(name: &str, portrait: bool, inactive: bool) -> RgbaFrame {
    let base =
        PathBuf::from(std::env::var_os("SUGAR_BATTLE_CORPUS").expect("set SUGAR_BATTLE_CORPUS"));
    let mut image = image::open(base.join(name)).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (1280, 720));
    // No real off-state capture is available. Preserve the observed sword
    // geometry, recolouring only its gold pixels and leaving speed alone.
    if inactive {
        hand::manual(&mut image);
    }
    let image = if portrait {
        image::imageops::rotate90(&image)
    } else {
        image
    };
    let (width, height) = image.dimensions();
    RgbaFrame::from_capture(image.into_raw(), width, height).unwrap()
}

// Observe the real physical driver calls, including touch releases. Watching
// only intent tags would not detect a second rotation or a stray touch_up.
#[derive(Debug, PartialEq, Eq)]
enum Input {
    Tap(Point),
    Drag {
        from: Point,
        to: Point,
        via: Vec<Point>,
        hold: Duration,
    },
    Release,
}

struct Probe {
    replay: ReplayDriver,
    calls: mpsc::Sender<Input>,
}

impl DeviceDriver for Probe {
    fn capture_rgba(&mut self) -> Operation<'_, RgbaFrame> {
        self.replay.capture_rgba()
    }
    fn foreground_package(&mut self) -> Operation<'_, Option<String>> {
        self.replay.foreground_package()
    }
    fn tap<'a>(&'a mut self, point: Point, delivery: &'a Delivery) -> Operation<'a, ()> {
        self.calls.send(Input::Tap(point)).unwrap();
        self.replay.tap(point, delivery)
    }
    fn swipe_with_hold<'a>(
        &'a mut self,
        gesture: Swipe<'a>,
        delivery: &'a Delivery,
    ) -> Operation<'a, ()> {
        self.calls
            .send(Input::Drag {
                from: gesture.from,
                to: gesture.to,
                via: gesture.path.to_vec(),
                hold: gesture.end_hold,
            })
            .unwrap();
        self.replay.swipe_with_hold(gesture, delivery)
    }
    fn touch_up<'a>(&'a mut self, delivery: &'a Delivery) -> Operation<'a, ()> {
        self.calls.send(Input::Release).unwrap();
        self.replay.touch_up(delivery)
    }
    fn back<'a>(&'a mut self, _: &'a Delivery) -> Operation<'a, ()> {
        panic!("back in a battle-only task")
    }
}

#[derive(Debug, Default)]
struct Trace {
    tags: Vec<ActionTag>,
    inputs: Vec<Input>,
    decision: String,
    offered_slot: Option<usize>,
    after_drag: usize,
    cards_played: u32,
}

fn setup() -> (LiveObserver<StubOcr>, RunConfiguration) {
    let archive = std::env::var_os("SUGAR_BATTLE_ZIP").expect("set SUGAR_BATTLE_ZIP");
    let vision = Config {
        locale: Some("zh-CN".into()),
        farming_mode: true,
        ..Default::default()
    };
    let observer = LiveObserver::from_assets(
        Assets::load_runtime(archive).unwrap(),
        vision.clone(),
        StubOcr::default(),
        None,
    )
    .unwrap();
    let catalog = SettingsCatalog::new(observer.assets()).unwrap();
    let compiled = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    let cfg = RunConfiguration {
        engine: compiled.engine,
        rules: compiled.round,
        goals: GoalLedger::new(compiled.goals),
        vision,
    };
    (observer, cfg)
}

async fn run(strategy: Strategy, frames: Vec<RgbaFrame>, portrait: bool) -> Trace {
    run_task(TaskMode::Current, strategy, frames, portrait).await
}

async fn run_task(
    mode: TaskMode,
    strategy: Strategy,
    mut frames: Vec<RgbaFrame>,
    portrait: bool,
) -> Trace {
    let (observer, mut cfg) = setup();
    cfg.set_combat(CombatConfig {
        mode,
        strategy,
        target: Target::Right,
        priority: Priority::Attack,
        ..Default::default()
    })
    .unwrap();
    let round = Round::new(cfg.engine, cfg.rules, cfg.goals, 0);
    let reward = capture(REWARD, portrait, false);
    frames.extend(vec![reward; 4]);
    let replay = ReplayDriver::new(frames, Some(CN_GAME_PACKAGE.into()))
        .with_simulated_delivery([ReplayDelivery::Sent; 4]);
    let (calls, recorded) = mpsc::channel();
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(Probe { replay, calls }, Duration::from_secs(2)),
        observer,
        round,
    );
    let task = tokio::spawn(runner.run());
    channels.control.send(Control::Start).await.unwrap();
    let mut trace = Trace::default();
    let mut sent = 0;
    tokio::time::timeout(Duration::from_secs(18), async {
        loop {
            match channels.events.recv().await.unwrap() {
                RunEvent::Decision(step, _, _, diag) => {
                    let page = diag.unwrap().frame.page;
                    assert!(
                        matches!(page, PageId::Battle | PageId::CardOffer),
                        "{page:?}: {step:?}"
                    );
                    if page == PageId::Battle {
                        let status = channels.status.borrow();
                        let view = status.battle.as_ref().unwrap();
                        if view.hand_count.is_some() {
                            trace.decision.clone_from(&view.decision);
                            if let Some(card) = view.hand.iter().find(|c| c.selected) {
                                trace.offered_slot = Some(card.slot);
                            }
                        }
                        if trace.tags.last() == Some(&ActionTag::BattlePlay) {
                            trace.after_drag += 1;
                        }
                    }
                    if mode == TaskMode::Assist && page == PageId::CardOffer {
                        assert!(matches!(step, EngineStep::Wait(_)));
                        let status = channels.status.borrow();
                        let report = status.battle.as_ref().unwrap();
                        assert_eq!(status.state, RunState::Running);
                        if report.battles == 2
                            && report.phase == sugar_core::combat::CombatPhase::Waiting
                        {
                            trace.cards_played = report.cards_played;
                            return;
                        }
                    }
                    match step {
                        EngineStep::Act(action) => {
                            assert_eq!(page, PageId::Battle, "must not touch the reward");
                            trace.tags.push(action.action);
                        }
                        EngineStep::HoldForUser(reason) => {
                            assert_eq!(mode, TaskMode::Current);
                            assert_eq!(reason, PauseReason::BattleComplete, "{trace:?}");
                            assert_eq!(page, PageId::CardOffer);
                            break;
                        }
                        EngineStep::Wait(_) => {}
                        other => panic!("unexpected step {other:?}"),
                    }
                }
                RunEvent::Delivery { report, .. } => {
                    assert_eq!(report, DeliveryReport::Sent);
                    sent += 1;
                }
                RunEvent::PageObserved { .. } | RunEvent::Release(Ok(())) => {}
                unexpected => panic!("{unexpected:?}"),
            }
        }
        let status = channels
            .status
            .wait_for(|s| s.state == RunState::Paused)
            .await
            .unwrap();
        assert_eq!(status.pause, Some(PauseReason::BattleComplete));
        let report = status.battle.as_ref().unwrap();
        assert_eq!(report.battles, 1);
        trace.cards_played = report.cards_played;
    })
    .await
    .unwrap();
    assert_eq!(sent, trace.tags.len());
    channels.control.send(Control::Stop).await.unwrap();
    let result = task.await.unwrap();
    assert_eq!(result.combat.cards_played, trace.cards_played);
    trace.inputs = recorded.try_iter().collect();
    trace
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn suggest_never_sends_an_input_not_even_a_release() {
    let trace = run(
        Strategy::Suggest,
        vec![capture(BASIC, false, false); 6],
        false,
    )
    .await;
    assert!(
        trace.tags.is_empty() && trace.inputs.is_empty(),
        "{trace:?}"
    );
    assert!(trace.offered_slot.is_some(), "{trace:?}");
    assert_eq!(trace.cards_played, 0);
}

#[test]
#[ignore = "requires Zero final boss and CN declaration captures"]
fn attack_card_swords_do_not_declare_battle() {
    use sugar_runner::Observer;
    let zero = PathBuf::from(std::env::var_os("SUGAR_ZERO_CROWN").unwrap())
        .join("zero/011318-BattleStart.png");
    for (path, expected) in [(DECLARE, true), (zero.to_str().unwrap(), false)] {
        let (mut observer, cfg) = setup();
        let mut round = Round::new(cfg.engine, cfg.rules, cfg.goals, 0);
        let frame = capture(path, false, false);
        let mut declared = false;
        for seq in 1..=8 {
            let seen = observer
                .observe(&frame, seq, &round.config, &round.goals)
                .unwrap();
            assert_eq!(seen.diagnosis.frame.page, PageId::Battle);
            let step = round.on_frame(seq * 125, seen.diagnosis.frame, &seen.rules);
            if let EngineStep::Act(intent) = step.engine {
                assert_eq!(intent.action, ActionTag::BattleStart);
                declared = true;
                break;
            }
        }
        assert_eq!(declared, expected, "{path}");
    }
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn active_auto_is_not_toggled_again_after_a_real_declaration() {
    let mut frames = vec![capture(DECLARE, false, false); 6];
    frames.extend(vec![capture(BASIC, false, false); 7]);
    let trace = run(Strategy::Auto, frames, false).await;
    assert_eq!(trace.tags, [ActionTag::BattleStart], "{trace:?}");
    assert_eq!(trace.inputs[0], Input::Tap([655, 589]));
    assert!(trace.inputs[1..].iter().all(|x| *x == Input::Release));
    assert!(trace.decision.contains("自律"), "{trace:?}");
    assert_eq!(trace.cards_played, 0);
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn rotated_yuki_waits_for_off_then_drags_once_to_the_rightmost_of_four_enemies() {
    let mut frames = vec![capture(FOUR, true, false); 6];
    frames.extend(vec![capture(FOUR, true, true); 13]);
    let trace = run(Strategy::Yuki, frames, true).await;
    assert_eq!(
        trace.tags,
        [ActionTag::BattleAuto, ActionTag::BattlePlay],
        "{trace:?}"
    );
    assert_eq!(trace.inputs[0], Input::Tap([719 - 38, 1063]));
    let Input::Drag {
        from,
        to,
        via,
        hold,
    } = &trace.inputs[1]
    else {
        panic!("{trace:?}")
    };
    assert!((90..=175).contains(&from[0]));
    assert_eq!(via.as_slice(), [[from[0] + 80, from[1]]]);
    assert!(
        (1160..=1205).contains(&to[1]) && (330..=410).contains(&to[0]),
        "{to:?}"
    );
    assert!(*hold >= Duration::from_millis(100));
    assert!(trace.inputs[2..].iter().all(|x| *x == Input::Release));
    assert!(trace.after_drag >= 4, "{trace:?}");
    assert_eq!(trace.cards_played, 0, "unchanged hand is not a receipt");
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn unchanged_gold_swords_do_not_authorise_manual_input() {
    let trace = run(
        Strategy::Yuki,
        vec![capture(BASIC, false, false); 12],
        false,
    )
    .await;
    assert_eq!(trace.tags, [ActionTag::BattleAuto], "{trace:?}");
    assert_eq!(trace.inputs[0], Input::Tap([1063, 38]));
    assert!(trace.inputs[1..].iter().all(|x| *x == Input::Release));
    assert_eq!(trace.cards_played, 0);
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn real_hand_change_counts_once_and_allows_a_new_plan() {
    // Consecutive historical samples: 焰息相触 leaves slot 3. Hand 5→4, AP 3→2.
    // Both turns have white swords substituted to make manual mode possible.
    let mut frames = vec![capture(BEFORE, false, true); 7];
    frames.extend(vec![capture(AFTER, false, true); 9]);
    let trace = run(Strategy::Yuki, frames, false).await;
    assert_eq!(
        trace.tags,
        [ActionTag::BattlePlay, ActionTag::BattlePlay],
        "{trace:?}"
    );
    assert_eq!(trace.cards_played, 1, "{trace:?}");
    let Input::Drag { from, to, .. } = trace.inputs[0] else {
        panic!("{trace:?}")
    };
    assert!(
        hand::expected_drag(from, to),
        "first swipe should use the third card on the right enemy, {trace:?}"
    );
    assert_ne!(trace.inputs[0], trace.inputs[1]);
    assert!(trace.inputs[2..].iter().all(|x| *x == Input::Release));
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn assist_reclaims_control_mid_drag_and_replans_on_the_changed_hand() {
    let manual = capture(BEFORE, false, true);
    let mut frames = vec![manual.clone(); 7];
    frames.extend(vec![capture(BEFORE, false, false); 7]);
    frames.extend(vec![manual; 7]);
    frames.extend(vec![capture(AFTER, false, true); 8]);
    frames.extend(vec![capture(REWARD, false, false); 5]);
    frames.extend(vec![capture(FOUR, false, true); 8]);
    let trace = run_task(TaskMode::Assist, Strategy::Yuki, frames, false).await;
    use ActionTag::{BattleAuto, BattlePlay};
    assert_eq!(
        trace.tags,
        [BattlePlay, BattleAuto, BattlePlay, BattlePlay],
        "{trace:?}"
    );
    assert_eq!(trace.inputs[1], Input::Tap([1063, 38]));
    assert_ne!(trace.inputs[0], trace.inputs[2]);
    assert_eq!(trace.cards_played, 0);
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn stop_and_restart_on_the_same_connection_isolates_tasks_and_keeps_route_switch() {
    use std::sync::Arc;
    use sugar_runner::start_configured;

    let (observer, farm) = setup();
    let current = |strategy| {
        let mut cfg = RunConfiguration {
            engine: farm.engine,
            rules: farm.rules.clone(),
            goals: farm.goals.clone(),
            vision: farm.vision.clone(),
        };
        cfg.set_combat(CombatConfig {
            mode: TaskMode::Current,
            strategy,
            ..Default::default()
        })
        .unwrap();
        Arc::new(cfg)
    };
    let yuki = current(Strategy::Yuki);
    let suggest = current(Strategy::Suggest);
    let round = Round::new(farm.engine, farm.rules.clone(), farm.goals.clone(), 0);
    let replay = ReplayDriver::new(
        vec![capture(BASIC, false, false); 64],
        Some(CN_GAME_PACKAGE.into()),
    )
    .with_simulated_delivery([ReplayDelivery::Sent; 3]);
    let (calls, recorded) = mpsc::channel();
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(Probe { replay, calls }, Duration::from_secs(2)),
        observer,
        round,
    );
    let task = tokio::spawn(runner.run());
    let wait = Duration::from_secs(4);
    tokio::time::timeout(Duration::from_secs(18), async {
        channels
            .control
            .send(Control::RouteNavigation(false))
            .await
            .unwrap();
        let started = start_configured(&channels.control, yuki, wait)
            .await
            .unwrap();
        assert!(!started.route_navigation);
        loop {
            if let RunEvent::Delivery { report, .. } = channels.events.recv().await.unwrap() {
                assert_eq!(report, DeliveryReport::Sent);
                break;
            }
        }
        // Stop while a self-play handover is still waiting for the icon.
        channels.control.send(Control::StopRun).await.unwrap();
        channels
            .status
            .wait_for(|s| s.state == RunState::Idle)
            .await
            .unwrap();
        assert_eq!(
            recorded.try_iter().collect::<Vec<_>>(),
            [Input::Tap([1063, 38]), Input::Release]
        );

        let started = start_configured(&channels.control, suggest, wait)
            .await
            .unwrap();
        assert!(!started.route_navigation);
        assert!(started.page.is_none() && started.latest_image.is_none());
        let fresh = started.battle.unwrap();
        assert_eq!(fresh.config.strategy, Strategy::Suggest);
        assert_eq!(
            (fresh.battles, fresh.cards_played, fresh.hand.len()),
            (0, 0, 0)
        );
        channels
            .status
            .wait_for(|s| {
                s.battle
                    .as_ref()
                    .is_some_and(|b| b.hand.iter().any(|c| c.selected))
            })
            .await
            .unwrap();
        channels.control.send(Control::StopRun).await.unwrap();
        channels
            .status
            .wait_for(|s| s.state == RunState::Idle)
            .await
            .unwrap();
        assert!(
            recorded.try_recv().is_err(),
            "a suggestion must not release or touch"
        );

        channels
            .control
            .send(Control::RouteNavigation(true))
            .await
            .unwrap();
        let started = start_configured(&channels.control, Arc::new(farm), wait)
            .await
            .unwrap();
        assert!(started.route_navigation);
        assert!(started.battle.is_none() && started.page.is_none());
        let mut sequence = 0;
        for _ in 0..5 {
            let status = channels
                .status
                .wait_for(|s| {
                    s.page
                        .is_some_and(|p| p.page == PageId::Battle && p.sequence > sequence)
                })
                .await
                .unwrap();
            assert!(status.battle.is_none() && status.route_navigation);
            sequence = status.page.unwrap().sequence;
        }
        channels.control.send(Control::Stop).await.unwrap();
    })
    .await
    .unwrap();
    let result = task.await.unwrap();
    assert_eq!(result.config.combat.strategy, Strategy::Game);
    assert_eq!(result.config.combat.mode, TaskMode::Farm);
    assert_eq!(result.combat.battles, 0);
    assert_eq!(recorded.try_iter().collect::<Vec<_>>(), [Input::Release]);
}

#[tokio::test]
#[ignore = "requires a private CN hand capture and local runtime data"]
async fn restarting_on_an_unchanged_hand_does_not_resend_the_previous_swipe() {
    let (observer, mut cfg) = setup();
    cfg.set_combat(CombatConfig {
        mode: TaskMode::Current,
        strategy: Strategy::Yuki,
        ..Default::default()
    })
    .unwrap();
    let round = Round::new(cfg.engine, cfg.rules, cfg.goals, 0);
    let replay = ReplayDriver::new(
        vec![capture(BASIC, false, true); 40],
        Some(CN_GAME_PACKAGE.into()),
    )
    .with_simulated_delivery([ReplayDelivery::Unknown]);
    let (calls, recorded) = mpsc::channel();
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(Probe { replay, calls }, Duration::from_secs(2)),
        observer,
        round,
    );
    let task = tokio::spawn(runner.run());
    tokio::time::timeout(Duration::from_secs(15), async {
        channels.control.send(Control::Start).await.unwrap();
        loop {
            if let RunEvent::Delivery { report, .. } = channels.events.recv().await.unwrap() {
                assert_eq!(report, DeliveryReport::DeliveryUnknown);
                break;
            }
        }
        channels.control.send(Control::StopRun).await.unwrap();
        channels
            .status
            .wait_for(|s| s.state == RunState::Idle)
            .await
            .unwrap();
        let paused_at = channels.status.borrow().page.unwrap().sequence;
        channels.control.send(Control::Start).await.unwrap();
        let status = channels
            .status
            .wait_for(|s| s.page.is_some_and(|page| page.sequence >= paused_at + 8))
            .await
            .unwrap();
        assert_eq!(status.battle.as_ref().unwrap().cards_played, 0);
        assert_eq!(status.battle.as_ref().unwrap().decision, "核对暂停前操作");
    })
    .await
    .unwrap();
    channels.control.send(Control::Stop).await.unwrap();
    task.await.unwrap();
    let gestures = recorded
        .try_iter()
        .filter(|input| *input != Input::Release)
        .collect::<Vec<_>>();
    assert!(
        matches!(gestures.as_slice(), [Input::Drag { .. }]),
        "{gestures:?}"
    );
}

#[tokio::test]
#[ignore = "requires private CN battle screenshots and local runtime data"]
async fn assist_only_operates_in_battle_and_switches_auto_off_in_each_fight() {
    let mut frames = Vec::new();
    for _ in 0..2 {
        frames.extend(vec![capture(REWARD, false, false); 5]);
        frames.extend(vec![capture(FOUR, false, false); 6]);
        frames.extend(vec![capture(FOUR, false, true); 12]);
    }
    let trace = run_task(TaskMode::Assist, Strategy::Yuki, frames, false).await;
    assert_eq!(
        trace.tags,
        [ActionTag::BattleAuto, ActionTag::BattlePlay].repeat(2),
        "{trace:?}"
    );
    let inputs: Vec<_> = trace
        .inputs
        .iter()
        .filter(|i| **i != Input::Release)
        .collect();
    assert_eq!(inputs.len(), 4);
    for fight in inputs.as_chunks::<2>().0 {
        assert_eq!(fight[0], &Input::Tap([1063, 38]));
        assert!(matches!(fight[1], Input::Drag { .. }));
    }
}
