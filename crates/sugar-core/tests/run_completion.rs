use sugar_core::{
    ActionIntent, ActionTag, DeliveryReport, EngineConfig, EngineEvent, EngineStep, EventQuotas,
    FrameSnapshot, GearSlot, GoalActor, GoalConfig, GoalFact, GoalKind, GoalLedger, GoalReceipt,
    GoalSection, GoalTarget, InputCommand, LogicalPoint, PageId,
    codex_entry::CodexDetails,
    entry::{EntryStop, RoundOutcome, TeamMode},
    opening_neutral::{NeutralMetadata, NeutralRarity},
    round::{Round, RoundConfig, RoundObservation},
    route_events::{EventIdentity, EventOption, OpeningPolicy},
    route_map::FloorProgress,
    rules_common::{CheckpointObservation, ResultOutcome, StorageDisposition},
    season_s4::{DesireKind, DesireTarget},
    seasons::Season,
};

struct Replay {
    round: Round,
    sequence: u64,
}

impl Replay {
    fn new(config: RoundConfig, targets: Vec<GoalTarget>) -> Self {
        Self {
            round: Round::new(
                EngineConfig::default(),
                config,
                GoalLedger::new(GoalConfig {
                    actor: GoalActor::Middle,
                    section: GoalSection::FullFlow,
                    opening_chapter: false,
                    linked_s3: false,
                    targets,
                    quotas: EventQuotas::default(),
                }),
                0,
            ),
            sequence: 0,
        }
    }

    fn observe(
        &mut self,
        page: PageId,
        subtype: Option<u16>,
        view: &RoundObservation,
    ) -> EngineStep {
        self.sequence += 1;
        let now = self.sequence * 600;
        let frame = FrameSnapshot {
            subtype,
            ..FrameSnapshot::known(self.sequence, page)
        };
        self.round.on_frame(now, frame, view).engine
    }

    fn send(
        &mut self,
        page: PageId,
        subtype: Option<u16>,
        view: &RoundObservation,
        tag: ActionTag,
    ) -> ActionIntent {
        for _ in 0..8 {
            match self.observe(page, subtype, view) {
                EngineStep::Act(intent) => {
                    assert_eq!(intent.action, tag, "{page:?}");
                    self.round.control(
                        self.sequence * 600 + 1,
                        EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                    );
                    return intent;
                }
                EngineStep::Wait(_) => continue,
                other => panic!("expected {tag:?} on {page:?}, got {other:?}"),
            }
        }
        panic!("no {tag:?} on {page:?}")
    }

    fn begin(&mut self) {
        let mut view = RoundObservation::default();
        view.entry.mode = Some(TeamMode::Normal);
        view.entry.team_storage = Some(true);
        self.send(PageId::Formation, None, &view, ActionTag::TeamEnter);
        view.route.floor = Some(FloorProgress::BeforeFinalBoss);
        for _ in 0..2 {
            assert!(matches!(
                self.observe(PageId::Battle, None, &view),
                EngineStep::Wait(_)
            ));
        }
        assert!(self.round.common.flow.boss);
    }

    fn finish_boss(&mut self) {
        let mut view = RoundObservation::default();
        view.common.checkpoint = CheckpointObservation::Reached(4);
        self.send(
            PageId::CheckpointNotice,
            None,
            &view,
            ActionTag::CheckpointConfirm,
        );
        view.common.result = ResultOutcome::Normal;
        self.send(
            PageId::ExplorationResult,
            None,
            &view,
            ActionTag::ExplorationResultContinue,
        );
        assert!(self.round.common.flow.cleared && self.round.common.flow.result);
    }

    fn warehouse(&mut self, row: Option<bool>) -> Option<StorageDisposition> {
        let mut view = RoundObservation::default();
        view.common.storage.removable = [row, Some(false), Some(false)];
        self.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
        self.round.common.storage_disposition()
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.observe(PageId::Formation, None, &RoundObservation::default());
        }
    }
}

fn config(requires_storage: bool) -> RoundConfig {
    let mut config = RoundConfig::default();
    config.entry.enabled = true;
    config.entry.track_full_flow = true;
    config.entry.requires_storage = requires_storage;
    config
}

fn card_target() -> GoalTarget {
    GoalTarget::collection(GoalKind::Card, "梦之边境", vec!["梦之边境".into()], 1, true)
}

fn receive_card(replay: &mut Replay) {
    replay
        .round
        .goals
        .receive(GoalReceipt {
            id: "result-card".into(),
            actor: Some(GoalActor::Middle),
            confirmed: true,
            fact: GoalFact::Card("梦之边境".into()),
        })
        .unwrap();
}

#[test]
fn e05_unverified_goals_are_neither_qualified_nor_a_verified_miss() {
    for limit in [0, 1] {
        let mut cfg = config(true);
        cfg.entry.continue_after_goal = false;
        cfg.entry.qualified_saves = limit;
        cfg.common.save_cleared_runs = limit == 1;
        let mut replay = Replay::new(cfg, vec![card_target()]);
        replay.begin();
        receive_card(&mut replay);
        replay.finish_boss();
        replay.round.goals.set_progress_unknown(true);
        assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
        replay.settle();
        let settled = replay.round.entry.settlement().unwrap();
        assert_eq!(settled.outcome, RoundOutcome::Completed);
        assert_eq!(settled.storage, None);
        assert_eq!(replay.round.qualified_saves(), 0);
        assert_eq!(replay.round.entry.stop, None);
        replay.begin();
        assert!(!replay.round.goals.progress_unknown());
        assert!(replay.round.goals.required_pending());
    }
}

#[test]
fn e05_worn_gear_correction_before_warehouse_return_revokes_qualification() {
    let mut cfg = config(true);
    cfg.entry.qualified_saves = 1;
    let slot = GearSlot::Armor;
    let mut replay = Replay::new(
        cfg,
        vec![GoalTarget::collection(
            GoalKind::Gear(slot),
            "金冠",
            vec!["金冠".into()],
            1,
            true,
        )],
    );
    replay.begin();
    let equip = |r: &mut Replay, name: &str| {
        r.round
            .goals
            .receive(GoalReceipt {
                id: name.into(),
                actor: Some(GoalActor::Middle),
                confirmed: true,
                fact: GoalFact::WornEquipment {
                    slot,
                    name: name.into(),
                    quality: None,
                    unknown: false,
                },
            })
            .unwrap();
    };
    equip(&mut replay, "金冠");
    replay.finish_boss();
    assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
    equip(&mut replay, "其他防具");
    assert!(replay.round.goals.required_pending());
    replay.settle();
    assert_eq!(
        replay.round.entry.settlement().unwrap().storage,
        Some(sugar_core::rules_common::StorageResult::Kept)
    );
    assert_eq!(replay.round.qualified_saves(), 0);
    assert_eq!(replay.round.entry.stop, None);
}

fn codex_quota(limit: u16, section: GoalSection) -> RoundConfig {
    use sugar_core::round::SeasonRunCohort;
    let mut cfg = config(true);
    cfg.entry.chapter = sugar_core::entry::Chapter::Zero;
    cfg.entry.qualified_saves = limit;
    cfg.codex.zero_chapter = true;
    cfg.season.season = Season::S3;
    cfg.season_cohorts.push(SeasonRunCohort {
        season: Season::Unspecified,
        section,
        targets: Vec::new(),
        s3_linked: false,
        filter_free_map: false,
        engraving: false,
        mask: false,
        mask_marks: false,
        memory: false,
        collect_masks: false,
        prefer_engraving: false,
        shop_gear_first: false,
        desire: None,
        route_order: Vec::new(),
        route_order_mode: Default::default(),
        route_end: section.checkpoint().map(|_| FloorProgress::First),
        requires_storage: section == GoalSection::FullFlow,
    });
    cfg
}

#[test]
fn f05_entering_a_stored_codex_keeps_verified_details_if_slot_text_fades() {
    use sugar_core::codex_entry::{CodexMap, CodexTarget, StorageClass};
    for target in [
        CodexTarget::Remembered { element: None },
        CodexTarget::Map(1),
    ] {
        let mut cfg = codex_quota(0, GoalSection::FullFlow);
        cfg.codex.target = target;
        cfg.codex.maps = vec![CodexMap {
            name: "蓝罐".into(),
            fixed_element: None,
        }];
        let mut replay = Replay::new(cfg, vec![mask_target()]);
        let mut evidence = RoundObservation::default();
        let actual = CodexDetails {
            map: Some(1),
            element: Some(0),
        };
        for card in &mut evidence.codex.candidates {
            card.storage = StorageClass::Ordinary;
            card.details = actual;
        }
        replay.send(
            PageId::CodexChoice,
            None,
            &evidence,
            ActionTag::CodexRewardSelect,
        );
        evidence.codex.candidates[1].highlighted = Some(true);
        replay.send(PageId::CodexChoice, None, &evidence, ActionTag::CodexStore);
        let mut slot = RoundObservation::default();
        slot.codex.selected_slot = Some(1);
        slot.codex.slot_empty = Some(false);
        slot.codex.slot_enter_ready = Some(true);
        for _ in 0..2 {
            replay.observe(PageId::CodexSlot, None, &slot);
        }
        replay.send(PageId::CodexSlot, None, &slot, ActionTag::CodexEnter);
        for _ in 0..3 {
            replay.observe(PageId::Formation, None, &RoundObservation::default());
        }
        assert_eq!(replay.round.config.entered_codex, Some(actual));
        assert_eq!(replay.round.config.run_season(), Season::Unspecified);
        assert_eq!(replay.round.config.run_map(), Some("蓝罐"));
        assert!(!replay.round.config.routes.season3);
        assert!(replay.round.goals.item(GoalKind::Mask).is_none());
    }
}

fn actual_codex_without_element(replay: &mut Replay) {
    let mut slot = RoundObservation::default();
    slot.codex.selected_slot = Some(1);
    slot.codex.slot_empty = Some(false);
    slot.codex.slot_enter_ready = Some(true);
    slot.codex.slot_details = CodexDetails {
        map: Some(2),
        element: Some(0),
    };
    for _ in 0..10 {
        match replay.observe(PageId::CodexSlot, None, &slot) {
            EngineStep::Act(intent) => {
                assert_eq!(intent.action, ActionTag::CodexEnter);
                replay.round.control(
                    replay.sequence * 600 + 1,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
                return;
            }
            EngineStep::Wait(_) | EngineStep::Collected(_) => {}
            other => panic!("expected entry from verified slot, got {other:?}"),
        }
    }
    panic!("did not enter the existing codex")
}

fn mask_target() -> GoalTarget {
    GoalTarget::collection(
        GoalKind::Mask,
        "弹药持续增伤",
        vec!["弹药持续增伤".into()],
        1,
        true,
    )
}

#[test]
fn actual_codex_quota_requires_a_full_run_and_at_least_one_strict_target() {
    use sugar_core::entry::LimitProblem;
    let optional = GoalTarget::collection(
        GoalKind::Card,
        "梦之边境",
        vec!["梦之边境".into()],
        1,
        false,
    );
    for (quota, section, targets, problem) in [
        (
            1,
            GoalSection::FullFlow,
            vec![mask_target()],
            LimitProblem::NeedsRequiredGoal,
        ),
        (
            1,
            GoalSection::FullFlow,
            vec![mask_target(), optional],
            LimitProblem::NeedsRequiredGoal,
        ),
        (
            1,
            GoalSection::FirstWaypoint,
            vec![mask_target(), card_target()],
            LimitProblem::NeedsFullFlow,
        ),
        (
            0,
            GoalSection::FirstWaypoint,
            vec![mask_target()],
            LimitProblem::NeedsFullFlow,
        ),
    ] {
        let mut cfg = codex_quota(quota, section);
        cfg.entry.complete_rounds = u16::from(quota == 0);
        let mut replay = Replay::new(cfg, targets);
        let initial = replay.round.goals.clone();
        assert_eq!(replay.round.config.entry.limit_problem(&initial), None);
        actual_codex_without_element(&mut replay);
        let mut view = RoundObservation::default();
        view.entry.mode = Some(TeamMode::Normal);
        view.entry.team_storage = Some(true);
        for restart in [false, true] {
            if restart {
                replay.round.restart(replay.sequence * 600 + 1, &initial);
            }
            let step = (0..7)
                .map(|_| replay.observe(PageId::Formation, None, &view))
                .find(|step| !matches!(step, EngineStep::Wait(_)))
                .expect("the player must be told why the current map cannot satisfy this limit");
            assert_eq!(
                step,
                EngineStep::HoldForUser(sugar_core::PauseReason::QualifiedPlanUnavailable)
            );
            assert_eq!(
                replay.round.config.entry.limit_problem(&replay.round.goals),
                Some(problem)
            );
            assert_eq!(replay.round.qualified_saves(), 0);
            assert_eq!(replay.round.entry.stop, None);
        }
    }
}

#[test]
fn actual_codex_quota_allows_valid_shared_goals_and_preserves_unrestricted_priority_saves() {
    for (quota, consecutive) in [(1, 0), (0, 1), (0, 0)] {
        let mut cfg = codex_quota(quota, GoalSection::FullFlow);
        cfg.entry.complete_rounds = consecutive;
        let shared = GoalTarget::collection(
            GoalKind::Card,
            "梦之边境",
            vec!["梦之边境".into()],
            1,
            quota > 0,
        );
        let mut replay = Replay::new(cfg, vec![mask_target(), shared]);
        actual_codex_without_element(&mut replay);
        replay.begin();
        assert_eq!(replay.round.config.run_season(), Season::Unspecified);
        assert!(replay.round.goals.item(GoalKind::Mask).is_none());
        if quota > 0 {
            receive_card(&mut replay);
        }
        replay.finish_boss();
        assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
    }
}

#[test]
fn actual_codex_quota_settles_previous_run_before_switching_goals() {
    for (page, limit, qualified, shared_goal) in [
        (PageId::Formation, 1, true, false),
        (PageId::Formation, 2, true, false),
        (PageId::NightmarePrompt, 1, true, false),
        (PageId::NightmarePrompt, 2, true, false),
        (PageId::NightmarePrompt, 2, true, true),
        (PageId::NightmarePrompt, 1, false, false),
    ] {
        let mut cfg = codex_quota(limit, GoalSection::FullFlow);
        cfg.common.save_cleared_runs = true;
        let mut targets = vec![mask_target()];
        if shared_goal {
            targets.push(card_target());
        }
        let mut replay = Replay::new(cfg, targets);
        replay.begin();
        if qualified {
            assert!(
                replay
                    .round
                    .goals
                    .receive(GoalReceipt {
                        id: "mask-owned".into(),
                        actor: Some(GoalActor::Middle),
                        confirmed: true,
                        fact: GoalFact::Mask("弹药持续增伤".into()),
                    })
                    .unwrap()
            );
        }
        if shared_goal {
            receive_card(&mut replay);
        }
        replay.finish_boss();
        assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
        let mut view = RoundObservation::default();
        for candidate in &mut view.codex.candidates {
            candidate.storage = sugar_core::codex_entry::StorageClass::Ordinary;
        }
        replay.send(
            PageId::CodexReward,
            None,
            &view,
            ActionTag::CodexRewardSelect,
        );
        view.codex.candidates[1].highlighted = Some(true);
        replay.send(PageId::CodexReward, None, &view, ActionTag::CodexFreeClaim);
        actual_codex_without_element(&mut replay);
        let count = u16::from(qualified);
        let mut view = RoundObservation::default();
        view.entry.nightmare_confirm_ready = true;
        let step = (0..6)
            .find_map(|_| {
                let step = replay.observe(page, None, &view);
                (!matches!(step, EngineStep::Wait(_))
                    || replay.round.entry.round_outcome().is_some())
                .then_some(step)
            })
            .expect("the previous round must settle before a decision on the new entry");
        assert_eq!(
            replay.round.qualified_saves(),
            count,
            "{page:?}, limit {limit}"
        );
        assert_eq!(replay.round.config.run_season(), Season::S3);
        assert_eq!(
            replay.round.goals.item(GoalKind::Mask).unwrap().remaining(),
            1 - u32::from(count)
        );
        assert_eq!(
            replay.round.entry.round_outcome(),
            Some(RoundOutcome::Completed)
        );
        let reached = count == limit;
        if reached {
            assert_eq!(
                step,
                EngineStep::HoldForUser(sugar_core::PauseReason::RunComplete)
            );
        } else {
            assert!(matches!(step, EngineStep::Wait(_)));
        }
        // Reprocessing the same capture must not settle it twice or swap the old ledger.
        let frame = FrameSnapshot::known(replay.sequence, page);
        replay
            .round
            .on_frame(replay.sequence * 600 + 1, frame, &view);
        assert_eq!(replay.round.qualified_saves(), count);
        assert_eq!(replay.round.config.run_season(), Season::S3);

        if shared_goal {
            replay.send(page, None, &view, ActionTag::NightmareConfirm);
            replay.begin();
            assert_eq!(replay.round.qualified_saves(), 1);
            assert_eq!(replay.round.config.run_season(), Season::Unspecified);
            assert!(replay.round.goals.item(GoalKind::Mask).is_none());
            assert_eq!(
                replay.round.goals.item(GoalKind::Card).unwrap().remaining(),
                1
            );
            continue;
        }
        let mut unavailable = false;
        for _ in 0..4 {
            let step = replay.observe(page, None, &view);
            assert!(
                !matches!(step, EngineStep::Act(_)),
                "must not enter an unsuitable or unneeded next round"
            );
            unavailable |=
                step == EngineStep::HoldForUser(sugar_core::PauseReason::QualifiedPlanUnavailable);
        }
        assert_eq!(unavailable, !reached);
        assert_eq!(replay.round.qualified_saves(), count);
        assert_eq!(
            replay.round.config.run_season(),
            if reached {
                Season::S3
            } else {
                Season::Unspecified
            }
        );
    }
}

#[test]
fn save_quota_counts_verified_wins_across_losses_and_pauses_until_a_new_start() {
    let mut config = config(true);
    config.entry.qualified_saves = 2;
    config.entry.continue_after_goal = false;
    config.common.save_cleared_runs = true;
    let mut replay = Replay::new(config, vec![card_target()]);
    let initial_goals = replay.round.goals.clone();

    replay.begin();
    receive_card(&mut replay);
    replay.finish_boss();
    assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
    assert_eq!(replay.round.qualified_saves(), 0);
    replay.settle();
    assert_eq!(replay.round.qualified_saves(), 1);
    assert_eq!(replay.round.entry.stop, None);

    // Keeping an unqualified save must never spend a quota slot.
    replay.begin();
    replay.finish_boss();
    assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
    replay.settle();
    assert_eq!(
        replay.round.entry.round_outcome(),
        Some(RoundOutcome::Completed)
    );
    assert_eq!(replay.round.qualified_saves(), 1);

    replay.begin();
    receive_card(&mut replay);
    let mut view = RoundObservation::default();
    view.common.result = ResultOutcome::Failure;
    replay.send(
        PageId::ExplorationResult,
        None,
        &view,
        ActionTag::ExplorationResultContinue,
    );
    replay.settle();
    assert_eq!(
        replay.round.entry.round_outcome(),
        Some(RoundOutcome::Failed)
    );
    assert_eq!(replay.round.qualified_saves(), 1);

    replay.begin();
    receive_card(&mut replay);
    replay.round.common.escape_requested = true;
    replay.send(
        PageId::Escape,
        None,
        &RoundObservation::default(),
        ActionTag::EscapeConfirm,
    );
    replay.settle();
    assert_eq!(
        replay.round.entry.round_outcome(),
        Some(RoundOutcome::Abandoned)
    );
    assert_eq!(replay.round.qualified_saves(), 1);

    replay.begin();
    receive_card(&mut replay);
    let now = replay.sequence * 600;
    replay.round.control(now + 1, EngineEvent::Pause);
    replay.round.control(now + 2, EngineEvent::Resume);
    assert_eq!(replay.round.qualified_saves(), 1);
    replay.finish_boss();
    assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
    for _ in 0..5 {
        let step = replay.observe(PageId::Formation, None, &RoundObservation::default());
        if replay.round.entry.stop.is_some() {
            assert_eq!(
                step,
                EngineStep::HoldForUser(sugar_core::PauseReason::RunComplete)
            );
        } else {
            assert!(matches!(step, EngineStep::Wait(_)));
        }
    }
    assert_eq!(replay.round.entry.stop, Some(EntryStop::QualifiedSaves(2)));
    assert_eq!(replay.round.qualified_saves(), 2);
    assert_eq!(replay.round.entry.consecutive_rounds(), 0);
    replay
        .round
        .restart(replay.sequence * 600 + 1, &initial_goals);
    assert_eq!(replay.round.qualified_saves(), 0);
    assert_eq!(replay.round.entry.stop, None);
    replay.begin();
}

#[test]
fn save_quota_ignores_missing_unreadable_or_unsent_storage() {
    for storage in ["absent", "unreadable", "not_sent"] {
        let mut config = config(true);
        config.entry.qualified_saves = 1;
        let mut replay = Replay::new(config, vec![card_target()]);
        replay.begin();
        receive_card(&mut replay);
        replay.finish_boss();
        if storage == "unreadable" {
            assert_eq!(replay.warehouse(None), Some(StorageDisposition::Unreadable));
        } else if storage == "not_sent" {
            let mut view = RoundObservation::default();
            view.common.storage.removable = [Some(true), Some(false), Some(false)];
            let intent = loop {
                assert!(replay.sequence < 30);
                if let EngineStep::Act(action) = replay.observe(PageId::StorageList, None, &view) {
                    break action;
                }
            };
            assert_eq!(intent.action, ActionTag::StorageContinue);
            replay.round.control(
                replay.sequence * 600 + 1,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::NotSent),
            );
        }
        replay.settle();
        assert_eq!(
            replay.round.entry.round_outcome(),
            Some(RoundOutcome::Unverified),
            "{storage}"
        );
        assert_eq!(replay.round.qualified_saves(), 0, "{storage}");
        assert_eq!(replay.round.entry.stop, None);
    }
}

#[test]
fn zero_chapter_save_quota_requires_the_codex_return_receipt() {
    for claim in [false, true] {
        let mut config = config(true);
        config.entry.chapter = sugar_core::entry::Chapter::Zero;
        config.codex.zero_chapter = true;
        config.entry.qualified_saves = 1;
        let mut replay = Replay::new(config, vec![card_target()]);
        replay.begin();
        receive_card(&mut replay);
        replay.finish_boss();
        replay.warehouse(Some(true));
        if claim {
            let mut view = RoundObservation::default();
            for candidate in &mut view.codex.candidates {
                candidate.storage = sugar_core::codex_entry::StorageClass::Ordinary;
            }
            replay.send(
                PageId::CodexReward,
                None,
                &view,
                ActionTag::CodexRewardSelect,
            );
            for candidate in &mut view.codex.candidates {
                candidate.highlighted = Some(true);
            }
            replay.send(PageId::CodexReward, None, &view, ActionTag::CodexFreeClaim);
        }
        assert_eq!(replay.round.qualified_saves(), 0);
        replay.settle();
        assert_eq!(replay.round.qualified_saves(), u16::from(claim));
        assert_eq!(
            replay.round.entry.stop,
            claim.then_some(EntryStop::QualifiedSaves(1))
        );
    }
}

#[test]
fn save_quota_stops_before_preparing_a_replacement_codex_for_the_next_run() {
    use sugar_core::codex_entry::{CodexSlot, CodexTarget, StorageClass};
    let mut config = config(true);
    config.entry.chapter = sugar_core::entry::Chapter::Zero;
    config.codex.zero_chapter = true;
    config.codex.slot = CodexSlot::Fixed(0);
    config.codex.target = CodexTarget::Map(1);
    config.entry.qualified_saves = 1;
    let mut replay = Replay::new(config, vec![card_target()]);
    replay.begin();
    receive_card(&mut replay);
    replay.finish_boss();
    replay.warehouse(Some(true));
    let mut view = RoundObservation::default();
    for candidate in &mut view.codex.candidates {
        candidate.storage = StorageClass::GodNoStorage;
    }
    replay.send(
        PageId::CodexReward,
        None,
        &view,
        ActionTag::CodexRewardSelect,
    );
    view.codex.candidates[1].highlighted = Some(true);
    replay.send(
        PageId::CodexReward,
        None,
        &view,
        ActionTag::RewardCodexProvisional,
    );
    for _ in 0..5 {
        let step = replay.observe(PageId::Formation, None, &RoundObservation::default());
        if replay.round.entry.stop.is_some() {
            assert_eq!(
                step,
                EngineStep::HoldForUser(sugar_core::PauseReason::RunComplete)
            );
        } else {
            assert!(!matches!(step, EngineStep::Act(_)));
        }
    }
    assert_eq!(replay.round.entry.stop, Some(EntryStop::QualifiedSaves(1)));
}

#[test]
fn save_quota_does_not_reclassify_a_restart_as_a_verified_win() {
    let mut config = config(true);
    config.entry.qualified_saves = 1;
    let mut replay = Replay::new(config, vec![card_target()]);
    replay.begin();
    receive_card(&mut replay);
    replay.finish_boss();
    replay.warehouse(Some(true));
    for _ in 0..2 {
        if let EngineStep::Act(action) =
            replay.observe(PageId::SeasonList, None, &RoundObservation::default())
        {
            replay.round.control(
                replay.sequence * 600 + 1,
                EngineEvent::Delivery(action.attempt, DeliveryReport::Sent),
            );
        }
    }
    assert_eq!(
        replay.round.common.flow.storage_result,
        Some(sugar_core::rules_common::StorageResult::Qualified)
    );
    // A successful host restart archives this round as Restarted in the runner.
    replay.sequence += 310;
    let now = replay.sequence * 600;
    let EngineStep::Recover(recovery) = replay
        .round
        .on_frame(
            now,
            FrameSnapshot::unknown(replay.sequence, None),
            &RoundObservation::default(),
        )
        .engine
    else {
        panic!("expected a host restart after a stalled season list");
    };
    replay.round.control(
        now + 1,
        EngineEvent::RecoveryFinished(recovery.ticket.unwrap(), true),
    );
    replay.settle();
    assert_eq!(replay.round.qualified_saves(), 0);
    assert_eq!(replay.round.entry.stop, None);
}

#[test]
fn save_quota_does_not_override_an_explicit_streak_limit() {
    let mut config = config(true);
    config.entry.complete_rounds = 2;
    config.entry.qualified_saves = 1;
    let mut replay = Replay::new(config, vec![card_target()]);
    for round in 1..=2 {
        replay.begin();
        receive_card(&mut replay);
        replay.finish_boss();
        replay.warehouse(Some(true));
        replay.settle();
        assert_eq!(replay.round.qualified_saves(), round);
        assert_eq!(
            replay.round.entry.stop,
            (round == 2).then_some(EntryStop::Consecutive(2))
        );
    }
}

#[test]
fn a01_unconfirmed_exit_never_deletes_a_qualified_slot_or_loses_its_receipt() {
    let mut replay = Replay::new(config(true), vec![card_target()]);
    replay.begin();
    receive_card(&mut replay);
    replay.finish_boss();
    // A stale request, without a confirmed withdrawal, is not a warehouse outcome.
    replay.round.common.escape_requested = true;
    let mut view = RoundObservation::default();
    view.common.storage.removable = [Some(true), Some(false), Some(false)];
    view.common.storage.delete_points[0] = Some(LogicalPoint::new(100, 200));
    replay.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
    assert_eq!(
        replay.round.common.storage_disposition(),
        Some(StorageDisposition::Keep)
    );
    replay.settle();
    assert_eq!(
        replay.round.entry.round_outcome(),
        Some(RoundOutcome::Completed)
    );
    assert_eq!(replay.round.qualified_saves(), 1);
}

#[test]
fn a01_final_checkpoint_after_failed_escape_preserves_the_normal_clear() {
    for qualified in [true, false] {
        let mut cfg = config(true);
        cfg.common.save_cleared_runs = !qualified;
        let mut replay = Replay::new(cfg, vec![card_target()]);
        replay.begin();
        if qualified {
            receive_card(&mut replay);
        }
        replay.round.common.escape_requested = true;
        replay.send(
            PageId::Escape,
            None,
            &RoundObservation::default(),
            ActionTag::EscapeConfirm,
        );
        // The game did not withdraw and instead finished the final battle.
        replay.finish_boss();
        assert!(!replay.round.common.flow.escape_seen);
        assert!(!replay.round.common.escape_requested);
        assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
        replay.settle();
        assert_eq!(
            replay.round.entry.round_outcome(),
            Some(RoundOutcome::Completed)
        );
        assert_eq!(replay.round.qualified_saves(), u16::from(qualified));
    }
}

#[test]
fn a01_confirmed_withdrawal_still_discards_the_qualified_slot() {
    let mut replay = Replay::new(config(true), vec![card_target()]);
    replay.begin();
    receive_card(&mut replay);
    replay.round.common.escape_requested = true;
    replay.send(
        PageId::Escape,
        None,
        &RoundObservation::default(),
        ActionTag::EscapeConfirm,
    );
    let mut view = RoundObservation::default();
    view.common.result = ResultOutcome::Normal;
    replay.send(
        PageId::ExplorationResult,
        None,
        &view,
        ActionTag::ExplorationResultContinue,
    );
    assert!(replay.round.common.flow.escape_seen);
    view.common.storage.removable = [Some(true), Some(false), Some(false)];
    view.common.storage.delete_points[0] = Some(LogicalPoint::new(100, 200));
    replay.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    replay.settle();
    assert_eq!(
        replay.round.entry.round_outcome(),
        Some(RoundOutcome::Abandoned)
    );
    assert_eq!(replay.round.qualified_saves(), 0);
}

#[test]
fn confirmed_clear_counts_a_verified_warehouse_once() {
    for (qualified, save_unqualified, has_goal, warehouse_row, expected, disposition) in [
        (true, false, true, Some(true), 1, StorageDisposition::Keep),
        (false, true, true, Some(true), 1, StorageDisposition::Keep),
        (
            false,
            false,
            false,
            Some(false),
            1,
            StorageDisposition::Discard,
        ),
        (
            false,
            false,
            true,
            Some(false),
            0,
            StorageDisposition::Discard,
        ),
        (false, false, false, None, 0, StorageDisposition::Unreadable),
    ] {
        let mut config = config(true);
        config.entry.complete_rounds = 1;
        config.common.save_cleared_runs = save_unqualified;
        let targets: Vec<_> = has_goal.then(card_target).into_iter().collect();
        let mut replay = Replay::new(config, targets);
        replay.begin();
        if qualified {
            replay
                .round
                .goals
                .receive(GoalReceipt {
                    id: "result-card".into(),
                    actor: Some(GoalActor::Middle),
                    confirmed: true,
                    fact: GoalFact::Card("梦之边境".into()),
                })
                .unwrap();
        }
        replay.finish_boss();
        assert_eq!(replay.warehouse(warehouse_row), Some(disposition));
        replay.settle();
        assert_eq!(replay.round.entry.consecutive_rounds(), expected);
        // A verified discard still counts as a clear, independently of the streak.
        assert_eq!(
            replay.round.entry.completed_rounds(),
            u64::from(warehouse_row.is_some())
        );
        assert_eq!(
            replay.round.entry.round_outcome(),
            Some(if warehouse_row.is_some() {
                RoundOutcome::Completed
            } else {
                RoundOutcome::Unverified
            })
        );
        assert_eq!(
            replay.round.entry.stop,
            (expected > 0).then_some(EntryStop::Consecutive(expected))
        );
    }
}

#[test]
fn total_rounds_survive_a_failure_without_counting_repeated_formation_frames() {
    let mut replay = Replay::new(config(false), Vec::new());
    replay.begin();
    replay.finish_boss();
    replay.settle();
    assert_eq!(replay.round.entry.completed_rounds(), 1);

    replay.begin();
    let mut view = RoundObservation::default();
    view.common.result = ResultOutcome::Failure;
    replay.send(
        PageId::ExplorationResult,
        None,
        &view,
        ActionTag::ExplorationResultContinue,
    );
    replay.settle();
    assert_eq!(replay.round.entry.consecutive_rounds(), 0);
    assert_eq!(replay.round.entry.completed_rounds(), 1);
    assert_eq!(
        replay.round.entry.round_outcome(),
        Some(RoundOutcome::Failed)
    );

    replay.begin();
    replay.finish_boss();
    replay.settle();
    assert_eq!(replay.round.entry.consecutive_rounds(), 1);
    assert_eq!(replay.round.entry.completed_rounds(), 2);
}

#[test]
fn pure_farming_without_a_warehouse_does_not_stop_until_its_round_limit() {
    let mut config = config(false);
    config.entry.complete_rounds = 2;
    let mut replay = Replay::new(config, Vec::new());
    for round in 1..=2 {
        replay.begin();
        replay.finish_boss();
        replay.settle();
        assert_eq!(replay.round.entry.consecutive_rounds(), round);
        assert_eq!(
            replay.round.entry.stop,
            (round == 2).then_some(EntryStop::Consecutive(2))
        );
    }
}

#[test]
fn a_soft_s4_type_preference_keeps_verified_storage_after_a_normal_clear() {
    for targets in [
        Vec::new(),
        vec![GoalTarget::collection(
            GoalKind::Desire,
            "自恋",
            vec!["自恋".into()],
            1,
            false,
        )],
    ] {
        let mut config = config(true);
        config.season.season = Season::S4;
        config.season.s4.target = DesireTarget::Types(vec![DesireKind::Survival]);
        let mut replay = Replay::new(config, targets);
        replay.begin();
        replay.finish_boss();
        assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
        replay.settle();
        assert!(replay.round.common.flow.storage_confirmed);
        assert_eq!(replay.round.entry.consecutive_rounds(), 1);
        assert_eq!(replay.round.entry.stop, None);
    }
}

#[test]
fn s5_with_only_a_preferred_equipment_goal_keeps_the_cultivation_slot() {
    let mut config = config(true);
    config.season.season = Season::S5;
    assert!(!config.common.save_cleared_runs);
    let target = GoalTarget::collection(
        GoalKind::Gear(GearSlot::Weapon),
        "幻影匕首",
        vec!["幻影匕首".into()],
        1,
        false,
    );
    let mut replay = Replay::new(config, vec![target]);
    replay.begin();
    replay.finish_boss();

    let mut view = RoundObservation::default();
    view.common.storage.cultivation_slot = 1;
    view.common.storage.removable = [Some(false), Some(true), Some(false)];
    view.common.storage.delete_points[1] = Some(LogicalPoint::new(834, 583));
    replay.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
    assert_eq!(
        replay.round.common.storage_disposition(),
        Some(StorageDisposition::Keep)
    );
    replay.settle();
    assert_eq!(replay.round.entry.consecutive_rounds(), 1);
    assert_eq!(replay.round.entry.stop, None);
}

#[test]
fn attaching_to_an_opening_can_choose_the_neutral_pool_without_team_dispatch() {
    for (initial, progressed, element) in [
        (PageId::OpeningDestiny, false, None),
        (PageId::Route, false, None),
        (PageId::Event, false, None),
        (PageId::Event, true, None),
        (PageId::Event, false, Some(0)),
    ] {
        let mut config = config(false);
        config.cards.enabled = true;
        config.routes.event.enabled = true;
        config.routes.event.declare_battle = true;
        config.routes.event.opening_policy = OpeningPolicy::NeutralCard;
        config.neutral_season = Some(3);
        config.entered_codex = Some(CodexDetails {
            element,
            ..Default::default()
        });
        config.neutral.configured.insert(
            "梦之边境".into(),
            NeutralMetadata {
                id: "target".into(),
                rarity: NeutralRarity::Rare,
                tag: "ds03".into(),
            },
        );
        let mut replay = Replay::new(config, vec![card_target()]);
        if progressed {
            replay.round.goals.observe_checkpoint(1.0).unwrap();
        }
        if initial != PageId::Event {
            for _ in 0..2 {
                assert!(matches!(
                    replay.observe(initial, None, &RoundObservation::default()),
                    EngineStep::Wait(_)
                ));
            }
        }
        let mut view = RoundObservation::default();
        view.route.event.messenger = true;
        view.route.event.can_declare_battle = Some(true);
        view.route.event.identity = EventIdentity::Verified;
        view.route.event.stage = Some("uk_sys_s02_01a".into());
        view.route.event.options = [
            "uk_sys_s02_01a_s6",
            "uk_sys_s02_01a_s5",
            "uk_sys_s02_01a_s10",
        ]
        .into_iter()
        .map(|id| EventOption {
            key: id.into(),
            available: Some(true),
            ..Default::default()
        })
        .collect();
        let intent = replay.send(PageId::Event, Some(3), &view, ActionTag::EventChoice);
        let point = if progressed || element == Some(0) {
            (1185, 599)
        } else {
            (640, 575)
        };
        assert_eq!(
            intent.input,
            InputCommand::Tap(LogicalPoint::new(point.0, point.1)),
            "{initial:?}"
        );
    }
}

fn three_slots(cultivation: u8) -> RoundObservation {
    let mut view = RoundObservation::default();
    view.common.storage.cultivation_slot = cultivation;
    view.common.storage.removable = [Some(true); 3];
    view.common.storage.delete_points = [427, 834, 1238].map(|x| Some(LogicalPoint::new(x, 583)));
    view
}

#[test]
fn e06_an_unowned_warehouse_cannot_delete_or_claim_a_save() {
    for origin in [
        "cold",
        "restart",
        "midgame",
        "reopen",
        "restart_after_withdrawal",
    ] {
        let mut run = Replay::new(config(true), vec![card_target()]);
        let initial = run.round.goals.clone();
        if origin == "midgame" {
            run.observe(PageId::Story, None, &RoundObservation::default());
        }
        if !matches!(origin, "cold" | "midgame") {
            run.begin();
            receive_card(&mut run);
            run.finish_boss();
            if origin == "reopen" {
                run.round.prepare_reopen_on_route();
            } else {
                run.round.restart(run.sequence * 600 + 2, &initial);
            }
        }
        if origin == "restart_after_withdrawal" {
            run.round.common.flow.escape_seen = true;
        }
        run.send(
            PageId::StorageList,
            None,
            &three_slots(1),
            ActionTag::StorageContinue,
        );
        assert_ne!(
            run.round.common.storage_disposition(),
            Some(StorageDisposition::Keep)
        );
        run.settle();
        assert_eq!(run.round.qualified_saves(), 0);
        assert_eq!(run.round.entry.consecutive_rounds(), 0);
        assert_eq!(run.round.entry.completed_rounds(), 0);
    }
}

#[test]
fn f041_untreated_collapse_counts_only_the_earned_save_once() {
    for (met, collapsed) in [(true, true), (false, true), (true, false)] {
        let mut cfg = config(true);
        cfg.common.clinic = sugar_core::rules_common::ClinicMode::Gold;
        cfg.common.save_cleared_runs = true;
        let mut run = Replay::new(cfg, vec![card_target()]);
        run.begin();
        if met {
            receive_card(&mut run);
        }
        run.finish_boss();
        let mut view = three_slots(1);
        view.common.storage.removable = [Some(false); 3];
        view.common.storage.cultivation_collapsed = collapsed;
        run.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
        if collapsed {
            run.send(
                PageId::CollapseNotice,
                None,
                &RoundObservation::default(),
                ActionTag::CollapseContinue,
            );
        }
        run.settle();
        run.settle();
        assert_eq!(run.round.qualified_saves(), u16::from(collapsed && met));
        assert_eq!(run.round.entry.consecutive_rounds(), u16::from(collapsed));
    }
}

#[test]
fn f041_collapse_tracks_actual_treatment_through_clinic_and_return() {
    use sugar_core::rules_common::{ClinicMode, StorageResult};
    for (clinic, treated) in [
        (ClinicMode::Disabled, false),
        (ClinicMode::Gold, false),
        (ClinicMode::Gold, true),
    ] {
        let mut cfg = config(true);
        cfg.common.clinic = clinic;
        cfg.common.save_cleared_runs = false;
        let mut run = Replay::new(cfg, vec![card_target()]);
        run.begin();
        run.finish_boss();
        let mut view = three_slots(1);
        view.common.storage.removable = [Some(false); 3];
        view.common.storage.cultivation_collapsed = true;
        run.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
        let tag = if clinic == ClinicMode::Disabled {
            ActionTag::CollapseContinue
        } else {
            ActionTag::CollapseTreat
        };
        run.send(
            PageId::CollapseNotice,
            None,
            &RoundObservation::default(),
            tag,
        );
        // Entering the clinic alone does not prove the player was treated.
        if clinic == ClinicMode::Gold {
            let mut room = RoundObservation::default();
            room.common.clinic.patient_present = Some(treated);
            room.common.clinic.patient_focused = Some(treated);
            if treated {
                run.send(PageId::Waypoint50, None, &room, ActionTag::ClinicOpen);
                run.send(PageId::Clinic, None, &room, ActionTag::ClinicConfirm);
                assert!((0..3).any(|_| matches!(
                    run.observe(PageId::ClinicReport, None, &room),
                    EngineStep::Collected(receipt) if receipt.action == ActionTag::ClinicConfirm
                )));
                run.send(
                    PageId::ClinicReport,
                    None,
                    &room,
                    ActionTag::ClinicReportConfirm,
                );
                for page in [PageId::Story, PageId::Loading] {
                    for _ in 0..3 {
                        run.observe(page, None, &room);
                    }
                    assert_eq!(
                        run.round.common.storage_disposition(),
                        Some(StorageDisposition::Discard)
                    );
                }
                room.common.clinic.patient_present = Some(false);
                run.send(
                    PageId::Waypoint50,
                    None,
                    &room,
                    ActionTag::ClinicExitAfterPayment,
                );
            } else {
                for _ in 0..3 {
                    run.observe(PageId::Waypoint50, None, &room);
                }
            }
            assert_eq!(
                run.round.common.storage_disposition(),
                Some(StorageDisposition::Discard)
            );
        }
        run.settle();
        assert_eq!(
            run.round.entry.settlement().unwrap().storage,
            Some(if treated {
                StorageResult::Discarded
            } else {
                StorageResult::Kept
            })
        );
        assert_eq!(run.round.qualified_saves(), 0);
        assert_eq!(run.round.entry.consecutive_rounds(), 0);
    }
}

#[test]
fn e06_each_owned_slot_is_removed_once_and_only_the_earned_save_counts() {
    for actor in 0..3 {
        for (met, keep_missed) in [(true, false), (false, false), (false, true)] {
            let mut cfg = config(true);
            cfg.common.save_cleared_runs = keep_missed;
            let mut run = Replay::new(cfg, vec![card_target()]);
            run.begin();
            if met {
                receive_card(&mut run);
            }
            run.finish_boss();
            let mut view = three_slots(actor);
            for slot in 0..3 {
                if slot == actor as usize && (met || keep_missed) {
                    continue;
                }
                let action = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
                assert_eq!(
                    action.input,
                    InputCommand::Tap(view.common.storage.delete_points[slot].unwrap())
                );
                view.common.storage.removable[slot] = Some(false);
            }
            run.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
            assert_eq!(run.round.qualified_saves(), 0);
            run.settle();
            run.settle();
            assert_eq!(run.round.qualified_saves(), u16::from(met));
            assert_eq!(
                run.round.entry.consecutive_rounds(),
                u16::from(met || keep_missed)
            );
            assert_eq!(run.round.entry.completed_rounds(), 1);
        }
    }
}

#[test]
fn e06_cancelled_disassembly_rechecks_the_slot_and_notice_does_not_claim_a_save() {
    let mut run = Replay::new(config(true), vec![card_target()]);
    run.begin();
    receive_card(&mut run);
    run.finish_boss();
    let mut view = three_slots(1);
    let first = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    let blank = RoundObservation::default();
    let confirm = run.send(
        PageId::Confirmation,
        Some(0),
        &blank,
        ActionTag::DismissModal,
    );
    assert_eq!(
        confirm.input,
        InputCommand::Tap(LogicalPoint::new(843, 454))
    );
    // The dialog closed, but cancellation left the first item on screen.
    let retry = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    assert_eq!(first.input, retry.input);
    run.send(
        PageId::Confirmation,
        Some(0),
        &blank,
        ActionTag::DismissModal,
    );
    run.send(PageId::Notice, Some(0), &blank, ActionTag::CloseNotice);
    assert_eq!(run.round.qualified_saves(), 0);
    view.common.storage.removable[0] = Some(false);
    let before = run.sequence;
    let last = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    assert_eq!(last.input, InputCommand::Tap(LogicalPoint::new(1238, 583)));
    assert!(run.sequence - before <= 3);
    view.common.storage.removable[2] = Some(false);
    run.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
    run.settle();
    assert_eq!(run.round.qualified_saves(), 1);
    assert_eq!(run.round.entry.consecutive_rounds(), 1);
}

#[test]
fn e06_a_late_delete_button_is_not_skipped_and_a_locked_or_empty_slot_is_not_tapped() {
    let mut run = Replay::new(config(true), vec![card_target()]);
    run.begin();
    receive_card(&mut run);
    run.finish_boss();
    let mut view = three_slots(1);
    view.common.storage.removable = [Some(false), Some(true), None];
    for _ in 0..2 {
        assert!(matches!(
            run.observe(PageId::StorageList, None, &view),
            EngineStep::Wait(_)
        ));
    }
    view.common.storage.removable[2] = Some(true);
    let action = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    assert_eq!(
        action.input,
        InputCommand::Tap(LogicalPoint::new(1238, 583))
    );
    view.common.storage.removable[2] = Some(false);
    run.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
    run.settle();
    assert_eq!(run.round.qualified_saves(), 1);
}

#[test]
fn e06_a_completed_slot_cannot_steal_the_next_slots_retry() {
    let mut run = Replay::new(config(true), vec![card_target()]);
    run.begin();
    receive_card(&mut run);
    run.finish_boss();
    let mut view = three_slots(1);
    let first = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    view.common.storage.removable[0] = Some(false);
    let second = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    assert_ne!(first.input, second.input);
    // A late echo of the original board arrives after the first timeout.
    run.sequence += 5;
    view.common.storage.removable[0] = Some(true);
    let retry = run.send(PageId::StorageList, None, &view, ActionTag::StorageDelete);
    assert_eq!(second.input, retry.input);
    view.common.storage.removable = [Some(false), Some(true), Some(false)];
    run.send(PageId::StorageList, None, &view, ActionTag::StorageContinue);
    run.settle();
    assert_eq!(run.round.qualified_saves(), 1);
}

#[test]
fn zero_late_boss_proof_requires_the_result_and_codex_return() {
    use CheckpointObservation::{Reached, Unrecognized};
    use sugar_core::route_map::{MapEvidence, MapTile, NodePosition, RouteNode};
    for (column, stage, claim, expect) in [
        (4, Reached(4), true, true),
        (4, Unrecognized, true, true),
        (4, Unrecognized, false, false),
        (4, Reached(2), true, false),
        (3, Unrecognized, true, false),
    ] {
        let mut cfg = config(true);
        cfg.entry.chapter = sugar_core::entry::Chapter::Zero;
        cfg.entry.complete_rounds = 1;
        cfg.codex.zero_chapter = true;
        cfg.routes.map.farming = true;
        cfg.routes.map.full_flow = true;
        let mut replay = Replay::new(cfg, vec![card_target()]);
        let mut view = RoundObservation::default();
        view.entry.mode = Some(TeamMode::Normal);
        view.entry.team_storage = Some(true);
        replay.send(PageId::Formation, None, &view, ActionTag::TeamEnter);
        let origin = NodePosition::new(3, column).unwrap();
        let mut map = MapEvidence::default();
        map.set_origin(origin, Some(true));
        map.upper = Some(true);
        for row in 1..=5 {
            let next = NodePosition::new(row, column + 1).unwrap();
            map.graph.set_link(origin, next, Some(row == 3));
            if row == 3 {
                map.graph.set_tile(
                    next,
                    Some(MapTile {
                        kind: RouteNode::Battle,
                        reward: Default::default(),
                    }),
                );
            }
        }
        view.route.map = Some(map);
        replay.send(PageId::Route, None, &view, ActionTag::RouteSelect);
        view = RoundObservation::default();
        for _ in 0..3 {
            replay.observe(PageId::Battle, None, &view);
        }
        assert!(!replay.round.common.flow.boss);
        receive_card(&mut replay);
        view.common.checkpoint = stage;
        replay.send(
            PageId::CheckpointNotice,
            Some(0),
            &view,
            ActionTag::CheckpointConfirm,
        );
        assert!(!replay.round.common.flow.cleared);
        for _ in 0..2 {
            replay.observe(PageId::Loading, None, &view);
        }
        view.common.result = ResultOutcome::Normal;
        replay.send(
            PageId::ExplorationResult,
            None,
            &view,
            ActionTag::ExplorationResultContinue,
        );
        assert_eq!(replay.warehouse(Some(true)), Some(StorageDisposition::Keep));
        if claim {
            for candidate in &mut view.codex.candidates {
                candidate.storage = sugar_core::codex_entry::StorageClass::Ordinary;
            }
            replay.send(
                PageId::CodexReward,
                None,
                &view,
                ActionTag::CodexRewardSelect,
            );
            for candidate in &mut view.codex.candidates {
                candidate.highlighted = Some(true);
            }
            replay.send(PageId::CodexReward, None, &view, ActionTag::CodexFreeClaim);
        }
        replay.settle();
        assert_eq!(
            replay.round.entry.completed_rounds(),
            u64::from(expect),
            "{column} {stage:?} {claim}"
        );
        assert_eq!(
            replay.round.entry.stop,
            expect.then_some(EntryStop::Consecutive(1))
        );
    }
}
