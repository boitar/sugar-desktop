use sugar_core::{
    ActionTag, EngineConfig, EngineStep, EventQuotas, FrameSnapshot, GearSlot, GoalActor,
    GoalConfig, GoalKind, GoalLedger, GoalSection, GoalTarget, PageId,
    codex_entry::CodexDetails,
    entry::Chapter,
    octopus::OctopusConfig,
    reward_equipment::{GearEvidence, GearIdentity},
    round::{Round, RoundConfig, RoundObservation},
    route_map::{FloorProgress, MapEvidence, NodePosition, RouteNode, SafetyArrival},
    rules_common::CheckpointObservation,
    seasons::Season,
    settings::OctopusExit,
};

fn with_target(chapter: Chapter, season: Season, exit: OctopusExit) -> Round {
    let mut config = RoundConfig::default();
    config.entry.chapter = chapter;
    config.season.season = season;
    config.season.farming = true;
    config.routes.map.farming = true;
    config.routes.safety.enabled = true;
    config.routes.shop.enabled = true;
    config.equipment.enabled = true;
    config.equipment.octopus_retry = true;
    config.octopus = OctopusConfig {
        retry_missed_target: true,
        retry_missing_first_floor: false,
        pause_on_target: false,
        exit,
    };
    let goals = GoalLedger::new(GoalConfig {
        actor: GoalActor::Top,
        section: GoalSection::FullFlow,
        opening_chapter: false,
        linked_s3: false,
        quotas: EventQuotas::default(),
        targets: vec![GoalTarget::collection(
            GoalKind::Gear(GearSlot::Accessory),
            "灾难之像",
            vec!["灾难之像".into()],
            1,
            true,
        )],
    });
    Round::new(EngineConfig::default(), config, goals, 0)
}

fn settle(
    round: &mut Round,
    at: u64,
    seq: u64,
    page: PageId,
    view: &RoundObservation,
) -> EngineStep {
    round.on_frame(at, FrameSnapshot::known(seq, page), view);
    round
        .on_frame(at + 200, FrameSnapshot::known(seq + 1, page), view)
        .engine
}

fn known_gear(name: &str) -> GearEvidence {
    GearEvidence {
        identity: GearIdentity::Known,
        name: Some(name.into()),
        slot: Some(GearSlot::Accessory),
        ..Default::default()
    }
}

#[test]
fn s5_and_zero_track_a_partial_octopus_offer_and_respect_exit_mode() {
    for (chapter, mode, direct) in [
        (Chapter::Season, OctopusExit::ByChapter, true),
        (Chapter::Season, OctopusExit::Safe, false),
        (Chapter::Zero, OctopusExit::Direct, true),
        (Chapter::Zero, OctopusExit::ByChapter, false),
        (Chapter::Zero, OctopusExit::Safe, false),
    ] {
        let mut round = with_target(chapter, Season::S5, mode);
        let mut offer = RoundObservation::default();
        offer.equipment.offer[1] = known_gear("乱世之触");
        settle(&mut round, 100, 1, PageId::EquipmentOffer, &offer);
        assert!(
            round.rewards.equipment.octopus_retry_pending(),
            "{chapter:?} {mode:?}"
        );

        let mut view = RoundObservation::default();
        let route = settle(&mut round, 1450, 3, PageId::Route, &view);
        if direct {
            assert!(
                matches!(route, EngineStep::Act(input) if input.action == ActionTag::EscapeMenu)
            );
        } else {
            assert!(matches!(route, EngineStep::Wait(_)));
            view.common.checkpoint = CheckpointObservation::Reached(1);
            let safe = settle(&mut round, 2500, 5, PageId::CheckpointNotice, &view);
            assert!(
                matches!(safe, EngineStep::Act(input) if input.action == ActionTag::EscapeMenu)
            );
        }
    }
}

#[test]
fn a_target_read_on_the_other_slot_clears_the_partial_miss() {
    let mut round = with_target(Chapter::Season, Season::S4, OctopusExit::Direct);
    let mut view = RoundObservation::default();
    view.equipment.offer[1] = known_gear("乱世之触");
    settle(&mut round, 100, 1, PageId::EquipmentOffer, &view);
    assert!(round.rewards.equipment.octopus_retry_pending());
    view.equipment.offer[0] = known_gear("灾难之像");
    round.on_frame(950, FrameSnapshot::known(3, PageId::EquipmentOffer), &view);
    assert!(!round.rewards.equipment.octopus_retry_pending());
}

#[test]
fn zero_safe_exit_uses_boss_shop_return_or_new_floor_origin_without_checkpoint() {
    for boss_shop in [true, false] {
        let mut round = with_target(Chapter::Zero, Season::S4, OctopusExit::ByChapter);
        round.entry.begin_new_run(1);
        round.config.octopus.retry_missing_first_floor = true;
        let mut view = RoundObservation::default();
        let page = if boss_shop {
            round.routes.map.progress = Some(FloorProgress::First);
            round.routes.map.next_safety = Some(SafetyArrival {
                kind: RouteNode::Shop,
                source_visit: round.engine.visit(),
                source_sequence: 1,
                arrival: None,
                before_boss: true,
                first_boss: true,
                first_floor_end: false,
            });
            settle(&mut round, 100, 1, PageId::Shop, &view);
            PageId::Safety
        } else {
            round.routes.map.progress = Some(FloorProgress::BeforeFirstBoss);
            let mut map = MapEvidence::default();
            map.set_origin(NodePosition::new(3, 1).unwrap(), Some(true));
            view.route.map = Some(map);
            PageId::Route
        };
        let exit = settle(&mut round, 1150, 3, page, &view);
        assert!(
            matches!(&exit, EngineStep::Act(input) if input.action == ActionTag::EscapeMenu),
            "{exit:?}"
        );
    }
}

#[test]
fn unread_codex_element_uses_presets_and_explicit_zero_does_not() {
    let mut round = with_target(Chapter::Zero, Season::S5, OctopusExit::ByChapter);
    round.config.neutral_season = Some(5);
    round.config.entered_codex = Some(CodexDetails::default());
    assert_eq!(round.config.run_season(), Season::S5);
    assert_eq!(round.config.run_element(), Some(5));
    round.config.entered_codex.as_mut().unwrap().element = Some(0);
    assert_eq!(round.config.run_season(), Season::Unspecified);
    assert_eq!(round.config.run_element(), Some(0));
}
