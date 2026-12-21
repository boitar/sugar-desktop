use sugar_core::{
    ActionIntent, ActionTag, CrystalSpend, DeliveryReport, EngineConfig, EngineEvent, EngineStep,
    EventQuotas, FrameSnapshot, GoalActor, GoalConfig, GoalLedger, GoalSection, InputCommand,
    PageId, PageVisit, PauseReason, RuleContext, RuleDecision,
    combat::{CombatConfig, Strategy, TaskMode},
    round::{DecisionDomain, Round, RoundConfig, RoundObservation},
    sortie::{SortieConfig, SortieEvidence, SortiePanel, SortieState},
};

fn fixture(limit: u16) -> Round {
    let config = RoundConfig {
        combat: CombatConfig {
            mode: TaskMode::Sortie,
            strategy: Strategy::Yuki,
            accept_entry_cost: true,
            difficulty: Some(60),
            round_limit: limit,
            ..Default::default()
        },
        ..Default::default()
    };
    Round::new(
        EngineConfig::default(),
        config,
        GoalLedger::new(GoalConfig {
            actor: GoalActor::Middle,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: false,
            targets: Vec::new(),
            quotas: EventQuotas::default(),
        }),
        0,
    )
}

fn panel(panel: SortiePanel) -> SortieEvidence {
    SortieEvidence {
        panel,
        entry_cost: (panel == SortiePanel::Formation).then_some(10),
        level: Some(60),
        button: Some([825, 601].into()),
        ..Default::default()
    }
}

fn step(round: &mut Round, at: u64, page: PageId, evidence: SortieEvidence) -> EngineStep {
    let mut observed = RoundObservation {
        sortie: evidence,
        ..Default::default()
    };
    observed.common.battle.enemy_info = Some(false);
    observed.common.battle.declaration_needed = Some(false);
    let frame = if page == PageId::Unknown {
        FrameSnapshot::unknown(at, None)
    } else {
        FrameSnapshot::known(at, page)
    };
    let out = round.on_frame(at, frame, &observed);
    if let EngineStep::Act(intent) = &out.engine {
        assert_eq!(out.domain, DecisionDomain::Sortie, "{intent:?}");
    }
    out.engine
}

fn drive(round: &mut Round, at: u64, page: PageId, evidence: SortieEvidence) -> ActionIntent {
    for offset in [0, 220, 500, 790, 1100] {
        match step(round, at + offset, page, evidence) {
            EngineStep::Act(intent) => {
                assert_eq!(
                    intent.input,
                    InputCommand::Tap(evidence.level_button.or(evidence.button).unwrap())
                );
                return intent;
            }
            EngineStep::Wait(_) => {}
            other => panic!(
                "unexpected {other:?} for {:?} ({})",
                evidence.panel,
                round.sortie.reason()
            ),
        }
    }
    panic!(
        "{:?} did not progress ({})",
        evidence.panel,
        round.sortie.reason()
    )
}

fn send(round: &mut Round, at: u64, page: PageId, evidence: SortieEvidence, tag: ActionTag) {
    let intent = drive(round, at, page, evidence);
    assert_eq!(intent.action, tag);
    round.control(
        at + 1200,
        EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
    );
}

fn battle(round: &mut Round, at: u64) {
    for offset in [0, 240, 560] {
        assert!(matches!(
            step(
                round,
                at + offset,
                PageId::Battle,
                SortieEvidence::default()
            ),
            EngineStep::Wait(_)
        ));
    }
}

#[test]
fn actual_round_selects_level_then_two_distinct_results_end_only_sortie() {
    use SortiePanel::*;
    let mut round = fixture(2);
    send(
        &mut round,
        100,
        PageId::Home,
        panel(Home),
        ActionTag::SortieOpen,
    );
    send(
        &mut round,
        1600,
        PageId::Unknown,
        SortieEvidence {
            level: Some(40),
            level_button: Some([430, 290].into()),
            ..panel(Lobby)
        },
        ActionTag::SortieDifficulty,
    );
    send(
        &mut round,
        3800,
        PageId::Unknown,
        panel(Lobby),
        ActionTag::SortieOpen,
    );
    send(
        &mut round,
        5400,
        PageId::Formation,
        panel(Formation),
        ActionTag::SortieStart,
    );
    send(
        &mut round,
        7000,
        PageId::Confirmation,
        panel(Simulation),
        ActionTag::SortieStart,
    );
    battle(&mut round, 8600);
    send(
        &mut round,
        9800,
        PageId::ExplorationResult,
        panel(Won),
        ActionTag::SortieContinue,
    );
    assert_eq!((round.sortie.completed(), round.sortie.wins()), (1, 1));
    step(&mut round, 11040, PageId::ExplorationResult, panel(Won));
    assert_eq!(round.sortie.completed(), 1);
    send(
        &mut round,
        11500,
        PageId::Confirmation,
        panel(Resume),
        ActionTag::SortieContinue,
    );
    battle(&mut round, 13100);
    step(&mut round, 14000, PageId::Unknown, panel(Lost));
    assert_eq!(
        step(&mut round, 14300, PageId::Unknown, panel(Lost)),
        EngineStep::HoldForUser(PauseReason::SortieComplete)
    );
    assert_eq!((round.sortie.completed(), round.sortie.wins()), (2, 1));
    assert_eq!(round.goals.checkpoint(), 0.0);
    round.restart(15000, &round.goals.clone());
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn old_result_visible_at_start_does_not_count_as_a_new_attempt() {
    let mut round = fixture(1);
    send(
        &mut round,
        20,
        PageId::ExplorationResult,
        panel(SortiePanel::Won),
        ActionTag::SortieContinue,
    );
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn unsent_does_not_spend_retry_and_uncertain_launch_never_repeats() {
    let mut round = fixture(1);
    let view = panel(SortiePanel::Simulation);
    for (start, delivery) in [
        (100, DeliveryReport::NotSent),
        (1800, DeliveryReport::NotSent),
        (3500, DeliveryReport::DeliveryUnknown),
    ] {
        let act = drive(&mut round, start, PageId::Confirmation, view);
        assert_eq!(act.action, ActionTag::SortieStart);
        round.control(start + 1200, EngineEvent::Delivery(act.attempt, delivery));
    }
    assert_eq!(
        step(&mut round, 6600, PageId::Confirmation, view),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn no_bypass_of_confirmation_charge_disconnect_and_frame_quality_guards() {
    let view = panel(SortiePanel::Simulation);
    let mut frame = FrameSnapshot::known(4, PageId::Confirmation);
    frame.flags.crystal_spend = Some(CrystalSpend::ConfirmOnly);
    assert_eq!(view.normalize(frame), frame);
    frame.flags.crystal_spend = None;
    frame.flags.overlay_incomplete = true;
    assert_eq!(view.normalize(frame), frame);
    frame.flags.overlay_incomplete = false;
    frame.page = PageId::NetworkDialog;
    frame.subtype = Some(3);
    assert_eq!(view.normalize(frame), frame);
    frame.subtype = None;
    frame.flags.network_retry = true;
    assert_eq!(view.normalize(frame), frame);
    let mut round = fixture(1);
    round.config.combat.mode = TaskMode::Farm;
    let observations = RoundObservation {
        sortie: view,
        ..Default::default()
    };
    round.on_frame(
        100,
        FrameSnapshot::known(1, PageId::Confirmation),
        &observations,
    );
    assert_eq!(
        round
            .on_frame(
                400,
                FrameSnapshot::known(2, PageId::Confirmation),
                &observations
            )
            .domain,
        DecisionDomain::Modal
    );
}

#[test]
fn missing_or_conflicting_level_charges_and_party_choice_require_the_player() {
    use SortiePanel::*;
    for evidence in [
        panel(Payment),
        panel(ChooseMember),
        panel(Unavailable),
        SortieEvidence {
            level: Some(80),
            ..panel(Simulation)
        },
        SortieEvidence {
            level: None,
            ..panel(Resume)
        },
    ] {
        let mut round = fixture(1);
        step(&mut round, 100, PageId::Unknown, evidence);
        if evidence.level.is_none() {
            assert!(matches!(
                step(&mut round, 500, PageId::Unknown, evidence),
                EngineStep::Wait(_)
            ));
        }
        assert_eq!(
            step(&mut round, 4600, PageId::Unknown, evidence),
            EngineStep::HoldForUser(PauseReason::BattleTakeover),
            "{:?}",
            evidence.panel
        );
    }
}

#[test]
fn unverified_farm_mode_and_unknown_launch_popup_do_not_inherit_the_sortie_tap() {
    for page in [
        PageId::Battle,
        PageId::Route,
        PageId::StorageList,
        PageId::Waypoint44,
        PageId::Waypoint45,
        PageId::Waypoint46,
        PageId::Waypoint47,
        PageId::Waypoint48,
        PageId::Waypoint49,
        PageId::Waypoint50,
        PageId::ClinicReport,
        PageId::Clinic,
        PageId::Formation,
        PageId::NightmarePrompt,
        PageId::PowerNotice,
        PageId::CollapseNotice,
        PageId::Confirmation,
        PageId::CodexSlot,
        PageId::CardOffer,
    ] {
        let mut round = fixture(1);
        step(&mut round, 100, page, SortieEvidence::default());
        assert_eq!(
            step(&mut round, 400, page, SortieEvidence::default()),
            EngineStep::HoldForUser(PauseReason::BattleTakeover),
            "{page:?}"
        );
    }
    let mut round = fixture(2);
    send(
        &mut round,
        100,
        PageId::Formation,
        panel(SortiePanel::Formation),
        ActionTag::SortieStart,
    );
    step(
        &mut round,
        1600,
        PageId::Confirmation,
        SortieEvidence::default(),
    );
    assert_eq!(
        step(
            &mut round,
            1900,
            PageId::Confirmation,
            SortieEvidence::default()
        ),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn unrecognized_completion_does_not_cycle_back_into_lobby() {
    let mut round = fixture(2);
    send(
        &mut round,
        100,
        PageId::Confirmation,
        panel(SortiePanel::Resume),
        ActionTag::SortieContinue,
    );
    battle(&mut round, 1600);
    step(&mut round, 3000, PageId::Unknown, panel(SortiePanel::Lobby));
    assert_eq!(
        step(&mut round, 3400, PageId::Unknown, panel(SortiePanel::Lobby)),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn an_unread_lobby_after_open_does_not_repeat_or_start_normal_farming() {
    let mut round = fixture(1);
    send(
        &mut round,
        500,
        PageId::Home,
        panel(SortiePanel::Home),
        ActionTag::SortieOpen,
    );
    let missing = SortieEvidence {
        button: None,
        ..panel(SortiePanel::Lobby)
    };
    for time in [1_910, 2_400, 3_090, 4_100, 5_300] {
        assert!(matches!(
            step(&mut round, time, PageId::Unknown, missing),
            EngineStep::Wait(_)
        ));
    }
    assert_eq!(
        step(&mut round, 7_100, PageId::Unknown, missing),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn paid_entry_waits_through_team_echo_and_requires_new_authorization_next_round() {
    use SortiePanel::*;
    for report in [
        DeliveryReport::Sent,
        DeliveryReport::DeliveryUnknown,
        DeliveryReport::TimedOut,
    ] {
        let mut round = fixture(2);
        let team = panel(Formation);
        let enter = drive(&mut round, 100, PageId::Formation, team);
        assert_eq!(enter.action, ActionTag::SortieStart);
        round.control(610, EngineEvent::Delivery(enter.attempt, report));
        for now in [1250, 1800] {
            let result = step(&mut round, now, PageId::Formation, team);
            assert!(
                matches!(result, EngineStep::Wait(_)),
                "{report:?} t={now}: {result:?} · {}",
                round.sortie.reason()
            );
        }
        assert_eq!(round.sortie.completed(), 0);
        battle(&mut round, 1900);
        send(
            &mut round,
            2700,
            PageId::ExplorationResult,
            panel(Won),
            ActionTag::SortieContinue,
        );
        assert_eq!((round.sortie.completed(), round.sortie.wins()), (1, 1));
        step(&mut round, 4700, PageId::Formation, team);
        assert_eq!(
            step(&mut round, 4950, PageId::Formation, team),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        assert!(round.sortie.reason().contains("额度已用"));
    }
}

#[test]
fn paid_entry_waits_the_full_transition_after_a_slow_delivery_report() {
    for report in [
        DeliveryReport::Sent,
        DeliveryReport::DeliveryUnknown,
        DeliveryReport::TimedOut,
    ] {
        let mut round = fixture(1);
        let team = panel(SortiePanel::Formation);
        let enter = drive(&mut round, 100, PageId::Formation, team);
        // The driver took 800 ms after the decision at t=600.
        round.control(1400, EngineEvent::Delivery(enter.attempt, report));
        let unread = SortieEvidence {
            level: None,
            entry_cost: None,
            button: None,
            ..team
        };
        for (now, view) in [(2050, unread), (2250, team), (3049, team)] {
            let result = step(&mut round, now, PageId::Formation, view);
            assert!(matches!(result, EngineStep::Wait(_)), "{now}: {result:?}");
        }
        assert_eq!(
            step(&mut round, 3050, PageId::Formation, unread),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        assert!(round.sortie.reason().contains("编队"));
        assert_eq!(
            round.sortie.reason().contains("送达不明"),
            report != DeliveryReport::Sent
        );
        round.control(3100, EngineEvent::Resume);
        assert_eq!(
            step(&mut round, 3150, PageId::Formation, team),
            EngineStep::Wait(sugar_core::WaitReason::Confirming)
        );
        assert_eq!(
            step(&mut round, 3250, PageId::Formation, team),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        assert_eq!(round.sortie.completed(), 0);
        round.control(3500, EngineEvent::Resume);
        battle(&mut round, 3700);
        assert_eq!(round.sortie.completed(), 0);
    }
}

#[test]
fn paid_entry_survives_loss_of_sortie_ocr_but_never_masks_a_payment_prompt() {
    for next in [SortiePanel::Absent, SortiePanel::Payment] {
        let mut round = fixture(1);
        let team = panel(SortiePanel::Formation);
        let enter = drive(&mut round, 100, PageId::Formation, team);
        assert_eq!(enter.action, ActionTag::SortieStart);
        round.control(
            610,
            EngineEvent::Delivery(enter.attempt, DeliveryReport::Sent),
        );
        for now in [1250, 1450, 1650] {
            let result = step(
                &mut round,
                now,
                PageId::Formation,
                SortieEvidence::default(),
            );
            assert!(
                matches!(result, EngineStep::Wait(_)),
                "{now}: {result:?} · {}",
                round.sortie.reason()
            );
        }
        if next == SortiePanel::Payment {
            step(&mut round, 1750, PageId::Confirmation, panel(next));
            assert_eq!(
                step(&mut round, 1950, PageId::Confirmation, panel(next)),
                EngineStep::HoldForUser(PauseReason::BattleTakeover)
            );
            assert!(round.sortie.reason().contains("额外消耗"));
        } else {
            battle(&mut round, 1750);
            step(
                &mut round,
                2600,
                PageId::ExplorationResult,
                panel(SortiePanel::Won),
            );
            assert_eq!(
                step(
                    &mut round,
                    2850,
                    PageId::ExplorationResult,
                    panel(SortiePanel::Won)
                ),
                EngineStep::HoldForUser(PauseReason::SortieComplete)
            );
            assert_eq!(round.sortie.completed(), 1);
        }
    }
}

#[test]
fn changing_difficulty_on_the_team_panel_never_spends_the_entry_allowance() {
    let mut round = fixture(1);
    let team = panel(SortiePanel::Formation);
    let wrong = SortieEvidence {
        level: Some(40),
        level_button: Some([400, 240].into()),
        ..team
    };
    send(
        &mut round,
        100,
        PageId::Formation,
        wrong,
        ActionTag::SortieDifficulty,
    );
    let enter = drive(&mut round, 2500, PageId::Formation, team);
    assert_eq!(enter.action, ActionTag::SortieStart);
}

#[test]
fn entry_budget_is_opt_in_once_per_start_and_only_not_sent_is_retryable() {
    for (allow, price) in [
        (false, Some(10)),
        (true, Some(30)),
        (true, Some(60)),
        (true, None),
    ] {
        let mut round = fixture(1);
        round.config.combat.accept_entry_cost = allow;
        let view = SortieEvidence {
            entry_cost: price,
            ..panel(SortiePanel::Formation)
        };
        for at in [100, 380, 701, 1200, 4810] {
            let decision = step(&mut round, at, PageId::Formation, view);
            assert!(!matches!(decision, EngineStep::Act(_)));
            if matches!(decision, EngineStep::HoldForUser(_)) {
                break;
            }
        }
    }
    for report in [
        DeliveryReport::Sent,
        DeliveryReport::DeliveryUnknown,
        DeliveryReport::TimedOut,
    ] {
        let mut round = fixture(2);
        let team = panel(SortiePanel::Formation);
        let first = drive(&mut round, 100, PageId::Formation, team);
        round.control(
            1300,
            EngineEvent::Delivery(first.attempt, DeliveryReport::NotSent),
        );
        let second = drive(&mut round, 1850, PageId::Formation, team);
        round.control(3100, EngineEvent::Delivery(second.attempt, report));
        // Even a panel change cannot re-authorize a charge.
        send(
            &mut round,
            4100,
            PageId::Confirmation,
            panel(SortiePanel::Resume),
            ActionTag::SortieContinue,
        );
        step(&mut round, 5900, PageId::Formation, team);
        assert_eq!(
            step(&mut round, 6200, PageId::Formation, team),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
    }
}

#[test]
fn observed_carousel_progress_allows_several_steps_without_rearming_the_same_level() {
    let mut round = fixture(1);
    round.config.combat.difficulty = Some(80);
    let at_level = |level| SortieEvidence {
        level: Some(level),
        level_button: (level != 80).then_some([883, 363].into()),
        ..panel(SortiePanel::Lobby)
    };
    for (i, level) in [40, 50, 60, 65, 80].into_iter().enumerate() {
        send(
            &mut round,
            100 + i as u64 * 1_750,
            PageId::Unknown,
            at_level(level),
            if level == 80 {
                ActionTag::SortieOpen
            } else {
                ActionTag::SortieDifficulty
            },
        );
    }
    let mut stuck = fixture(1);
    for start in [100, 2500] {
        send(
            &mut stuck,
            start,
            PageId::Unknown,
            at_level(40),
            ActionTag::SortieDifficulty,
        );
    }
    let unread = SortieEvidence {
        level: None,
        level_button: None,
        ..at_level(40)
    };
    assert!(matches!(
        step(&mut stuck, 3900, PageId::Unknown, unread),
        EngineStep::Wait(_)
    ));
    assert_eq!(
        step(&mut stuck, 5400, PageId::Unknown, at_level(40)),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
}

#[test]
fn handoff_from_confirmed_team_continues_once_without_rearming_the_price() {
    use SortiePanel::*;
    for (allow, price) in [(false, Some(10)), (true, None)] {
        let mut round = fixture(2);
        round.config.combat.accept_entry_cost = allow;
        let team = SortieEvidence {
            entry_cost: price,
            ..panel(Formation)
        };
        step(&mut round, 100, PageId::Formation, team);
        let mut step2 = step(&mut round, 400, PageId::Formation, team);
        if allow {
            assert!(matches!(step2, EngineStep::Wait(_)));
            step2 = step(&mut round, 4_500, PageId::Formation, team);
        }
        assert_eq!(step2, EngineStep::HoldForUser(PauseReason::BattleTakeover));
        assert_eq!(round.sortie.completed(), 0);
        round.control(12_000, EngineEvent::Resume);
        // A payment interruption during handoff still belongs to the player.
        step(&mut round, 12_100, PageId::Confirmation, panel(Payment));
        assert_eq!(
            step(&mut round, 12_400, PageId::Confirmation, panel(Payment)),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        round.control(13_000, EngineEvent::Resume);
        battle(&mut round, 13_100);
        assert_eq!(round.sortie.completed(), 0);
        send(
            &mut round,
            14_000,
            PageId::ExplorationResult,
            panel(Won),
            ActionTag::SortieContinue,
        );
        step(&mut round, 15_500, PageId::ExplorationResult, panel(Won));
        assert_eq!((round.sortie.completed(), round.sortie.wins()), (1, 1));
        step(&mut round, 16_100, PageId::Formation, panel(Formation));
        assert_eq!(
            step(&mut round, 16_500, PageId::Formation, panel(Formation)),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
    }
}

#[test]
fn charge_prompt_or_missing_team_button_cannot_stand_in_for_a_verified_entry() {
    use SortiePanel::*;
    for source in [
        panel(Payment),
        SortieEvidence {
            button: None,
            ..panel(Formation)
        },
        SortieEvidence {
            button: Some([635, 660].into()),
            ..panel(Formation)
        },
    ] {
        let mut round = fixture(1);
        round.config.combat.accept_entry_cost = false;
        step(&mut round, 100, PageId::Unknown, source);
        assert_eq!(
            step(&mut round, 400, PageId::Unknown, source),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        round.control(700, EngineEvent::Resume);
        step(&mut round, 900, PageId::Battle, SortieEvidence::default());
        assert_eq!(
            step(&mut round, 1_200, PageId::Battle, SortieEvidence::default()),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        assert_eq!(round.sortie.completed(), 0);
    }
}

#[test]
fn handoff_cannot_transfer_to_farming_or_a_new_start() {
    use SortiePanel::*;
    for page in [
        PageId::Home,
        PageId::Formation,
        PageId::CodexSlot,
        PageId::SeasonList,
        PageId::Unknown,
    ] {
        let mut round = fixture(1);
        round.config.combat.accept_entry_cost = false;
        step(&mut round, 100, PageId::Formation, panel(Formation));
        assert_eq!(
            step(&mut round, 400, PageId::Formation, panel(Formation)),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
        if page == PageId::Unknown {
            round.restart(500, &round.goals.clone());
        } else {
            round.control(500, EngineEvent::Resume);
            step(&mut round, 650, page, SortieEvidence::default());
            let decision = step(&mut round, 950, page, SortieEvidence::default());
            assert!(!matches!(decision, EngineStep::Act(_)));
            round.control(1_200, EngineEvent::Resume);
        }
        step(&mut round, 1_400, PageId::Battle, SortieEvidence::default());
        assert_eq!(
            step(&mut round, 1_700, PageId::Battle, SortieEvidence::default()),
            EngineStep::HoldForUser(PauseReason::BattleTakeover),
            "{page:?}"
        );
        assert_eq!(round.sortie.completed(), 0);
    }
}

#[test]
fn unknown_entry_never_uses_blind_taps_or_a_restart_to_escape() {
    let mut round = fixture(1);
    for time in [0, 500, 5_200, 10_500, 15_100, 17_999] {
        assert!(matches!(
            step(&mut round, time, PageId::Unknown, SortieEvidence::default()),
            EngineStep::Wait(_)
        ));
    }
    assert_eq!(
        step(
            &mut round,
            18_010,
            PageId::Unknown,
            SortieEvidence::default()
        ),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn alternating_picker_and_lobby_stop_even_if_the_generic_loop_window_expires() {
    let mut round = fixture(1);
    let wrong_level = |kind| SortieEvidence {
        level: Some(40),
        level_button: Some([432, 280].into()),
        ..panel(kind)
    };
    for n in 0..12 {
        let kind = if n % 2 == 0 {
            SortiePanel::Lobby
        } else {
            SortiePanel::Difficulty
        };
        send(
            &mut round,
            100 + n * 8_100,
            PageId::Unknown,
            wrong_level(kind),
            ActionTag::SortieDifficulty,
        );
    }
    let update = wrong_level(SortiePanel::Lobby);
    step(&mut round, 97_300, PageId::Unknown, update);
    assert_eq!(
        step(&mut round, 97_600, PageId::Unknown, update),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(round.sortie.completed(), 0);
}

#[test]
fn target_motion_and_duplicate_capture_cannot_form_stable_evidence() {
    let mut state = SortieState::default();
    let config = SortieConfig {
        enabled: true,
        ..Default::default()
    };
    let mut view = panel(SortiePanel::Lobby);
    let mut ctx = RuleContext {
        frame: FrameSnapshot::known(1, PageId::Sortie),
        visit: PageVisit(1),
        now_ms: 0,
        has_suspended: false,
    };
    for (time, sequence, x) in [(0, 1, 600), (200, 1, 600), (251, 2, 625), (300, 3, 625)] {
        ctx.now_ms = time;
        ctx.frame.sequence = sequence;
        view.button = Some([x, 600].into());
        assert_eq!(state.decide(&ctx, config, &view), Some(RuleDecision::Idle));
    }
    ctx.now_ms = 600;
    ctx.frame.sequence = 4;
    let Some(RuleDecision::Offer(spec)) = state.decide(&ctx, config, &view) else {
        panic!("settled control")
    };
    assert_eq!(spec.input_command(), &InputCommand::Tap([625, 600].into()));
}

#[test]
fn resume_normalizes_network_dialog_subtype3_and_mid_sortie_settlement_delegates() {
    let resume = panel(SortiePanel::Resume);
    let mut dialog = FrameSnapshot::known(1, PageId::NetworkDialog);
    dialog.subtype = Some(3);
    assert_eq!(resume.normalize(dialog).page, PageId::Sortie);
    // Non-Resume panels must still never bypass NetworkDialog subtype=3.
    assert_eq!(
        panel(SortiePanel::Simulation).normalize(dialog).page,
        PageId::NetworkDialog
    );

    // Resuming into ordinary Settlement -> CardOffer promotes Entering -> InProgress
    // and delegates cleanly without triggering a Sortie takeover.
    let mut round = fixture(1);
    send(
        &mut round,
        100,
        PageId::NetworkDialog,
        resume,
        ActionTag::SortieContinue,
    );
    let out = round.on_frame(
        1_700,
        FrameSnapshot::known(2, PageId::Settlement),
        &RoundObservation::default(),
    );
    assert!(
        !matches!(out.engine, EngineStep::HoldForUser(_)),
        "ordinary settlement during sortie must delegate cleanly: {out:?}"
    );
    let out2 = round.on_frame(
        2_000,
        FrameSnapshot::known(3, PageId::CardOffer),
        &RoundObservation::default(),
    );
    assert!(
        !matches!(out2.engine, EngineStep::HoldForUser(_)),
        "card offer after resume settlement must stay in-progress: {out2:?}"
    );
}

#[test]
fn tw_three_page_sortie_ending_advances_summary_and_counts_only_won() {
    use SortiePanel::*;
    // Single-round sortie: Summary (run breakdown) -> Won (ExplorationResult) holds SortieComplete.
    let mut single = fixture(1);
    send(
        &mut single,
        100,
        PageId::Confirmation,
        panel(Resume),
        ActionTag::SortieContinue,
    );
    battle(&mut single, 1_600);
    send(
        &mut single,
        3_000,
        PageId::Unknown,
        SortieEvidence {
            level: None,
            button: Some([1188, 664].into()),
            ..panel(Summary)
        },
        ActionTag::SortieContinue,
    );
    assert_eq!(single.sortie.completed(), 0);
    let won = SortieEvidence {
        level: None,
        button: Some([1183, 661].into()),
        ..panel(Won)
    };
    step(&mut single, 4_700, PageId::ExplorationResult, won);
    assert_eq!(
        step(&mut single, 5_000, PageId::ExplorationResult, won),
        EngineStep::HoldForUser(PauseReason::SortieComplete)
    );
    assert_eq!((single.sortie.completed(), single.sortie.wins()), (1, 1));

    // Multi-round sortie: Summary -> Won -> Summary (rewards screen) advances to Lobby with count == 1.
    let mut multi = fixture(2);
    send(
        &mut multi,
        100,
        PageId::Confirmation,
        panel(Resume),
        ActionTag::SortieContinue,
    );
    battle(&mut multi, 1_600);
    send(
        &mut multi,
        3_000,
        PageId::Unknown,
        SortieEvidence {
            level: None,
            button: Some([1188, 664].into()),
            ..panel(Summary)
        },
        ActionTag::SortieContinue,
    );
    send(
        &mut multi,
        4_700,
        PageId::ExplorationResult,
        won,
        ActionTag::SortieContinue,
    );
    assert_eq!((multi.sortie.completed(), multi.sortie.wins()), (1, 1));
    send(
        &mut multi,
        6_500,
        PageId::ExplorationResult,
        SortieEvidence {
            level: None,
            button: Some([1193, 661].into()),
            ..panel(Summary)
        },
        ActionTag::SortieContinue,
    );
    assert_eq!((multi.sortie.completed(), multi.sortie.wins()), (1, 1));
}

#[test]
fn lv80_variables_advances_to_formation_and_long_resume_preserves_manual_entry() {
    use SortiePanel::*;
    let mut round = fixture(1);
    round.config.combat.accept_entry_cost = false;
    round.config.combat.difficulty = Some(80);

    // Lobby Lv.80 -> Variables -> Formation
    send(
        &mut round,
        100,
        PageId::Unknown,
        SortieEvidence {
            level: Some(80),
            ..panel(Lobby)
        },
        ActionTag::SortieOpen,
    );
    send(
        &mut round,
        1_800,
        PageId::Unknown,
        SortieEvidence {
            level: None,
            button: Some([1196, 658].into()),
            ..panel(Variables)
        },
        ActionTag::SortieOpen,
    );
    let team80 = SortieEvidence {
        level: Some(80),
        button: Some([922, 659].into()),
        entry_cost: Some(10),
        ..panel(Formation)
    };
    step(&mut round, 3_600, PageId::Unknown, team80);
    assert_eq!(
        step(&mut round, 3_900, PageId::Unknown, team80),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(
        round.sortie.reason(),
        "进入出击可能消耗 10 以太，本次未授权，请手动入场后继续"
    );

    // Resuming >10s later while still on Formation must NOT trip the 10s panel stall timeout.
    round.control(1_600_000, EngineEvent::Resume);
    step(&mut round, 1_600_300, PageId::Unknown, team80);
    assert_eq!(
        step(&mut round, 1_600_600, PageId::Unknown, team80),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(
        round.sortie.reason(),
        "进入出击可能消耗 10 以太，本次未授权，请手动入场后继续"
    );

    // After manual launch into Event, Resume carries ManualEntry into InProgress.
    round.control(1_610_000, EngineEvent::Resume);
    step(&mut round, 1_610_300, PageId::Event, SortieEvidence::default());
    let in_event = step(&mut round, 1_610_600, PageId::Event, SortieEvidence::default());
    assert!(!matches!(in_event, EngineStep::HoldForUser(_)), "{in_event:?}");

    // ExtremeConfirm is blocked when Detached, but auto-confirmed after Formation handoff/start.
    let mut detached = fixture(1);
    detached.config.combat.accept_entry_cost = false;
    let extreme = SortieEvidence {
        level: None,
        button: Some([1199, 660].into()),
        ..panel(ExtremeConfirm)
    };
    step(&mut detached, 100, PageId::Unknown, extreme);
    assert_eq!(
        step(&mut detached, 400, PageId::Unknown, extreme),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    // After the player manually confirms ExtremeConfirm and enters Event, resuming
    // transitions cleanly into InProgress instead of rejecting with "未从出击入口进入".
    detached.control(1_000, EngineEvent::Resume);
    step(&mut detached, 1_300, PageId::Event, SortieEvidence::default());
    let after_manual_extreme = step(&mut detached, 1_600, PageId::Event, SortieEvidence::default());
    assert!(
        !matches!(after_manual_extreme, EngineStep::HoldForUser(_)),
        "{after_manual_extreme:?}"
    );

    let mut authorized = fixture(1);
    authorized.config.combat.accept_entry_cost = false;
    authorized.config.combat.difficulty = Some(80);
    step(&mut authorized, 100, PageId::Unknown, team80);
    assert_eq!(
        step(&mut authorized, 400, PageId::Unknown, team80),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    authorized.control(1_000, EngineEvent::Resume);
    send(
        &mut authorized,
        1_200,
        PageId::Unknown,
        extreme,
        ActionTag::SortieContinue,
    );
    step(&mut authorized, 3_000, PageId::Event, SortieEvidence::default());
    let entered = step(&mut authorized, 3_300, PageId::Event, SortieEvidence::default());
    assert!(!matches!(entered, EngineStep::HoldForUser(_)), "{entered:?}");
}
