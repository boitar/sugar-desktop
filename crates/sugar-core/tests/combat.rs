//! Confirmed frames through the same Round/Engine seam used by the runner.
//! These fixtures exercise transitions, not the accuracy of the visual probes.
use sugar_core::{
    ActionIntent, ActionTag,
    ActionTag::*,
    CrystalSpend,
    DeliveryReport::*,
    EngineConfig, EngineEvent, EngineStep, FrameSnapshot, GoalActor, GoalConfig, GoalLedger,
    GoalSection, InputCommand, LogicalPoint, MotionFingerprint, PageId, PauseReason, Watchdog,
    combat::{
        CardKind::*, CardTactic, CombatCard, CombatConfig, CombatView, Plan, Priority, Strategy,
        Target, TaskMode, plan,
    },
    round::{DecisionDomain, Round, RoundConfig, RoundObservation},
};

fn config(strategy: Strategy) -> CombatConfig {
    CombatConfig {
        mode: TaskMode::Current,
        strategy,
        ..Default::default()
    }
}
fn run(cfg: CombatConfig) -> Round {
    Round::new(
        EngineConfig {
            watchdog: Watchdog::Recover,
            ..Default::default()
        },
        RoundConfig {
            combat: cfg,
            ..Default::default()
        },
        GoalLedger::new(GoalConfig {
            actor: GoalActor::Top,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: false,
            targets: vec![],
            quotas: Default::default(),
        }),
        0,
    )
}
fn board(auto: Option<bool>) -> RoundObservation {
    let mut obs = RoundObservation::default();
    obs.common.battle.enemy_info = Some(false);
    obs.common.battle.declaration_sample = Some(false);
    let v = &mut obs.common.battle.combat;
    *v = CombatView {
        auto,
        auto_point: auto.map(|_| [1063, 38].into()),
        ap: Some(3),
        hand_count: Some(4),
        end_turn: Some([1187, 624].into()),
        signature: 10,
        ..Default::default()
    };
    v.enemies[0] = Some([670, 272].into());
    v.enemies[1] = Some([923, 394].into());
    v.enemies[2] = Some([1128, 427].into());
    for (i, (kind, cost)) in [(Attack, 3), (Skill, 0), (Attack, 2), (Power, 1)]
        .into_iter()
        .enumerate()
    {
        v.hand[i] = Some(CombatCard {
            point: [420 + i as u16 * 136, 590].into(),
            kind,
            cost: Some(cost),
            identity: (1 + i as u32) * 0x1babcb,
        });
    }
    obs
}
fn frame(run: &mut Round, at: u64, obs: &RoundObservation) -> EngineStep {
    let step = run.on_frame(at, FrameSnapshot::known(at + 1, PageId::Battle), obs);
    if matches!(step.engine, EngineStep::Act(_)) {
        assert_eq!(step.domain, DecisionDomain::Battle);
    }
    step.engine
}
fn wait(step: EngineStep) {
    assert!(matches!(step, EngineStep::Wait(_)), "unexpected: {step:?}");
}
fn action(step: EngineStep, tag: ActionTag) -> ActionIntent {
    let EngineStep::Act(act) = step else {
        panic!("expected {tag:?}: {step:?}")
    };
    assert_eq!(act.action, tag);
    act
}
fn warm(run: &mut Round, obs: &RoundObservation) -> EngineStep {
    wait(frame(run, 0, obs));
    wait(frame(run, 130, obs));
    frame(run, 260, obs)
}

#[test]
fn assist_waits_for_a_stable_battle_and_never_follows_into_rewards() {
    let mut r = run(CombatConfig {
        mode: TaskMode::Assist,
        ..config(Strategy::Yuki)
    });
    let blank = RoundObservation::default();
    let turn = board(Some(false));
    for (at, page) in [
        (0, PageId::Home),
        (150, PageId::Home),
        (200_000, PageId::Route),
        (200_150, PageId::Route),
        (200_300, PageId::Confirmation),
        (200_450, PageId::Confirmation),
        (200_600, PageId::Battle),
        (200_750, PageId::Unknown),
        (250_000, PageId::Unknown),
        (250_150, PageId::Loading),
    ] {
        let sample = if page == PageId::Unknown {
            FrameSnapshot::unknown(at + 1, None)
        } else {
            FrameSnapshot::known(at + 1, page)
        };
        wait(r.on_frame(at, sample, &blank).engine);
    }
    assert_eq!(r.combat.battles, 0);
    wait(frame(&mut r, 250_300, &turn));
    wait(frame(&mut r, 250_450, &turn));
    let played = action(frame(&mut r, 250_600, &turn), BattlePlay);
    r.control(250_620, EngineEvent::Delivery(played.attempt, Sent));
    for at in [251_000, 251_150, 500_000] {
        wait(
            r.on_frame(at, FrameSnapshot::known(at + 1, PageId::CardOffer), &blank)
                .engine,
        );
    }
    assert!(!r.combat.active());
    assert_eq!(r.combat.battles, 1);
    let auto = board(Some(true));
    wait(frame(&mut r, 500_150, &auto));
    wait(frame(&mut r, 500_300, &auto));
    let disable = action(frame(&mut r, 500_450, &auto), BattleAuto);
    r.control(500_500, EngineEvent::Delivery(disable.attempt, Sent));
    wait(frame(&mut r, 500_850, &auto));
    wait(frame(&mut r, 501_000, &auto));
    wait(frame(&mut r, 501_150, &turn));
    wait(frame(&mut r, 501_300, &turn));
    action(frame(&mut r, 501_450, &turn), BattlePlay);
    assert_eq!(r.combat.battles, 2);
}

#[test]
fn assist_disables_reopened_auto_once_and_replans_without_claiming_the_old_drag() {
    for report in [Sent, DeliveryUnknown, TimedOut] {
        let mut r = run(CombatConfig {
            mode: TaskMode::Assist,
            ..config(Strategy::Yuki)
        });
        let manual = board(Some(false));
        let old = action(warm(&mut r, &manual), BattlePlay);
        r.control(300, EngineEvent::Delivery(old.attempt, report));
        let auto = board(Some(true));
        wait(frame(&mut r, 1000, &auto));
        let off = action(frame(&mut r, 1150, &auto), BattleAuto);
        assert_eq!(off.input, InputCommand::Tap([1063, 38].into()));
        assert_eq!(r.combat.pending_action(), Some(BattleAuto));
        r.control(1200, EngineEvent::Delivery(off.attempt, Sent));
        for at in [1900, 2050, 2200] {
            wait(frame(&mut r, at, &auto));
        }
        // A hidden switch is not proof of manual control, and the old hand
        // returning unchanged is not permission to drag the same card again.
        for at in [2350, 2500] {
            wait(frame(&mut r, at, &board(None)));
        }
        for at in [2650, 2800, 2950, 3100] {
            wait(frame(&mut r, at, &manual));
        }
        let mut next = manual.clone();
        let view = &mut next.common.battle.combat;
        view.ap = Some(1);
        view.hand[1] = view.hand[2];
        view.hand[2] = view.hand[3].take();
        view.hand_count = Some(3);
        wait(frame(&mut r, 3250, &next));
        wait(frame(&mut r, 3400, &next));
        let play = action(frame(&mut r, 3550, &next), BattlePlay);
        assert_eq!(r.combat.cards_played, 0);
        assert_ne!(old.input, play.input);
        r.control(3600, EngineEvent::Delivery(play.attempt, Sent));
        let view = &mut next.common.battle.combat;
        view.ap = Some(0);
        view.hand[2] = None;
        view.hand_count = Some(2);
        wait(frame(&mut r, 4300, &next));
        wait(frame(&mut r, 4450, &next));
        assert_eq!(r.combat.cards_played, 1);
    }
}

#[test]
fn assist_replans_when_auto_spent_a_different_card_and_the_chosen_card_remains() {
    let mut r = run(CombatConfig {
        mode: TaskMode::Assist,
        ..config(Strategy::Yuki)
    });
    let manual = board(Some(false));
    let old = action(warm(&mut r, &manual), BattlePlay);
    assert_eq!(r.combat.selected_slot, Some(1));
    r.control(300, EngineEvent::Delivery(old.attempt, Sent));
    let auto = board(Some(true));
    wait(frame(&mut r, 1000, &auto));
    let off = action(frame(&mut r, 1150, &auto), BattleAuto);
    r.control(1200, EngineEvent::Delivery(off.attempt, Sent));
    for at in [1900, 2050, 2200] {
        wait(frame(&mut r, at, &manual));
    }
    // The game played slot 3, leaving our zero-cost skill in slot 2.
    let mut next = manual.clone();
    let view = &mut next.common.battle.combat;
    view.hand[2] = view.hand[3].take();
    view.hand_count = Some(3);
    view.hand[1].as_mut().unwrap().point = [600, 595].into();
    for at in [2350, 2500, 2650] {
        wait(frame(&mut r, at, &next));
    }
    next.common.battle.combat.ap = Some(1);
    wait(frame(&mut r, 2800, &next));
    wait(frame(&mut r, 2950, &next));
    let (at, step) = (3100..=6700)
        .step_by(150)
        .map(|at| (at, frame(&mut r, at, &next)))
        .find(|(_, step)| !matches!(step, EngineStep::Wait(_)))
        .expect("stuck waiting on the old hand");
    let play = action(step, BattlePlay);
    assert_eq!(at, 3100);
    assert!(
        matches!(play.input, InputCommand::Swipe { from, .. } if from == LogicalPoint::new(600, 595))
    );
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn assist_restart_during_switch_off_keeps_both_guards_until_the_battle_ends() {
    for restart in [false, true] {
        let mut r = run(CombatConfig {
            mode: TaskMode::Assist,
            ..config(Strategy::Yuki)
        });
        let manual = board(Some(false));
        let auto = board(Some(true));
        let old = action(warm(&mut r, &manual), BattlePlay);
        r.control(300, EngineEvent::Delivery(old.attempt, Sent));
        wait(frame(&mut r, 1000, &auto));
        let off = action(frame(&mut r, 1150, &auto), BattleAuto);
        r.control(1200, EngineEvent::Delivery(off.attempt, DeliveryUnknown));
        r.control(1300, EngineEvent::Pause);
        if restart {
            r.restart(1400, &r.goals.clone());
        } else {
            r.control(1400, EngineEvent::Resume);
        }
        for at in [1900, 2050, 2200, 2350] {
            wait(frame(&mut r, at, &auto));
        }
        for at in [2500, 2650, 2800, 2950] {
            wait(frame(&mut r, at, &manual));
        }
        for at in [3100, 3250, 3400] {
            wait(
                r.on_frame(
                    at,
                    FrameSnapshot::known(at + 1, PageId::CardOffer),
                    &RoundObservation::default(),
                )
                .engine,
            );
        }
        assert_eq!(r.combat.pending_action(), None);
        assert!(!r.combat.active());
        wait(frame(&mut r, 3550, &manual));
        wait(frame(&mut r, 3700, &manual));
        action(frame(&mut r, 3850, &manual), BattlePlay);
        assert_eq!(r.combat.cards_played, 0);
    }
}

#[test]
fn assist_never_taps_auto_on_a_single_flash_or_obscured_or_locked_controls() {
    let mut r = run(CombatConfig {
        mode: TaskMode::Assist,
        ..config(Strategy::Yuki)
    });
    let old = action(warm(&mut r, &board(Some(false))), BattlePlay);
    r.control(300, EngineEvent::Delivery(old.attempt, Sent));
    let auto = board(Some(true));
    let mut locked = auto.clone();
    locked.common.battle.combat.manual_lock = true;
    let mut obscured = auto.clone();
    obscured.common.battle.enemy_info = Some(true);
    let mut missing = auto.clone();
    missing.common.battle.combat.auto_point = None;
    wait(frame(&mut r, 1000, &auto));
    for (now, obs) in [
        (1150, board(None)),
        (1450, locked),
        (1750, obscured),
        (2050, missing),
    ] {
        wait(frame(&mut r, now, &obs));
        wait(frame(&mut r, now + 150, &obs));
        assert_eq!(r.combat.pending_action(), Some(BattlePlay));
    }
    wait(frame(&mut r, 2350, &auto));
    action(frame(&mut r, 2500, &auto), BattleAuto);
}

#[test]
fn current_is_a_fence_not_an_entry_into_farming_or_game_restarts() {
    for strategy in [Strategy::Yuki, Strategy::Auto, Strategy::Suggest] {
        for page in [
            PageId::Home,
            PageId::Route,
            PageId::CardOffer,
            PageId::Settlement,
            PageId::Confirmation,
            PageId::StorageList,
        ] {
            let mut r = run(config(strategy));
            for n in 1..=6 {
                let decision = r.on_frame(
                    n * 10_000,
                    FrameSnapshot::known(n, page),
                    &RoundObservation::default(),
                );
                assert!(
                    matches!(
                        decision.engine,
                        EngineStep::Wait(_) | EngineStep::HoldForUser(_)
                    ),
                    "{page:?} {decision:?}"
                );
            }
        }
        let mut r = run(config(strategy));
        for n in 1..=100 {
            let decision = r.on_frame(
                n * 3_000,
                FrameSnapshot::unknown(n, Some(MotionFingerprint(50))),
                &RoundObservation::default(),
            );
            assert!(matches!(
                decision.engine,
                EngineStep::Wait(_) | EngineStep::HoldForUser(_)
            ));
        }
        let mut r = run(config(strategy));
        let mut crystal = FrameSnapshot::known(1, PageId::Confirmation);
        crystal.flags.crystal_spend = Some(CrystalSpend::Cancel([440, 440].into()));
        assert_eq!(
            r.on_frame(1, crystal, &RoundObservation::default()).engine,
            EngineStep::HoldForUser(PauseReason::CrystalSpendGuard)
        );
    }
}

#[test]
fn suggestion_has_no_side_effects_even_after_unknown_wakeup_and_recovery_deadlines() {
    let mut r = run(config(Strategy::Suggest));
    let mut o = board(Some(true));
    wait(warm(&mut r, &o));
    assert_eq!(r.combat.selected_slot, Some(1));
    for n in 3..=1600 {
        o.common.battle.combat.auto = if n % 23 < 12 { Some(false) } else { Some(true) };
        assert!(matches!(
            frame(&mut r, n * 150, &o),
            EngineStep::Wait(_) | EngineStep::HoldForUser(_)
        ));
    }
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn hand_labels_follow_the_observed_slot_and_never_change_play_priority() {
    let cfg = config(Strategy::Suggest);
    let mut r = run(cfg);
    let mut o = board(Some(false));
    let previous = plan(&o.common.battle.combat, cfg);
    o.battle_hand[1] = sugar_core::combat::BattleHandLabel {
        name: Some("水之源".into()),
        catalog_owner: Some("米卡".into()),
        portrait_owner: None,
    };
    o.common.battle.combat.owner_markers[1] = Some([570, 492].into());
    assert_eq!(plan(&o.common.battle.combat, cfg), previous);
    wait(warm(&mut r, &o));
    assert_eq!(
        r.combat.hand_labels[1].catalog_owner.as_deref(),
        Some("米卡")
    );
    o.battle_hand[1] = Default::default();
    o.common.battle.combat.owner_markers[1] = None;
    wait(frame(&mut r, 450, &o));
    assert_eq!(r.combat.hand_labels[1], Default::default());
    assert_eq!(r.combat.view.owner_markers[1], None);
}

#[test]
fn active_auto_must_be_disengaged_then_visually_confirmed_before_any_swipe() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(true));
    let disable = action(warm(&mut r, &o), BattleAuto);
    assert_eq!(disable.input, InputCommand::Tap([1063, 38].into()));
    r.control(330, EngineEvent::Delivery(disable.attempt, Sent));
    for i in 0..=6 {
        wait(frame(&mut r, 1000 + i * 130, &o));
    }
    o.common.battle.combat.auto = Some(false);
    wait(frame(&mut r, 2100, &o));
    wait(frame(&mut r, 2230, &o));
    let played = action(frame(&mut r, 2360, &o), BattlePlay);
    let InputCommand::Swipe {
        from,
        to,
        end_hold_ms,
        ..
    } = played.input
    else {
        panic!()
    };
    assert_eq!(
        (from, to),
        (LogicalPoint([556, 590]), LogicalPoint([923, 394]))
    );
    assert!(end_hold_ms > 0);
    assert_eq!(r.combat.cards_played, 0);
    r.control(2800, EngineEvent::Delivery(played.attempt, Sent));
    // Drawing a hit number or a flash over the old card is not a receipt.
    for n in 0..=4 {
        o.common.battle.combat.signature = 3 + n;
        wait(frame(&mut r, 3500 + n * 130, &o));
    }
    assert_eq!(r.combat.cards_played, 0);
    o.common.battle.combat.hand[3] = None;
    o.common.battle.combat.hand[1] = o.common.battle.combat.hand[2];
    o.common.battle.combat.hand_count = Some(3);
    wait(frame(&mut r, 4300, &o));
    wait(frame(&mut r, 4430, &o));
    assert_eq!(r.combat.cards_played, 1);
    let mut other = FrameSnapshot::known(4500, PageId::CardOffer);
    wait(r.on_frame(4500, other, &RoundObservation::default()).engine);
    other.sequence += 1;
    assert_eq!(
        r.on_frame(4650, other, &RoundObservation::default()).engine,
        EngineStep::HoldForUser(PauseReason::BattleComplete)
    );
    assert_eq!(r.combat.cards_played, 1);
}

#[test]
fn one_unaffordable_high_cost_card_does_not_crowd_out_a_full_combination() {
    for (target, x) in [
        (Target::Left, 670),
        (Target::Center, 923),
        (Target::Right, 1128),
    ] {
        let mut r = run(CombatConfig {
            priority: Priority::Attack,
            target,
            ..config(Strategy::Yuki)
        });
        let a = action(warm(&mut r, &board(Some(false))), BattlePlay);
        // The 3-cost attack competes with 2-cost + 1-cost + 0-cost.
        assert!(
            matches!(a.input,InputCommand::Swipe {from:LogicalPoint([692,590]),to:LogicalPoint([tx,_]),..} if tx==x)
        );
        assert!(r.combat.reason.contains("3 张"));
    }
}

#[test]
fn game_auto_progress_after_a_long_turn_is_not_an_expired_transition() {
    let mut r = run(CombatConfig {
        strategy: Strategy::Auto,
        ..Default::default()
    });
    let mut o = board(Some(true));
    wait(warm(&mut r, &o));
    for n in 3..=310 {
        wait(frame(&mut r, n * 100, &o));
    }
    // The first frame of a new board still needs its matching second sample.
    o.common.battle.combat.ap = Some(2);
    wait(frame(&mut r, 31_100, &o));
    wait(frame(&mut r, 31_200, &o));
    assert_eq!(r.combat.decision, "游戏自律中");
    for n in 313..=670 {
        wait(frame(&mut r, n * 100, &o));
    }
    for seq in [67_100, 67_200] {
        let step = r.on_frame(
            seq,
            FrameSnapshot::known(seq + 1, PageId::Settlement),
            &RoundObservation::default(),
        );
        wait(step.engine);
    }
    assert!(!r.combat.active());
}

#[test]
fn farm_game_auto_only_enables_the_switch_and_leaves_battle_for_settlement() {
    let mut r = run(CombatConfig {
        strategy: Strategy::Auto,
        ..Default::default()
    });
    let off = board(Some(false));
    let on = board(Some(true));
    let toggle = action(warm(&mut r, &off), BattleAuto);
    assert_eq!(toggle.input, InputCommand::Tap([1063, 38].into()));
    assert_eq!(r.combat.decision, "启用游戏自律");
    r.control(300, EngineEvent::Delivery(toggle.attempt, Sent));
    for at in [500, 650, 850] {
        wait(frame(&mut r, at, &on));
    }
    r.control(900, EngineEvent::Pause);
    r.control(1000, EngineEvent::Resume);
    for at in [1100, 1250, 1500, 1800] {
        wait(frame(&mut r, at, &on));
    }
    assert_eq!(r.combat.cards_played, 0);

    let mut continued = false;
    for at in (2000..=5000).step_by(250) {
        let step = r.on_frame(
            at,
            FrameSnapshot::known(at + 1, PageId::Settlement),
            &RoundObservation::default(),
        );
        if matches!(step.engine, EngineStep::Act(_)) {
            action(step.engine, SettlementContinue);
            continued = true;
            break;
        }
        wait(step.engine);
    }
    assert!(continued);
    assert!(!r.combat.active());
}

#[test]
fn game_auto_animation_time_does_not_pay_for_a_missing_choice_panel() {
    let mut r = run(config(Strategy::Auto));
    let mut o = board(None);
    wait(warm(&mut r, &o));
    for n in 3..=103 {
        wait(frame(&mut r, n * 100, &o));
    }
    o.common.battle.card_choice = true;
    wait(frame(&mut r, 10_400, &o));
    wait(frame(&mut r, 10_500, &o));
    for n in 106..185 {
        wait(frame(&mut r, n * 100, &o));
    }
    assert_eq!(
        frame(&mut r, 18_500, &o),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert!(r.combat.reason.contains("选牌框"));
}

#[test]
fn game_auto_brief_unknown_and_toolbar_occlusion_do_not_mask_a_real_stall() {
    let mut r = run(config(Strategy::Auto));
    let o = board(Some(true));
    wait(warm(&mut r, &o));
    let hidden = board(None);
    for n in 3..=660 {
        let at = n * 100;
        let step = match n {
            130..=145 => {
                r.on_frame(at, FrameSnapshot::unknown(at + 1, None), &hidden)
                    .engine
            }
            146..=169 | 410..=420 => frame(&mut r, at, &hidden),
            _ => frame(&mut r, at, &o),
        };
        if matches!(step, EngineStep::HoldForUser(PauseReason::BattleTakeover)) {
            assert!(
                at >= 65_000,
                "early takeover at {at} for {}",
                r.combat.reason
            );
            assert!(r.combat.reason.contains("一直没动"));
            return;
        }
        wait(step);
    }
    panic!("same board after 65 seconds without progress");
}

#[test]
fn game_auto_one_lock_frame_does_not_pause_but_a_hidden_toolbar_still_times_out() {
    let mut r = run(config(Strategy::Auto));
    let active = board(Some(true));
    wait(warm(&mut r, &active));
    let mut blocked = board(None);
    blocked.common.battle.combat.manual_lock = true;
    wait(frame(&mut r, 400, &blocked));
    wait(frame(&mut r, 500, &active));
    wait(frame(&mut r, 600, &active));
    blocked.common.battle.combat.manual_lock = false;
    for n in 7..307 {
        wait(frame(&mut r, n * 100, &blocked));
    }
    assert_eq!(
        frame(&mut r, 30_700, &blocked),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert!(r.combat.reason.contains("自律开关隐藏"));
}

#[test]
fn unknown_icon_is_never_an_off_switch_and_auto_never_plays_a_card() {
    for strategy in [Strategy::Auto, Strategy::Yuki] {
        let mut r = run(config(strategy));
        let o = board(None);
        wait(warm(&mut r, &o));
        for t in 1..8 {
            wait(frame(&mut r, t * 1000, &o));
        }
    }
    let mut r = run(config(Strategy::Auto));
    let o = board(Some(true));
    wait(warm(&mut r, &o));
    assert_eq!(r.combat.battles, 1);
    let o = board(Some(false));
    wait(frame(&mut r, 400, &o));
    action(frame(&mut r, 560, &o), BattleAuto);
}

#[test]
fn repeated_refusals_pause_and_uncertain_input_is_not_blindly_retried() {
    for result in [DeliveryUnknown, TimedOut, Sent] {
        let mut r = run(config(Strategy::Yuki));
        let o = board(Some(false));
        let a = action(warm(&mut r, &o), BattlePlay);
        r.control(600, EngineEvent::Delivery(a.attempt, result));
        for i in 0..40 {
            wait(frame(&mut r, 1200 + i * 130, &o));
        }
        assert_eq!(
            frame(&mut r, 6800, &o),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        assert_eq!(r.combat.cards_played, 0);
    }
    let mut r = run(config(Strategy::Yuki));
    let o = board(Some(false));
    wait(frame(&mut r, 0, &o));
    for n in 0..3 {
        let t = n * 600 + 120;
        wait(frame(&mut r, t, &o));
        let a = action(frame(&mut r, t + 130, &o), BattlePlay);
        r.control(t + 135, EngineEvent::Delivery(a.attempt, NotSent));
    }
    assert_eq!(
        frame(&mut r, 1990, &o),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(r.combat.rejected_inputs, 3);
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn threat_priority_is_applied_before_the_plan_discards_the_only_attack() {
    let mut o = board(Some(false));
    let view = &mut o.common.battle.combat;
    let skill = view.hand[2].as_mut().unwrap();
    skill.kind = Skill;
    skill.cost = Some(1);
    view.hand[1].as_mut().unwrap().cost = Some(1);
    let cfg = config(Strategy::Yuki);
    let sugar_core::combat::Plan::Play { index, .. } = sugar_core::combat::plan(view, cfg) else {
        panic!("expected a playable hand");
    };
    assert_ne!(index, 0);
    view.enemy_counts[0] = Some(1);
    let sugar_core::combat::Plan::Play { index, .. } = sugar_core::combat::plan(view, cfg) else {
        panic!("the attack is still affordable");
    };
    assert_eq!(index, 0);
    let sugar_core::combat::Plan::Play { index, .. } = sugar_core::combat::plan(
        view,
        CombatConfig {
            priority: Priority::Skill,
            ..cfg
        },
    ) else {
        panic!("the player's skill preference is still playable");
    };
    assert_ne!(index, 0);
}

#[test]
fn tactical_ranking_uses_confirmed_effects_and_never_borrows_future_ap() {
    let cfg = CombatConfig {
        priority: Priority::Tactical,
        ..config(Strategy::Yuki)
    };
    let mut o = board(Some(false));
    let v = &mut o.common.battle.combat;
    assert_eq!(
        plan(v, cfg),
        plan(
            v,
            CombatConfig {
                priority: Priority::Balanced,
                ..cfg
            }
        )
    );
    v.team_vitals.hp_percent = Some(38);
    v.tactics[1] = CardTactic::Draw;
    v.tactics[3] = CardTactic::Heal;
    assert!(matches!(plan(v, cfg), Plan::Play { index: 3, .. }));
    v.team_vitals.hp_percent = Some(100);
    v.tactics[3] = CardTactic::RecoverAp;
    v.hand[3].as_mut().unwrap().cost = Some(4);
    assert!(matches!(
        plan(v, cfg),
        Plan::Play {
            index: 1,
            budget: 2..=3,
            ..
        }
    ));
    v.enemy_counts[0] = Some(1);
    assert!(matches!(plan(v, cfg), Plan::Play { index: 0 | 2, .. }));
    v.tactics[3] = CardTactic::Shield;
    v.hand[3].as_mut().unwrap().cost = Some(1);
    assert!(matches!(plan(v, cfg), Plan::Play { index: 3, .. }));
}

#[test]
fn a_single_unstable_ocr_hint_does_not_change_the_next_gesture() {
    let cfg = CombatConfig {
        priority: Priority::Tactical,
        ..config(Strategy::Yuki)
    };
    let mut r = run(cfg);
    let mut o = board(Some(false));
    o.common.battle.combat.team_vitals.hp_percent = Some(30);
    wait(frame(&mut r, 0, &o));
    wait(frame(&mut r, 130, &o));
    o.common.battle.combat.tactics[3] = CardTactic::Heal;
    action(frame(&mut r, 260, &o), BattlePlay);
    assert_eq!(r.combat.selected_slot, Some(1));
    let mut r = run(cfg);
    action(warm(&mut r, &o), BattlePlay);
    assert_eq!(r.combat.selected_slot, Some(3));
    assert!(r.combat.reason.contains("优先治愈"));
}

#[test]
fn a_proven_padlock_allows_yuki_even_after_a_successful_manual_card_play() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(None);
    o.common.battle.combat.manual_lock = true;
    let played = action(warm(&mut r, &o), BattlePlay);
    r.control(350, EngineEvent::Delivery(played.attempt, Sent));
    o.common.battle.combat.hand[1] = o.common.battle.combat.hand[3].take();
    o.common.battle.combat.hand_count = Some(3);
    wait(frame(&mut r, 1000, &o));
    wait(frame(&mut r, 1130, &o));
    assert_eq!(r.combat.cards_played, 1);
    let mut r = run(config(Strategy::Auto));
    assert_eq!(
        warm(&mut r, &o),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(r.combat.reason, sugar_core::combat::GAME_AUTO_UNAVAILABLE);
}

#[test]
fn an_empty_toolbar_cannot_be_read_as_a_manual_turn() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(None);
    o.common.battle.combat.manual_toolbar = true;
    wait(warm(&mut r, &o));
    assert!(r.combat.reason.contains("遮挡"));
    o.common.battle.combat.manual_lock = true;
    wait(frame(&mut r, 500, &o));
    action(frame(&mut r, 650, &o), BattlePlay);
}

#[test]
fn urgency_breaks_an_equal_countdown_with_health_but_preserves_explicit_target_order() {
    let mut o = board(Some(false));
    let v = &mut o.common.battle.combat;
    v.enemy_counts[0] = Some(3);
    v.enemy_counts[1] = Some(3);
    v.enemy_vitals[0].hp_percent = Some(14);
    v.enemy_vitals[1].hp_percent = Some(63);
    let cfg = config(Strategy::Yuki);
    assert!(matches!(
        plan(
            v,
            CombatConfig {
                target: Target::Urgent,
                ..cfg
            }
        ),
        Plan::Play {
            target: LogicalPoint([670, 272]),
            ..
        }
    ));
    assert!(matches!(
        plan(v, cfg),
        Plan::Play {
            target: LogicalPoint([923, 394]),
            ..
        }
    ));
    v.enemy_counts[1] = Some(2);
    assert!(matches!(
        plan(
            v,
            CombatConfig {
                target: Target::Urgent,
                ..cfg
            }
        ),
        Plan::Play {
            target: LogicalPoint([923, 394]),
            ..
        }
    ));
}

#[test]
fn a_shorter_hand_is_not_a_receipt_when_the_played_card_is_still_visible() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let played = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(played.attempt, Sent));
    let view = &mut o.common.battle.combat;
    view.hand[3] = None;
    view.hand_count = Some(3);
    // The same three cards fan out, including the zero-cost card we dragged.
    for (slot, card) in view.hand.iter_mut().take(3).enumerate() {
        card.as_mut().unwrap().point = [424 + slot as u16 * 168, 590].into();
    }
    wait(frame(&mut r, 960, &o));
    wait(frame(&mut r, 1090, &o));
    assert_eq!(r.combat.cards_played, 0);
    assert!(r.combat.reason.contains("仍需核实选中"));
    wait(frame(&mut r, 1220, &o));
}

#[test]
fn played_card_removal_waits_for_occluded_slots_but_does_not_require_the_ap_meter() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let played = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(played.attempt, Sent));
    let view = &mut o.common.battle.combat;
    view.hand[1] = None;
    let last = view.hand[3].take();
    view.hand_count = Some(3);
    view.ap = None;
    wait(frame(&mut r, 960, &o));
    wait(frame(&mut r, 1090, &o));
    assert_eq!(r.combat.cards_played, 0);
    o.common.battle.combat.hand[1] = last;
    wait(frame(&mut r, 1220, &o));
    wait(frame(&mut r, 1350, &o));
    assert_eq!(r.combat.cards_played, 1);
    wait(frame(&mut r, 1480, &o));
    assert_eq!(r.combat.cards_played, 1);
}

#[test]
fn an_identical_copy_in_the_hand_does_not_hide_a_verified_single_play() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let hand = &mut o.common.battle.combat.hand;
    let position = hand[2].unwrap().point;
    hand[2] = hand[1].map(|card| CombatCard {
        point: position,
        ..card
    });
    let played = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(played.attempt, Sent));
    let view = &mut o.common.battle.combat;
    view.hand[2] = view.hand[3].take();
    view.hand_count = Some(3);
    wait(frame(&mut r, 960, &o));
    wait(frame(&mut r, 1090, &o));
    assert_eq!(r.combat.cards_played, 1);
}

#[test]
fn duplicate_copy_with_fan_tilt_hash_drift_verifies_when_hand_shrinks_and_ap_paid() {
    use sugar_core::combat::CardKind;
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let hand = &mut o.common.battle.combat.hand;
    // Two 1-cost attacks whose fan-angle art hashes differ by 5 bits (>4),
    // while after slot 0 leaves, slot 1 shifts into slot 0 and drifts within 4 bits.
    hand[0] = Some(CombatCard {
        point: [341, 605].into(),
        cost: Some(1),
        kind: CardKind::Attack,
        identity: 0x00FF_0000,
    });
    hand[1] = Some(CombatCard {
        point: [517, 590].into(),
        cost: Some(1),
        kind: CardKind::Attack,
        identity: 0x00FF_001F, // 5 bits away from hand[0]
    });
    hand[2] = Some(CombatCard {
        point: [693, 590].into(),
        cost: Some(1),
        kind: CardKind::Skill,
        identity: 0xAA00_0000,
    });
    hand[3] = Some(CombatCard {
        point: [869, 605].into(),
        cost: Some(1),
        kind: CardKind::Skill,
        identity: 0x5500_0000,
    });
    o.common.battle.combat.ap = Some(2);
    let played = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(played.attempt, Sent));
    let view = &mut o.common.battle.combat;
    view.ap = Some(1);
    view.hand_count = Some(3);
    view.hand[0] = Some(CombatCard {
        point: [429, 596].into(),
        cost: Some(1),
        kind: CardKind::Attack,
        identity: 0x00FF_000F, // 4 bits away from old hand[0] -> selected_copy_left is false
    });
    view.hand[1] = view.hand[2];
    view.hand[2] = view.hand[3].take();
    wait(frame(&mut r, 960, &o));
    wait(frame(&mut r, 1500, &o));
    assert_eq!(r.combat.cards_played, 1);
}

#[test]
fn stopping_then_starting_the_same_battle_cannot_repeat_an_unconfirmed_swipe() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let played = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(played.attempt, DeliveryUnknown));
    r.control(330, EngineEvent::Pause);
    let goals = r.goals.clone();
    r.restart(350, &goals);
    wait(frame(&mut r, 1000, &o));
    wait(frame(&mut r, 1130, &o));
    wait(frame(&mut r, 1260, &o));
    assert_eq!(r.combat.cards_played, 0);

    // Hand changes while the player is in control only unblock this run.
    o.common.battle.combat.hand[1] = o.common.battle.combat.hand[3].take();
    o.common.battle.combat.hand_count = Some(3);
    wait(frame(&mut r, 1400, &o));
    wait(frame(&mut r, 1530, &o));
    action(frame(&mut r, 1660, &o), BattlePlay);
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn no_early_end_turn_under_partial_hand_and_zero_cost_cards_remain_playable() {
    let cfg = CombatConfig {
        auto_end_turn: true,
        ..config(Strategy::Yuki)
    };
    let mut r = run(cfg);
    let mut o = board(Some(false));
    o.common.battle.combat.ap = Some(0);
    action(warm(&mut r, &o), BattlePlay);
    let mut r = run(cfg);
    o.common.battle.combat.hand[1] = None;
    wait(warm(&mut r, &o));
    for i in 0..20 {
        wait(frame(&mut r, 500 + i * 130, &o));
    }
    o.common.battle.combat.hand[1] = Some(CombatCard {
        point: [515, 600].into(),
        cost: Some(1),
        kind: Skill,
        identity: 4622,
    });
    wait(frame(&mut r, 3500, &o));
    wait(frame(&mut r, 3620, &o));
    wait(frame(&mut r, 3750, &o));
    let a = action(frame(&mut r, 4200, &o), BattleEndTurn);
    r.control(4250, EngineEvent::Delivery(a.attempt, Sent));
    assert_eq!(r.combat.turns, 0);
    o.common.battle.combat.ap = Some(3);
    wait(frame(&mut r, 5100, &o));
    wait(frame(&mut r, 5220, &o));
    assert_eq!(r.combat.turns, 1);
}

#[test]
fn stable_declaration_waits_for_feedback_and_only_retries_once() {
    let mut r = run(config(Strategy::Auto));
    let mut o = board(None);
    o.common.battle.combat = CombatView::default();
    o.common.battle.declaration_sample = Some(true);
    let a = action(warm(&mut r, &o), BattleStart);
    r.control(316, EngineEvent::Delivery(a.attempt, Sent));
    for i in 0..7 {
        wait(frame(&mut r, 960 + i * 140, &o));
    }
    let second = action(frame(&mut r, 2010, &o), BattleStart);
    r.control(2066, EngineEvent::Delivery(second.attempt, Sent));
    wait(frame(&mut r, 3600, &o));
    assert_eq!(
        frame(&mut r, 3800, &o),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
}

#[test]
fn yuki_disengages_native_auto_before_declaring_a_fight() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(true));
    o.common.battle.combat.hand.fill(None);
    o.common.battle.combat.end_turn = None;
    o.common.battle.declaration_sample = Some(true);
    let a = action(warm(&mut r, &o), BattleAuto);
    r.control(310, EngineEvent::Delivery(a.attempt, Sent));
    wait(frame(&mut r, 900, &o));
    wait(frame(&mut r, 1030, &o));
    o.common.battle.combat.auto = Some(false);
    wait(frame(&mut r, 1160, &o));
    wait(frame(&mut r, 1290, &o));
    action(frame(&mut r, 1420, &o), BattleStart);
}

#[test]
fn pause_and_rearm_cannot_claim_the_players_move() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let a = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(a.attempt, DeliveryUnknown));
    r.control(330, EngineEvent::Pause);
    o.common.battle.combat.hand[1] = o.common.battle.combat.hand[3];
    o.common.battle.combat.hand[3] = None;
    o.common.battle.combat.hand_count = Some(3);
    r.control(2500, EngineEvent::Resume);
    wait(frame(&mut r, 3000, &o));
    wait(frame(&mut r, 3150, &o));
    wait(frame(&mut r, 3300, &o));
    action(frame(&mut r, 3450, &o), BattlePlay);
    assert_eq!(r.combat.battles, 1);
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn pause_does_not_allow_repeating_a_drag_with_unknown_delivery() {
    let mut r = run(config(Strategy::Yuki));
    let o = board(Some(false));
    let a = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(a.attempt, DeliveryUnknown));
    r.control(330, EngineEvent::Pause);
    r.control(2500, EngineEvent::Resume);
    for t in [3000, 3150, 3300, 3600, 4100, 4800, 5400, 6000] {
        wait(frame(&mut r, t, &o));
    }
    assert_eq!(
        frame(&mut r, 6400, &o),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn an_imminent_enemy_changes_target_and_zero_cost_setup_is_not_free_time() {
    let mut o = board(Some(false));
    let view = &mut o.common.battle.combat;
    view.enemy_counts = [Some(1), Some(7), None, None, None];
    let cfg = CombatConfig {
        target: Target::Urgent,
        ..config(Strategy::Yuki)
    };
    let mut r = run(cfg);
    let a = action(warm(&mut r, &o), BattlePlay);
    assert!(matches!(a.input, InputCommand::Swipe { from, to, .. }
        if from == LogicalPoint([692,590]) && to == LogicalPoint([670,272])));
    let mut r = run(cfg);
    o.common.battle.combat.enemy_counts[0] = Some(0);
    wait(warm(&mut r, &o));
    assert!(r.combat.reason.contains("敌方当前行动"));
}

#[test]
fn hand_change_before_a_delivery_report_is_not_a_receipt() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let a = action(warm(&mut r, &o), BattlePlay);
    o.common.battle.combat.hand[3] = None;
    o.common.battle.combat.hand_count = Some(3);
    wait(frame(&mut r, 1000, &o));
    wait(frame(&mut r, 1130, &o));
    assert_eq!(r.combat.cards_played, 0);
    r.control(1200, EngineEvent::Delivery(a.attempt, NotSent));
    wait(frame(&mut r, 1270, &o));
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn sortie_does_not_accept_native_auto() {
    assert!(
        CombatConfig {
            mode: TaskMode::Sortie,
            strategy: Strategy::Auto,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        CombatConfig {
            mode: TaskMode::Sortie,
            strategy: Strategy::Yuki,
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
}

fn show_choices(o: &mut RoundObservation) {
    o.common.battle.card_choice = true;
    let pane = &mut o.common.battle.combat;
    *pane = CombatView {
        choices: [
            Some(CombatCard {
                point: [441, 359].into(),
                kind: Skill,
                cost: Some(0),
                identity: 1234,
            }),
            Some(CombatCard {
                point: [764, 359].into(),
                kind: Attack,
                cost: Some(0),
                identity: 3456,
            }),
            None,
            None,
        ],
        ..Default::default()
    };
}

#[test]
fn a_resolved_card_choice_interrupts_pure_hand_receipt_wait_without_bookkeeping() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    let play = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(play.attempt, Sent));
    show_choices(&mut o);
    wait(frame(&mut r, 1000, &o));
    wait(frame(&mut r, 1130, &o));
    action(frame(&mut r, 1260, &o), BattleCardChoice);
    assert_eq!(r.combat.cards_played, 0);
}

#[test]
fn sent_auto_off_yields_to_stable_choices_then_rechecks_the_switch() {
    for auto in [false, true] {
        let mut r = run(config(Strategy::Yuki));
        let mut o = board(Some(true));
        let off = action(warm(&mut r, &o), BattleAuto);
        r.control(330, EngineEvent::Delivery(off.attempt, Sent));
        show_choices(&mut o);
        wait(frame(&mut r, 1000, &o));
        wait(frame(&mut r, 1130, &o));
        let pick = action(frame(&mut r, 1260, &o), BattleCardChoice);
        assert_eq!(pick.input, InputCommand::Tap([764, 359].into()));
        r.control(1290, EngineEvent::Delivery(pick.attempt, Sent));
        wait(frame(&mut r, 1900, &o));

        let turn = board(Some(auto));
        wait(frame(&mut r, 2100, &turn));
        wait(frame(&mut r, 2230, &turn));
        let next = frame(&mut r, 2360, &turn);
        action(next, if auto { BattleAuto } else { BattlePlay });
        assert_eq!((r.combat.cards_played, r.combat.turns), (0, 0));
    }
}

#[test]
fn auto_off_keeps_waiting_through_a_flash_incomplete_choices_and_animation() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(true));
    let off = action(warm(&mut r, &o), BattleAuto);
    r.control(330, EngineEvent::Delivery(off.attempt, Sent));
    show_choices(&mut o);
    wait(frame(&mut r, 1000, &o));
    for (start, slot) in [(1130, 1), (1520, 0)] {
        o.common.battle.combat.choices[slot] = None;
        for at in [start, start + 130, start + 260] {
            wait(frame(&mut r, at, &o));
        }
    }
    o.common.battle.card_choice = false;
    for at in [1910, 2040, 2170, 2300] {
        wait(frame(&mut r, at, &o));
    }
    for at in [2430, 2560, 2690] {
        wait(frame(&mut r, at, &board(Some(true))));
    }
    assert_eq!((r.combat.cards_played, r.combat.turns), (0, 0));
}

#[test]
fn a_choice_does_not_resolve_an_unreported_or_uncertain_auto_switch() {
    for report in [None, Some(DeliveryUnknown), Some(TimedOut), Some(NotSent)] {
        let mut r = run(config(Strategy::Yuki));
        let mut o = board(Some(true));
        let off = action(warm(&mut r, &o), BattleAuto);
        if let Some(result) = report {
            r.control(330, EngineEvent::Delivery(off.attempt, result));
        }
        show_choices(&mut o);
        wait(frame(&mut r, 1000, &o));
        if report == Some(NotSent) {
            // The rejected gesture is gone. The panel can be handled on its own.
            action(frame(&mut r, 1130, &o), BattleCardChoice);
            assert_eq!(r.combat.rejected_inputs, 1);
        } else {
            wait(frame(&mut r, 1130, &o));
            wait(frame(&mut r, 1260, &o));
        }
        assert_eq!((r.combat.cards_played, r.combat.turns), (0, 0));
    }
}

#[test]
fn a_choice_after_end_turn_does_not_prove_a_new_turn() {
    let mut r = run(CombatConfig {
        auto_end_turn: true,
        ..config(Strategy::Yuki)
    });
    let mut o = board(Some(false));
    o.common.battle.combat.ap = Some(0);
    o.common.battle.combat.hand[1].as_mut().unwrap().cost = Some(1);
    wait(warm(&mut r, &o));
    let end = action(frame(&mut r, 700, &o), BattleEndTurn);
    r.control(730, EngineEvent::Delivery(end.attempt, Sent));
    show_choices(&mut o);
    wait(frame(&mut r, 1500, &o));
    wait(frame(&mut r, 1630, &o));
    action(frame(&mut r, 1760, &o), BattleCardChoice);
    assert_eq!((r.combat.cards_played, r.combat.turns), (0, 0));
}

#[test]
fn mid_battle_flash_and_long_animation_do_not_trigger_first_frame_takeover() {
    let mut r = run(CombatConfig {
        mode: TaskMode::Farm,
        ..config(Strategy::Auto)
    });
    let hidden = board(None);
    let ready = board(Some(true));
    wait(warm(&mut r, &hidden));
    for n in 3..=140 {
        wait(frame(&mut r, n * 100, &hidden));
    }
    // Mid-battle FlashEffect interrupt clears pre-flash transition budget.
    for n in 141..=160 {
        let at = n * 100;
        let step = r
            .on_frame(
                at,
                FrameSnapshot::known(at + 1, PageId::FlashEffect),
                &RoundObservation::default(),
            )
            .engine;
        assert!(!matches!(step, EngineStep::HoldForUser(PauseReason::BattleTakeover)));
    }
    // Brief Battle transition + 17s epiphany animation (PageId::Unknown) pushing past 30s from start.
    wait(frame(&mut r, 16_500, &hidden));
    wait(frame(&mut r, 17_000, &hidden));
    for n in 180..=350 {
        let at = n * 100;
        let step = r
            .on_frame(at, FrameSnapshot::unknown(at + 1, None), &hidden)
            .engine;
        assert!(!matches!(step, EngineStep::HoldForUser(PauseReason::BattleTakeover)));
    }
    // Returning to Battle after 35.5s must not pause immediately on frame 1.
    wait(frame(&mut r, 35_500, &hidden));
    wait(frame(&mut r, 35_600, &ready));
    let resumed = frame(&mut r, 35_750, &ready);
    assert!(!matches!(
        resumed,
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    ));
}

#[test]
fn returning_from_unknown_to_ready_battle_does_not_pause_on_seed_frame() {
    let mut r = run(config(Strategy::Auto));
    let hidden = board(None);
    let ready = board(Some(true));
    wait(warm(&mut r, &hidden));
    for n in 3..=295 {
        wait(frame(&mut r, n * 100, &hidden));
    }
    for n in 296..=315 {
        let at = n * 100;
        let step = r
            .on_frame(at, FrameSnapshot::unknown(at + 1, None), &hidden)
            .engine;
        assert!(!matches!(step, EngineStep::HoldForUser(PauseReason::BattleTakeover)));
    }
    // Even without a modal interrupt, returning to a readable battle after >30s
    // must allow frame 2 to settle and clear unread_since.
    wait(frame(&mut r, 31_600, &ready));
    let resumed = frame(&mut r, 31_750, &ready);
    assert!(!matches!(
        resumed,
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    ));
}

#[test]
fn status_hand_with_animated_identity_and_end_turn_jitter_ends_turn_and_verifies_lower_ap_next_turn() {
    let cfg = CombatConfig {
        mode: TaskMode::Farm,
        auto_end_turn: true,
        ..config(Strategy::Yuki)
    };
    let mut r = run(cfg);
    let mut o = board(Some(false));
    let v = &mut o.common.battle.combat;
    v.ap = Some(4);
    v.hand_count = Some(3);
    v.hand = [None; 10];
    for i in 0..3 {
        v.hand[i] = Some(CombatCard {
            point: [424 + i as u16 * 176, 592].into(),
            kind: Status,
            cost: None,
            identity: 0x1111_0000 + i as u32,
        });
    }
    assert_eq!(plan(&o.common.battle.combat, cfg), Plan::End([1187, 624].into()));
    wait(frame(&mut r, 0, &o));
    // Simulate wild purple breakdown VFX changing Status identity by 16 bits + 1px end_turn pulse.
    o.common.battle.combat.hand[2].as_mut().unwrap().identity ^= 0xFFFF_0000;
    o.common.battle.combat.end_turn = Some([1186, 624].into());
    wait(frame(&mut r, 150, &o));
    o.common.battle.combat.hand[2].as_mut().unwrap().identity ^= 0x00FF_FF00;
    o.common.battle.combat.end_turn = Some([1187, 624].into());
    wait(frame(&mut r, 300, &o));
    let end = action(frame(&mut r, 750, &o), BattleEndTurn);
    r.control(770, EngineEvent::Delivery(end.attempt, Sent));

    // Remaining-AP Confirmation popup + enemy-turn Unknown frames mark left_turn = true,
    // so Turn 2 verifies even though AP drops from 4 to 3.
    let _ = r.on_frame(
        900,
        FrameSnapshot::known(901, PageId::Confirmation),
        &RoundObservation::default(),
    );
    let _ = r.on_frame(
        1_200,
        FrameSnapshot::unknown(1_201, None),
        &RoundObservation::default(),
    );
    let mut next_turn = board(Some(false));
    next_turn.common.battle.combat.ap = Some(3);
    next_turn.common.battle.combat.hand_count = Some(4);
    wait(frame(&mut r, 1_800, &next_turn));
    wait(frame(&mut r, 1_950, &next_turn));
    assert_eq!(r.combat.turns, 1);
    action(frame(&mut r, 2_100, &next_turn), BattlePlay);
}

#[test]
fn zero_cost_ap_gain_confirms_play_and_swaying_enemy_with_foil_shimmer_stays_stable() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    // First frame at enemy x=670, second frame sways 13px to x=683 + 5-bit foil shimmer on card art.
    wait(frame(&mut r, 0, &o));
    o.common.battle.combat.enemies[0] = Some([683, 276].into());
    o.common.battle.combat.hand[1].as_mut().unwrap().identity ^= 0b1_1111;
    wait(frame(&mut r, 140, &o));
    let played = action(frame(&mut r, 280, &o), BattlePlay);
    r.control(300, EngineEvent::Delivery(played.attempt, Sent));

    // Playing a 0-cost card that gains AP and draws a card keeps hand_count == 4 while ap rises 3 -> 4.
    let mut after = o.clone();
    after.common.battle.combat.ap = Some(4);
    after.common.battle.combat.hand[1] = Some(CombatCard {
        point: [556, 590].into(),
        kind: Attack,
        cost: Some(2),
        identity: 0x0F0F_F0F0,
    });
    wait(frame(&mut r, 950, &after));
    wait(frame(&mut r, 1_100, &after));
    assert_eq!(r.combat.cards_played, 1);
}

#[test]
fn stealthed_target_bounceback_switches_to_another_enemy_same_turn() {
    let mut r = run(CombatConfig {
        target: Target::Left,
        priority: Priority::Attack,
        ..config(Strategy::Yuki)
    });
    let mut o = board(Some(false));
    o.common.battle.combat.hand[1].as_mut().unwrap().cost = Some(1);
    let first = action(warm(&mut r, &o), BattlePlay);
    assert!(matches!(
        first.input,
        InputCommand::Swipe { to, .. } if to == LogicalPoint::new(670, 272)
    ));
    r.control(300, EngineEvent::Delivery(first.attempt, Sent));

    // Wait past feedback timeout with unchanged board (simulating stealth/taunt bounceback).
    wait(frame(&mut r, 6_000, &o));
    let switched = action(frame(&mut r, 6_600, &o), BattlePlay);
    assert!(
        matches!(
            switched.input,
            InputCommand::Swipe { to, .. } if to == LogicalPoint::new(923, 394)
        ),
        "expected switch to enemy[1], got {:?}",
        switched.input
    );
}

#[test]
fn bottom_hand_discard_overlay_handles_optional_confirm_and_mandatory_two_step_select() {
    // 1. Optional discard (0/1, confirm `[✓]` already enabled) clears in 1 tap.
    let mut r = run(config(Strategy::Yuki));
    let o = board(Some(false));
    let play = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(play.attempt, Sent));

    let mut overlay = RoundObservation::default();
    overlay.common.battle.enemy_info = Some(false);
    overlay.common.battle.card_choice = true;
    overlay.common.battle.combat = CombatView {
        hand_count: Some(7),
        choice_tap: Some([1192, 636].into()),
        signature: 111,
        ..Default::default()
    };
    wait(frame(&mut r, 1000, &overlay));
    wait(frame(&mut r, 1150, &overlay));
    let confirm = action(frame(&mut r, 1300, &overlay), BattleCardChoice);
    assert_eq!(confirm.input, InputCommand::Tap([1192, 636].into()));
    r.control(1330, EngineEvent::Delivery(confirm.attempt, Sent));

    let resumed = board(Some(false));
    wait(frame(&mut r, 2100, &resumed));
    wait(frame(&mut r, 2250, &resumed));
    action(frame(&mut r, 2400, &resumed), BattlePlay);

    // 2. Mandatory discard (confirm disabled -> tap hand card -> confirm lights up -> tap confirm),
    // also verifying that `enemy_info = None` on an obscured overlay still completes cleanly.
    let mut r2 = run(config(Strategy::Yuki));
    let play2 = action(warm(&mut r2, &o), BattlePlay);
    r2.control(310, EngineEvent::Delivery(play2.attempt, Sent));

    let mut step1 = RoundObservation::default();
    step1.common.battle.card_choice = true;
    step1.common.battle.combat = CombatView {
        hand_count: Some(7),
        choice_tap: Some([640, 610].into()),
        signature: 222,
        ..Default::default()
    };
    wait(frame(&mut r2, 1000, &step1));
    wait(frame(&mut r2, 1150, &step1));
    wait(frame(&mut r2, 1300, &step1));
    let select_card = action(frame(&mut r2, 1450, &step1), BattleCardChoice);
    assert_eq!(select_card.input, InputCommand::Tap([640, 610].into()));
    r2.control(1480, EngineEvent::Delivery(select_card.attempt, Sent));

    let mut step2 = step1.clone();
    step2.common.battle.combat.choice_tap = Some([1192, 636].into());
    step2.common.battle.combat.signature = 333;
    wait(frame(&mut r2, 2200, &step2));
    wait(frame(&mut r2, 2350, &step2));
    let confirm2 = action(frame(&mut r2, 2500, &step2), BattleCardChoice);
    assert_eq!(confirm2.input, InputCommand::Tap([1192, 636].into()));
    r2.control(2530, EngineEvent::Delivery(confirm2.attempt, Sent));

    wait(frame(&mut r2, 3300, &resumed));
    wait(frame(&mut r2, 3450, &resumed));
    wait(frame(&mut r2, 3600, &resumed));
    action(frame(&mut r2, 3750, &resumed), BattlePlay);
}

#[test]
fn zero_cost_full_hand_play_that_replenishes_same_card_advances_on_slot_and_tenacity_progress() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    o.common.battle.combat.enemy_vitals[1].tenacity_percent = Some(100);
    let play = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(play.attempt, Sent));

    // Playing 0-cost slot 1 drew/generated an identical copy into slot 0 while
    // shifting slot 1 to a different (kind, cost) and dropping enemy tenacity 100 -> 96.
    let mut after = o.clone();
    after.common.battle.combat.enemy_vitals[1].tenacity_percent = Some(96);
    let copy = o.common.battle.combat.hand[1].unwrap();
    after.common.battle.combat.hand[0] = Some(CombatCard {
        point: [420, 590].into(),
        ..copy
    });
    after.common.battle.combat.hand[1] = Some(CombatCard {
        point: [556, 590].into(),
        kind: Attack,
        cost: Some(2),
        identity: 0x0A0A_0A0A,
    });
    wait(frame(&mut r, 1500, &after));
    wait(frame(&mut r, 1650, &after));
    action(frame(&mut r, 1800, &after), BattlePlay);

    // Direct battlefield progress (enemy HP/tenacity drop) also advances when an
    // unrelated passive token slot (e.g. Roswita's 劍穗) flashes unread (`None`).
    let mut r2 = run(config(Strategy::Yuki));
    let mut o2 = board(Some(false));
    o2.common.battle.combat.enemy_vitals[1].hp_percent = Some(80);
    let play2 = action(warm(&mut r2, &o2), BattlePlay);
    r2.control(310, EngineEvent::Delivery(play2.attempt, Sent));
    let mut flashing = o2.clone();
    flashing.common.battle.combat.enemy_vitals[1].hp_percent = Some(62);
    flashing.common.battle.combat.hand[2] = None;
    wait(frame(&mut r2, 1500, &flashing));
    wait(frame(&mut r2, 1650, &flashing));
    let settled = board(Some(false));
    wait(frame(&mut r2, 1800, &settled));
    action(frame(&mut r2, 1950, &settled), BattlePlay);
}

#[test]
fn enemy_countdown_flicker_at_zero_ap_does_not_reset_end_turn_debounce_or_pause() {
    let mut r = run(CombatConfig {
        auto_end_turn: true,
        ..config(Strategy::Yuki)
    });
    let mut o = board(Some(false));
    o.common.battle.combat.ap = Some(0);
    o.common.battle.combat.hand[1].as_mut().unwrap().cost = Some(1);
    o.common.battle.combat.enemy_counts[0] = Some(2);
    wait(frame(&mut r, 0, &o));
    wait(frame(&mut r, 150, &o));
    // First settled Plan::End starts the 400 ms debounce.
    wait(frame(&mut r, 300, &o));
    // Swaying enemy flickers its countdown to None while hand/AP/end_turn stay identical.
    let mut flickered = o.clone();
    flickered.common.battle.combat.enemy_counts[0] = None;
    wait(frame(&mut r, 500, &flickered));
    // Once two frames settle again past 400 ms from t=300, End Turn fires immediately.
    action(frame(&mut r, 720, &flickered), BattleEndTurn);
}

#[test]
fn card_play_triggering_long_wave_transition_and_opening_draw_waits_past_6s_and_advances() {
    let mut r = run(config(Strategy::Yuki));
    let mut o = board(Some(false));
    o.common.battle.combat.manual_lock = true;
    o.common.battle.combat.auto = None;
    let play = action(warm(&mut r, &o), BattlePlay);
    r.control(310, EngineEvent::Delivery(play.attempt, Sent));

    // Wave 1 dies -> Wave 2 spawns -> `[唯一/開幕]` auto-activates while drawing `01/10`:
    // `end_turn` stays `None` past the standard 6s input timeout (`f97c7436`).
    let mut drawing = o.clone();
    drawing.common.battle.combat.end_turn = None;
    drawing.common.battle.combat.enemies = [None; 5];
    drawing.common.battle.combat.hand = [None; 10];
    drawing.common.battle.combat.hand_count = Some(1);
    wait(frame(&mut r, 5_100, &drawing));
    wait(frame(&mut r, 6_500, &drawing));
    wait(frame(&mut r, 7_500, &drawing));

    // Wave 2 finishes dealing a fresh 4-card hand (AP reset to 3, brand-new enemy)
    // with one slot briefly unread; control returns and planning resumes cleanly.
    let mut wave2 = o.clone();
    wave2.common.battle.combat.hand_count = Some(4);
    wave2.common.battle.combat.hand[0] = Some(CombatCard {
        point: [390, 590].into(),
        kind: Attack,
        cost: Some(1),
        identity: 0x1111_2222,
    });
    wave2.common.battle.combat.hand[1] = Some(CombatCard {
        point: [520, 590].into(),
        kind: Skill,
        cost: Some(0),
        identity: 0x3333_4444,
    });
    wave2.common.battle.combat.hand[2] = None;
    wave2.common.battle.combat.hand[3] = Some(CombatCard {
        point: [780, 590].into(),
        kind: Attack,
        cost: Some(2),
        identity: 0x5555_6666,
    });
    // First frame advances pending (`AdvancedWithoutReceipt`), then two settled frames play.
    wait(frame(&mut r, 8_200, &wave2));
    let mut settled = wave2.clone();
    settled.common.battle.combat.hand[2] = Some(CombatCard {
        point: [650, 590].into(),
        kind: Skill,
        cost: Some(1),
        identity: 0x7777_8888,
    });
    wait(frame(&mut r, 8_350, &settled));
    wait(frame(&mut r, 8_500, &settled));
    action(frame(&mut r, 8_650, &settled), BattlePlay);
}

#[test]
fn lowered_condition_locked_card_at_remaining_ap_is_skipped_and_ends_turn() {
    let mut r = run(CombatConfig {
        auto_end_turn: true,
        ..config(Strategy::Yuki)
    });
    let mut o = board(Some(false));
    o.common.battle.combat.ap = Some(1);
    o.common.battle.combat.hand_count = Some(3);
    o.common.battle.combat.hand = [None; 10];
    o.common.battle.combat.hand[0] = Some(CombatCard {
        point: [318, 683].into(),
        kind: Attack,
        cost: Some(3),
        identity: 0xAAAA_0001,
    });
    // Condition-locked 1-cost Skill (e.g. 劍之共鳴) lowered +69px to y=668 even at AP=1.
    o.common.battle.combat.hand[1] = Some(CombatCard {
        point: [462, 668].into(),
        kind: Skill,
        cost: Some(1),
        identity: 0xBBBB_0002,
    });
    o.common.battle.combat.hand[2] = Some(CombatCard {
        point: [606, 663].into(),
        kind: Status,
        cost: None,
        identity: 0xCCCC_0003,
    });
    wait(frame(&mut r, 0, &o));
    wait(frame(&mut r, 150, &o));
    wait(frame(&mut r, 300, &o));
    action(frame(&mut r, 750, &o), BattleEndTurn);
}
