use sugar_core::{
    ActionIntent, ActionTag, DeliveryReport, EngineConfig, EngineEvent, EngineStep, FrameSnapshot,
    GoalActor, GoalConfig, GoalKind, GoalLedger, GoalSection, GoalTarget, InputCommand,
    LogicalPoint, MarkKind, MaskSlot, PageId, PageVisit, RuleContext,
    mask_portrait::MaskPortrait,
    power_handlers::{
        MarkFamily, MaskCounter, MaskMarkReceipt, MaskPortraits, MaskStage, PowerState,
    },
    round::{Round, RoundConfig, RoundObservation, RoundStep},
    route_handlers::{RouteConfig, RouteObservation},
    route_map::RouteReward,
    seasons::{Season, SeasonEvidence},
};

const BODY: &str = "丢牌增伤";
const MARK: &str = "光之庇佑";

fn run(mark: bool) -> Round {
    let mut config = RoundConfig::default();
    config.season.season = Season::S3;
    config.season.farming = true;
    config.season.s3.target_reward_priority = true;
    config.power.actor = Some(GoalActor::Middle);
    config.power.mask_enabled = true;
    config.power.mask_mark_enabled = mark;
    let mut targets = vec![GoalTarget::collection(
        GoalKind::Mask,
        BODY,
        vec![BODY.into()],
        1,
        true,
    )];
    if mark {
        targets.push(
            GoalTarget::strict_marks(MarkKind::Mask, MARK, vec![MARK.into()], vec![]).unwrap(),
        );
    }
    let ledger = GoalLedger::new(GoalConfig {
        actor: GoalActor::Middle,
        linked_s3: true,
        section: GoalSection::FullFlow,
        opening_chapter: false,
        quotas: Default::default(),
        targets,
    });
    Round::new(EngineConfig::default(), config, ledger, 0)
}

fn see(round: &mut Round, now: u64, page: PageId, view: &RoundObservation) -> RoundStep {
    round.on_frame(now, FrameSnapshot::known(now + 1, page), view)
}

fn send(
    round: &mut Round,
    now: u64,
    step: RoundStep,
    tag: ActionTag,
    report: DeliveryReport,
) -> ActionIntent {
    deliver_at(round, now + 55, step, tag, report)
}

fn deliver_at(
    round: &mut Round,
    now: u64,
    step: RoundStep,
    tag: ActionTag,
    report: DeliveryReport,
) -> ActionIntent {
    let EngineStep::Act(intent) = step.engine else {
        panic!("expected {tag:?} at {now}, got {:?}", step.engine)
    };
    assert_eq!(intent.action, tag);
    round.control(now, EngineEvent::Delivery(intent.attempt, report));
    intent
}

fn offer(name: &str) -> RoundObservation {
    let mut offer = RoundObservation::default();
    offer.power.mask.layout = sugar_core::power_handlers::MaskLayout::Three;
    offer.power.mask.body_name = Some(name.into());
    offer.power.mask.refresh_available = Some(true);
    offer.power.mask.refresh_counter = Some(MaskCounter::Count(2));
    offer
}

fn submit(round: &mut Round, report: DeliveryReport) -> ActionIntent {
    let mut view = offer(BODY);
    see(round, 0, PageId::MaskOffer, &view);
    let select = see(round, 200, PageId::MaskOffer, &view);
    let intent = send(
        round,
        200,
        select,
        ActionTag::SelectCard,
        DeliveryReport::Sent,
    );
    assert_eq!(intent.input, InputCommand::Tap(LogicalPoint::new(668, 335)));
    view.power.confirmation_ready = Some(true);
    view.power.selected_center = Some(662);
    let confirm = see(round, 760, PageId::MaskOffer, &view);
    let intent = send(round, 760, confirm, ActionTag::MaskConfirm, report);
    assert!(round.goals.mask().is_none());
    intent
}

fn notice(name: &str) -> RoundObservation {
    let mut view = RoundObservation::default();
    view.power.mask.body_receipt_name = Some(name.into());
    view
}

#[test]
fn two_card_board_uses_only_current_party_evidence_and_checks_it_again_before_confirming() {
    use sugar_core::{RuleDecision, TransactionId};
    let party = std::array::from_fn(|row| {
        MaskPortrait::from_samples(std::array::from_fn(|i| {
            [if i % 3 == row { 235 } else { 25 }; 3]
        }))
        .unwrap()
    });
    let round = run(false);
    let mut full = offer("死亡烙印");
    full.power.mask.portraits = Some(MaskPortraits::Three(party));
    let mut pair = offer(BODY);
    pair.power.mask.layout = sugar_core::power_handlers::MaskLayout::Two;
    pair.power.mask.body_name = None;
    pair.power.mask.two_card_bodies = Some([(477, Some(BODY.into())), (847, Some(BODY.into()))]);
    let decide = |state: &mut PowerState, t, obs: &RoundObservation| {
        let ctx = RuleContext {
            frame: FrameSnapshot::known(t + 1, PageId::MaskOffer),
            visit: PageVisit(1),
            now_ms: t,
            has_suspended: false,
        };
        match state
            .decide(
                &ctx,
                &round.config.power,
                &obs.power,
                &round.goals,
                Some(TransactionId(1)),
            )
            .unwrap()
            .decision()
        {
            RuleDecision::Offer(spec) => Some((spec.tag(), spec.input_command().clone())),
            RuleDecision::Idle => None,
            other => panic!("unexpected decision {other:?}"),
        }
    };
    let skip = Some((
        ActionTag::SkipReward,
        InputCommand::Tap(LogicalPoint::new(975, 669)),
    ));
    let mut mid_run = PowerState::default();
    pair.power.mask.portraits = Some(MaskPortraits::Two([party[0], party[1]]));
    assert_eq!(decide(&mut mid_run, 0, &pair), None);
    assert_eq!(decide(&mut mid_run, 2_499, &pair), None);
    assert_eq!(decide(&mut mid_run, 2_500, &pair), skip);
    assert_eq!(mid_run.mask_reason(2_501), Some("缺少本轮三人头像参照"));
    assert_eq!(mid_run.mask_reason(2_502), None);
    for (owners, x) in [([0, 1], 847), ([1, 2], 477)] {
        let mut state = PowerState::default();
        decide(&mut state, 0, &full);
        let mut candidate = pair.clone();
        candidate.power.mask.portraits = Some(MaskPortraits::Two(owners.map(|i| party[i])));
        assert_eq!(
            decide(&mut state, 2_000, &candidate),
            Some((
                ActionTag::SelectCard,
                InputCommand::Tap(LogicalPoint::new(x, 335))
            ))
        );
        candidate.power.selected_center = Some(x);
        candidate.power.confirmation_ready = Some(true);
        let mut changed = candidate.clone();
        changed.power.mask.portraits = Some(MaskPortraits::Two([party[0], party[2]]));
        assert_eq!(decide(&mut state, 2_650, &changed), None);
        assert_eq!(
            decide(&mut state, 3_000, &candidate).unwrap().0,
            ActionTag::MaskConfirm
        );
    }
    for owners in [Some([0, 2]), Some([1, 1]), Some([2, 1]), None] {
        let mut state = PowerState::default();
        decide(&mut state, 0, &full);
        pair.power.mask.portraits =
            owners.map(|indices| MaskPortraits::Two(indices.map(|i| party[i])));
        let action = decide(&mut state, 2_000, &pair).or_else(|| decide(&mut state, 4_600, &pair));
        assert_eq!(action, skip);
        match owners {
            Some([0, 2]) => assert_eq!(state.mask_reason(2_001), Some("两张面具均不属于目标角色")),
            None => assert_eq!(state.mask_reason(4_601), Some("两张面具的头像未看清")),
            _ => assert_eq!(state.mask_reason(4_601), Some("头像与本轮队伍无法一一对应")),
        }
    }
    let mut state = PowerState::default();
    decide(&mut state, 0, &full);
    state.observe(&RuleContext {
        frame: FrameSnapshot::known(5, PageId::Formation),
        visit: PageVisit(2),
        now_ms: 1_000,
        has_suspended: false,
    });
    pair.power.mask.portraits = Some(MaskPortraits::Two([party[0], party[1]]));
    assert_eq!(decide(&mut state, 2_000, &pair), None);
    assert_eq!(decide(&mut state, 4_600, &pair), skip);
}

fn priorities(round: &mut Round) -> (bool, bool) {
    let mut route = RouteObservation::default();
    let ctx = RuleContext {
        frame: FrameSnapshot::known(1, PageId::Route),
        visit: PageVisit(1),
        now_ms: 0,
        has_suspended: false,
    };
    round.season.configure_route(
        &ctx,
        &round.config.season,
        &SeasonEvidence::default(),
        &round.goals,
        &mut RouteConfig::default(),
        &mut route,
    );
    let s3 = route.map_signals.reward_weights.unwrap().s3.unwrap();
    let score = |mask_body, mask_engraving| {
        s3.bonus(
            RouteReward {
                mask_body,
                mask_engraving,
                ..Default::default()
            },
            1.0,
        ) > 0.0
    };
    (score(true, false), score(false, true))
}

#[test]
fn late_mask_receipt_retires_choice_stops_refresh_and_reweights_the_next_route() {
    let mut round = run(false);
    assert_eq!(priorities(&mut round), (true, false));
    let tx = submit(&mut round, DeliveryReport::Sent)
        .transaction
        .unwrap();
    // Reproduces the observed +312 ms transition and +701 ms notice, unread on first pass.
    let empty = RoundObservation::default();
    round.on_frame(1072, FrameSnapshot::unknown(1073, None), &empty);
    for now in [1461, 1580, 1710] {
        assert!(
            see(&mut round, now, PageId::Notice, &empty)
                .grants
                .is_empty()
        );
    }
    let read = notice(BODY);
    let collected = see(&mut round, 1830, PageId::Notice, &read);
    assert!(matches!(collected.engine, EngineStep::Collected(token) if token.transaction == tx));
    assert_eq!(collected.grants, [Ok(true)]);
    assert_eq!(round.goals.mask(), Some(&BODY.into()));
    assert_eq!(priorities(&mut round), (false, false));
    let close = see(&mut round, 2350, PageId::Notice, &read);
    assert!(close.grants.is_empty());
    send(
        &mut round,
        2350,
        close,
        ActionTag::CloseNotice,
        DeliveryReport::Sent,
    );
    let more = offer("死亡烙印");
    see(&mut round, 2900, PageId::MaskOffer, &more);
    let next = see(&mut round, 3110, PageId::MaskOffer, &more);
    send(
        &mut round,
        3110,
        next,
        ActionTag::SkipReward,
        DeliveryReport::Sent,
    );
    assert_eq!(
        round
            .goals
            .target_receipt_count(GoalKind::Mask, &BODY.into()),
        1
    );
}

#[test]
fn shared_badge_remains_until_mark_is_verified_and_replayed_body_cannot_erase_it() {
    for gap in [false, true] {
        let mut round = run(true);
        assert_eq!(priorities(&mut round), (true, false));
        submit(&mut round, DeliveryReport::DeliveryUnknown);
        let body = notice(BODY);
        see(&mut round, 1461, PageId::Notice, &body);
        assert_eq!(
            see(&mut round, 1620, PageId::Notice, &body).grants,
            [Ok(true)]
        );
        assert_eq!(priorities(&mut round), (true, true));
        let mut offer = RoundObservation::default();
        let mask = &mut offer.power.mask;
        mask.stage = Some(MaskStage::Offer);
        mask.selected_actor = Some(GoalActor::Middle);
        mask.slots = Some([None, None]);
        mask.mark_name = Some(MARK.into());
        mask.mark_family = Some(MarkFamily::Light);
        mask.mark_receipt_supported = [true, true];
        see(&mut round, 2400, PageId::MaskEngraving, &offer);
        let confirm = see(&mut round, 2610, PageId::MaskEngraving, &offer);
        send(
            &mut round,
            2610,
            confirm,
            ActionTag::MaskEngravingConfirm,
            DeliveryReport::Sent,
        );
        let mut mark = RoundObservation::default();
        mark.power.mask.mark_receipts[0] = Some(MaskMarkReceipt {
            known_name: MARK.into(),
            slots: [Some(MarkFamily::Light), None],
        });
        see(&mut round, 3300, PageId::Notice, &mark);
        let blank = RoundObservation::default();
        see(&mut round, 3460, PageId::Notice, &blank);
        assert_eq!(
            see(&mut round, 4300, PageId::Notice, &mark).grants,
            [Ok(true)]
        );
        assert_eq!(priorities(&mut round), (false, false));
        for (now, view) in [
            (4400, &mark),
            (4500, &mark),
            (4600, &mark),
            (4899, &mark),
            (4900, &mark),
            (5100, &body),
        ] {
            if gap && now == 4400 {
                let step = round.on_frame(now, FrameSnapshot::unknown(now + 1, None), &blank);
                assert!(step.grants.is_empty());
                continue;
            }
            let outcome = see(&mut round, now, PageId::Notice, view);
            assert!(outcome.grants.is_empty());
            assert_eq!(
                matches!(outcome.engine,EngineStep::Act(a) if a.action==ActionTag::CloseNotice),
                now == 4900,
                "at {now}"
            );
        }
        assert_eq!(
            round.goals.mask_engraving(MaskSlot::First),
            Some(&MARK.into())
        );
        assert_eq!(
            round
                .goals
                .target_receipt_count(GoalKind::Mask, &BODY.into()),
            1
        );
    }
}

#[test]
fn unrelated_or_unowned_notices_cannot_supply_a_mask_even_after_settlement() {
    for case in [
        "foreign",
        "generic",
        "not-sent",
        "restarted",
        "unread",
        "late",
    ] {
        let mut round = run(false);
        let delivery = if case == "not-sent" {
            DeliveryReport::NotSent
        } else {
            DeliveryReport::Sent
        };
        submit(&mut round, delivery);
        if case == "restarted" {
            let goals = round.goals.clone();
            round.restart(1200, &goals);
        }
        let mut read = match case {
            "foreign" => notice("死亡烙印"),
            "generic" | "unread" => RoundObservation::default(),
            _ => notice(BODY),
        };
        if matches!(case, "foreign" | "generic") {
            read.reward_readback.notice_name = Some(BODY.into());
        }
        let delay = if case == "late" { 11000 } else { 0 };
        for now in [1461, 1620, 1770] {
            assert!(
                see(&mut round, now + delay, PageId::Notice, &read)
                    .grants
                    .is_empty(),
                "{case}"
            );
        }
        for now in [5300, 5500] {
            assert!(
                see(
                    &mut round,
                    now + delay,
                    PageId::Settlement,
                    &RoundObservation::default()
                )
                .grants
                .is_empty(),
                "{case}"
            );
        }
        assert!(round.goals.mask().is_none(), "{case}");
        assert_eq!(priorities(&mut round), (true, false));
    }
}

#[test]
fn equipped_body_on_engraving_board_repairs_a_missing_notice_only_for_its_owner() {
    for case in [
        "verified",
        "other-actor",
        "other-body",
        "replacement",
        "no-actor",
        "covered",
    ] {
        let mut round = run(true);
        let mut view = RoundObservation::default();
        view.power.blocked = case == "covered";
        view.power.mask.stage = Some(if case == "replacement" {
            MaskStage::Replacement
        } else {
            MaskStage::Offer
        });
        view.power.mask.selected_actor = match case {
            "other-actor" => Some(GoalActor::Top),
            "no-actor" => None,
            _ => Some(GoalActor::Middle),
        };
        view.power.mask.slots = Some([None, None]);
        view.power.mask.equipped_body_name = Some(
            if case == "other-body" {
                "死亡烙印"
            } else {
                BODY
            }
            .into(),
        );
        let mut grants = Vec::new();
        for now in [0, 200, 400, 600] {
            grants.extend(see(&mut round, now, PageId::MaskEngraving, &view).grants);
        }
        if case == "verified" {
            assert_eq!(grants, [Ok(true)]);
            assert_eq!(round.goals.mask(), Some(&BODY.into()));
            assert_eq!(priorities(&mut round), (true, true));
        } else {
            assert!(grants.is_empty(), "{case}");
            assert!(round.goals.mask().is_none(), "{case}");
        }
    }
}

#[test]
fn recovered_body_and_delayed_notice_preserve_the_already_credited_mark() {
    use sugar_core::{GoalFact, GoalReceipt};
    let mut round = run(true);
    let receive = |id: &str, fact| GoalReceipt {
        id: id.into(),
        confirmed: true,
        actor: Some(GoalActor::Middle),
        fact,
    };
    assert_eq!(
        round.goals.receive(receive(
            "mark",
            GoalFact::MaskEngraving {
                slot: Some(MaskSlot::First),
                name: MARK.into(),
            }
        )),
        Ok(true)
    );
    assert_eq!(
        round
            .goals
            .receive(receive("body", GoalFact::Mask(BODY.into()))),
        Ok(true)
    );
    assert_eq!(
        round
            .goals
            .receive(receive("delayed", GoalFact::Mask(BODY.into()))),
        Ok(false)
    );
    assert_eq!(
        round.goals.mask_engraving(MaskSlot::First),
        Some(&MARK.into())
    );
    assert_eq!(
        round
            .goals
            .target_receipt_count(GoalKind::Mask, &BODY.into()),
        1
    );
    assert_eq!(priorities(&mut round), (false, false));
}

#[test]
fn retreat_crash_and_uncertain_delivery_do_not_prove_a_mask() {
    for (page, delivery) in [
        (PageId::Escape, DeliveryReport::Sent),
        (PageId::CollapseNotice, DeliveryReport::Sent),
        (PageId::PowerNotice, DeliveryReport::Sent),
        (PageId::Settlement, DeliveryReport::DeliveryUnknown),
        (PageId::Route, DeliveryReport::TimedOut),
    ] {
        let mut round = run(false);
        submit(&mut round, delivery);
        for now in [1300, 1500] {
            let step = see(&mut round, now, page, &RoundObservation::default());
            assert!(step.grants.is_empty(), "{page:?} {delivery:?}");
        }
        assert!(round.goals.mask().is_none());
    }
}

#[test]
fn uncertain_delivery_can_still_be_proven_by_the_named_mask_receipt() {
    let mut round = run(false);
    submit(&mut round, DeliveryReport::DeliveryUnknown);
    assert!(!round.goals.progress_known(GoalKind::Mask));
    see(&mut round, 1300, PageId::Notice, &notice(BODY));
    assert_eq!(
        see(&mut round, 1500, PageId::Notice, &notice(BODY)).grants,
        [Ok(true)]
    );
    assert!(round.goals.progress_known(GoalKind::Mask));
}

#[test]
fn direct_transition_without_a_notice_still_works_once() {
    let mut round = run(false);
    submit(&mut round, DeliveryReport::Sent);
    let empty = RoundObservation::default();
    see(&mut round, 1300, PageId::Settlement, &empty);
    assert_eq!(
        see(&mut round, 1500, PageId::Settlement, &empty).grants,
        [Ok(true)]
    );
    for now in [2000, 2200] {
        assert!(
            see(&mut round, now, PageId::Notice, &notice(BODY))
                .grants
                .is_empty()
        );
    }
    assert_eq!(priorities(&mut round), (false, false));
}

fn engraving_board(owner: GoalActor, body: Option<&str>) -> RoundObservation {
    let mut view = RoundObservation::default();
    view.power.mask.stage = Some(MaskStage::Offer);
    view.power.mask.selected_actor = Some(owner);
    view.power.mask.slots = Some([None, None]);
    view.power.mask.equipped_body_name = body.map(Into::into);
    view
}

#[test]
fn confirmed_mask_change_clears_both_slots_and_can_restore_the_same_target() {
    use sugar_core::{GoalFact, GoalReceipt};
    fn visit(r: &mut Round, t: u64, view: &RoundObservation) {
        for (now, page, obs) in [
            (t, PageId::MaskEngraving, view),
            (t + 250, PageId::MaskEngraving, view),
            (t + 800, PageId::Battle, &RoundObservation::default()),
            (t + 1050, PageId::Battle, &RoundObservation::default()),
        ] {
            let result = see(r, now, page, obs);
            if let EngineStep::Act(intent) = result.engine {
                r.control(
                    now + 1,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
        }
    }
    let mut round = run(true);
    let wearer = GoalActor::Middle;
    let current = engraving_board(wearer, Some(BODY));
    visit(&mut round, 0, &current);
    for (id, slot) in [("one", MaskSlot::First), ("two", MaskSlot::Second)] {
        assert!(
            round
                .goals
                .receive(GoalReceipt {
                    id: id.into(),
                    actor: Some(wearer),
                    confirmed: true,
                    fact: GoalFact::MaskEngraving {
                        slot: Some(slot),
                        name: MARK.into()
                    }
                })
                .unwrap()
        );
    }
    assert_eq!(priorities(&mut round), (false, false));
    let other = engraving_board(wearer, Some("死亡烙印"));
    for (t, view) in [
        (2000, engraving_board(GoalActor::Top, Some("死亡烙印"))),
        (4000, engraving_board(wearer, None)),
    ] {
        visit(&mut round, t, &view);
        assert_eq!(round.goals.mask(), Some(&BODY.into()));
        assert_eq!(priorities(&mut round), (false, false));
    }
    visit(&mut round, 6000, &other);
    assert_eq!(priorities(&mut round), (true, false));
    assert!(round.goals.required_pending());
    for slot in [MaskSlot::First, MaskSlot::Second] {
        assert!(round.goals.mask_engraving(slot).is_none());
    }
    visit(&mut round, 8000, &current);
    assert_eq!(round.goals.mask(), Some(&BODY.into()));
    assert_eq!(priorities(&mut round), (true, true));
    assert_eq!(
        round
            .goals
            .target_receipt_count(GoalKind::Mask, &BODY.into()),
        1
    );
}

#[test]
fn delayed_body_notice_after_an_unread_engraving_board_still_belongs_to_the_original_claim() {
    for report in [DeliveryReport::Sent, DeliveryReport::DeliveryUnknown] {
        let mut round = run(true);
        let tx = submit(&mut round, report).transaction.unwrap();
        let board = engraving_board(GoalActor::Middle, None);
        for now in [1_300, 1_500] {
            let step = see(&mut round, now, PageId::MaskEngraving, &board);
            assert!(step.grants.is_empty());
            assert!(!matches!(step.engine, EngineStep::Act(_)));
        }
        assert_eq!(priorities(&mut round), (true, false));
        let body = notice(BODY);
        see(&mut round, 1_950, PageId::Notice, &body);
        let result = see(&mut round, 2_150, PageId::Notice, &body);
        assert_eq!(result.grants, [Ok(true)], "{report:?} {:?}", result.engine);
        assert!(matches!(result.engine, EngineStep::Collected(token) if token.transaction == tx));
        assert_eq!(priorities(&mut round), (true, true));
        assert!(
            see(&mut round, 2_300, PageId::Notice, &body)
                .grants
                .is_empty()
        );
        assert_eq!(
            round
                .goals
                .target_receipt_count(GoalKind::Mask, &BODY.into()),
            1
        );
    }
}

#[test]
fn overlapping_body_and_engraving_notices_credit_only_their_own_transaction_in_either_order() {
    for body_first in [true, false] {
        let mut round = run(true);
        let body_tx = submit(&mut round, DeliveryReport::Sent)
            .transaction
            .unwrap();
        let mut board = engraving_board(GoalActor::Middle, None);
        board.power.mask.mark_name = Some(MARK.into());
        board.power.mask.mark_family = Some(MarkFamily::Light);
        board.power.mask.mark_receipt_supported = [true; 2];
        see(&mut round, 1_300, PageId::MaskEngraving, &board);
        let step = see(&mut round, 1_500, PageId::MaskEngraving, &board);
        let mark_tx = send(
            &mut round,
            1_500,
            step,
            ActionTag::MaskEngravingConfirm,
            DeliveryReport::Sent,
        )
        .transaction
        .unwrap();
        assert_ne!(body_tx, mark_tx);
        assert!(!round.goals.progress_known(GoalKind::MaskEngraving));
        let mut engraving = RoundObservation::default();
        engraving.power.mask.mark_receipts[0] = Some(MaskMarkReceipt {
            known_name: MARK.into(),
            slots: [Some(MarkFamily::Light), None],
        });
        let body = notice(BODY);
        let mut order = [(&body, body_tx), (&engraving, mark_tx)];
        if !body_first {
            order.reverse();
        }
        see(&mut round, 2_000, PageId::Notice, order[0].0);
        for ((view, tx), now) in order.into_iter().zip([2_200, 2_400]) {
            let step = see(&mut round, now, PageId::Notice, view);
            assert_eq!(
                step.grants,
                [Ok(true)],
                "{body_first} {tx:?} {:?}",
                step.engine
            );
            assert!(
                matches!(step.engine, EngineStep::Collected(receipt) if receipt.transaction == tx)
            );
        }
        assert_eq!(round.goals.mask(), Some(&BODY.into()));
        assert!(round.goals.progress_known(GoalKind::MaskEngraving));
        assert_eq!(
            round.goals.mask_engraving(MaskSlot::First),
            Some(&MARK.into())
        );
        assert_eq!(priorities(&mut round), (false, false));
        assert_eq!(round.engine.active_receipt_count(), 0);
    }
}

#[test]
fn engraving_board_proof_stops_body_weight_and_late_notice_cannot_double_credit() {
    let mut round = run(false);
    submit(&mut round, DeliveryReport::Sent);
    let board = engraving_board(GoalActor::Middle, Some(BODY));
    see(&mut round, 1_300, PageId::MaskEngraving, &board);
    let observed = see(&mut round, 1_500, PageId::MaskEngraving, &board);
    assert_eq!(observed.grants, [Ok(true)]);
    assert_eq!(priorities(&mut round), (false, false));
    send(
        &mut round,
        1_500,
        observed,
        ActionTag::SkipReward,
        DeliveryReport::Sent,
    );
    let body = notice(BODY);
    for now in [2_100, 2_300, 2_500] {
        assert!(
            see(&mut round, now, PageId::Notice, &body)
                .grants
                .is_empty()
        );
    }
    assert_eq!(
        round
            .goals
            .target_receipt_count(GoalKind::Mask, &BODY.into()),
        1
    );
    assert_eq!(priorities(&mut round), (false, false));
}

#[test]
fn delayed_body_notice_cannot_override_another_wearer_or_a_conflicting_equipped_name() {
    for board in [
        engraving_board(GoalActor::Top, None),
        engraving_board(GoalActor::Middle, Some("死亡烙印")),
    ] {
        let mut round = run(true);
        submit(&mut round, DeliveryReport::Sent);
        for now in [1_300, 1_500] {
            assert!(
                see(&mut round, now, PageId::MaskEngraving, &board)
                    .grants
                    .is_empty()
            );
        }
        let body = notice(BODY);
        for now in [1_950, 2_150, 2_300] {
            assert!(
                see(&mut round, now, PageId::Notice, &body)
                    .grants
                    .is_empty()
            );
        }
        assert_eq!(priorities(&mut round), (true, false));
        assert!(round.goals.mask().is_none());
    }
}

#[test]
fn a_mark_on_a_different_body_cannot_reappear_when_the_same_wearer_shows_the_target() {
    for candidate in [MARK, "其他刻印"] {
        let mut round = run(true);
        let mut other = engraving_board(GoalActor::Middle, Some("死亡烙印"));
        other.power.mask.mark_name = Some(candidate.into());
        other.power.mask.mark_family = Some(MarkFamily::Light);
        other.power.mask.mark_receipt_supported = [true; 2];
        other.power.mask.refresh_available = Some(true);
        other.power.mask.refresh_counter = Some(MaskCounter::Count(3));
        see(&mut round, 0, PageId::MaskEngraving, &other);
        let step = see(&mut round, 200, PageId::MaskEngraving, &other);
        send(
            &mut round,
            200,
            step,
            ActionTag::SkipReward,
            DeliveryReport::Sent,
        );
        for now in [900, 1_100] {
            see(
                &mut round,
                now,
                PageId::Battle,
                &RoundObservation::default(),
            );
        }
        let clean_target = engraving_board(GoalActor::Middle, Some(BODY));
        for now in [1_800, 2_000] {
            see(&mut round, now, PageId::MaskEngraving, &clean_target);
        }
        assert_eq!(round.goals.mask(), Some(&BODY.into()));
        assert_eq!(priorities(&mut round), (true, true));
        assert!(round.goals.mask_engraving(MaskSlot::First).is_none());
    }
}

#[test]
fn a_swallowed_mark_confirm_can_retry_once_without_replacing_its_receipt() {
    for retry_report in [DeliveryReport::Sent, DeliveryReport::DeliveryUnknown] {
        let mut r = run(true);
        let mut board = engraving_board(GoalActor::Middle, Some(BODY));
        board.power.mask.mark_name = Some(MARK.into());
        board.power.mask.mark_family = Some(MarkFamily::Light);
        board.power.mask.mark_receipt_supported = [true; 2];
        let page = PageId::MaskEngraving;
        see(&mut r, 0, page, &board);
        let step = see(&mut r, 250, page, &board);
        let original = send(
            &mut r,
            250,
            step,
            ActionTag::MaskEngravingConfirm,
            DeliveryReport::Sent,
        );
        assert!(!matches!(
            see(&mut r, 3000, page, &board).engine,
            EngineStep::Act(_)
        ));
        see(&mut r, 3250, page, &board);
        let step = see(&mut r, 3500, page, &board);
        let retry = send(
            &mut r,
            3500,
            step,
            ActionTag::SimpleRewardConfirm,
            retry_report,
        );
        assert_eq!(retry.input, original.input);
        assert_eq!(retry.transaction, None);
        assert_eq!(r.goals.mask_engraving(MaskSlot::First), None);
        let mut receipt = RoundObservation::default();
        receipt.power.mask.mark_receipts[0] = Some(MaskMarkReceipt {
            known_name: MARK.into(),
            slots: [Some(MarkFamily::Light), None],
        });
        see(&mut r, 3900, PageId::Notice, &receipt);
        let credited = see(&mut r, 4150, PageId::Notice, &receipt);
        assert!(
            matches!(credited.engine, EngineStep::Collected(t) if Some(t.transaction) == original.transaction)
        );
        assert_eq!(credited.grants, [Ok(true)]);
        assert!(
            see(&mut r, 4400, PageId::Notice, &receipt)
                .grants
                .is_empty()
        );
        assert_eq!(r.goals.mask_engraving(MaskSlot::First), Some(&MARK.into()));
    }
}

#[test]
fn a_mark_retry_needs_the_same_candidate_empty_slot_and_wearer() {
    for case in [
        "unknown", "other", "filled", "wearer", "family", "obscured", "frozen",
    ] {
        let mut r = run(true);
        let mut board = engraving_board(GoalActor::Middle, Some(BODY));
        board.power.mask.mark_name = Some(MARK.into());
        board.power.mask.mark_family = Some(MarkFamily::Light);
        board.power.mask.mark_receipt_supported = [true; 2];
        let page = PageId::MaskEngraving;
        see(&mut r, 0, page, &board);
        let step = see(&mut r, 250, page, &board);
        let report = if case == "unknown" {
            DeliveryReport::DeliveryUnknown
        } else {
            DeliveryReport::Sent
        };
        send(&mut r, 250, step, ActionTag::MaskEngravingConfirm, report);
        match case {
            "other" => board.power.mask.mark_name = Some("另一刻印".into()),
            "filled" => board.power.mask.slots = Some([Some(MarkFamily::Light), None]),
            "wearer" => board.power.mask.selected_actor = Some(GoalActor::Top),
            "family" => board.power.mask.mark_family = Some(MarkFamily::Dark),
            "obscured" => board.power.blocked = true,
            _ => {}
        }
        let mut retries = 0;
        for now in (3250..=9750).step_by(250) {
            if let EngineStep::Act(intent) = see(&mut r, now, page, &board).engine {
                if intent.action == ActionTag::SkipReward {
                    break;
                }
                assert_eq!(intent.action, ActionTag::SimpleRewardConfirm, "{case}");
                retries += 1;
                r.control(
                    now + 30,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
        }
        assert_eq!(retries, u32::from(case == "frozen"), "{case}");
        assert_eq!(r.goals.mask_engraving(MaskSlot::First), None);
    }
}

#[test]
fn equipped_mask_proof_reconciles_an_earlier_unattributed_mark_with_the_current_slots() {
    for still_equipped in [true, false] {
        let mut round = run(true);
        let mut unread = engraving_board(GoalActor::Middle, None);
        unread.power.mask.mark_name = Some(MARK.into());
        unread.power.mask.mark_family = Some(MarkFamily::Light);
        unread.power.mask.mark_receipt_supported = [true; 2];
        see(&mut round, 0, PageId::MaskEngraving, &unread);
        let step = see(&mut round, 200, PageId::MaskEngraving, &unread);
        send(
            &mut round,
            200,
            step,
            ActionTag::MaskEngravingConfirm,
            DeliveryReport::Sent,
        );
        let mut receipt = RoundObservation::default();
        receipt.power.mask.mark_receipts[0] = Some(MaskMarkReceipt {
            known_name: MARK.into(),
            slots: [Some(MarkFamily::Light), None],
        });
        see(&mut round, 900, PageId::Notice, &receipt);
        assert_eq!(
            see(&mut round, 1_100, PageId::Notice, &receipt).grants,
            [Ok(true)]
        );
        assert_eq!(
            round.goals.mask_engraving(MaskSlot::First),
            Some(&MARK.into())
        );
        assert_eq!(priorities(&mut round), (true, false));
        for now in [1_800, 2_000] {
            see(
                &mut round,
                now,
                PageId::Battle,
                &RoundObservation::default(),
            );
        }
        let mut target = engraving_board(GoalActor::Middle, Some(BODY));
        target.power.mask.slots = Some([still_equipped.then_some(MarkFamily::Light), None]);
        for now in [2_600, 2_800] {
            see(&mut round, now, PageId::MaskEngraving, &target);
        }
        assert_eq!(round.goals.mask(), Some(&BODY.into()));
        assert_eq!(priorities(&mut round), (!still_equipped, !still_equipped));
        assert_eq!(
            round.goals.mask_engraving(MaskSlot::First).is_some(),
            still_equipped
        );
    }
}

#[test]
fn changed_name_at_the_selected_slot_does_not_submit_or_grant_the_old_target() {
    let mut round = run(false);
    let mut view = offer(BODY);
    see(&mut round, 0, PageId::MaskOffer, &view);
    let select = see(&mut round, 200, PageId::MaskOffer, &view);
    send(
        &mut round,
        200,
        select,
        ActionTag::SelectCard,
        DeliveryReport::Sent,
    );
    view.power.confirmation_ready = Some(true);
    view.power.selected_center = Some(662);
    view.power.mask.body_name = Some("死亡烙印".into());
    let changed = see(&mut round, 760, PageId::MaskOffer, &view);
    assert!(!matches!(changed.engine, EngineStep::Act(_)));
    for now in [1461, 1620, 1990] {
        assert!(
            see(&mut round, now, PageId::Notice, &notice(BODY))
                .grants
                .is_empty()
        );
    }
    assert!(round.goals.mask().is_none());
    assert_eq!(priorities(&mut round), (true, false));
}

// Anonymised 0.2.14 S3 traces. Except refresh count and the second-read delta,
// all columns are milliseconds from the SelectCard action, including delivery.
// No Notice images/text were logged. Only the actions, target, and times are
// observations. The two receipt evidence variants below are controlled inputs.
#[test]
fn replay_twelve_logged_mask_timeout_sequences_with_and_without_named_evidence() {
    let traces: [[u64; 13]; 12] = [
        [
            1, 55, 559, 615, 869, 1370, 0, 4646, 4702, 4807, 5226, 5331, 5387,
        ],
        [
            1, 55, 562, 617, 872, 1261, 0, 4545, 4600, 4809, 5123, 5228, 5283,
        ],
        [
            1, 56, 561, 617, 872, 1385, 189, 4595, 4651, 4755, 5177, 5281, 5337,
        ],
        [
            3, 55, 561, 617, 872, 1386, 195, 4614, 4670, 4774, 5196, 5301, 5356,
        ],
        [
            3, 56, 560, 616, 871, 1272, 190, 4475, 4530, 4741, 5056, 5162, 5218,
        ],
        [
            2, 55, 560, 615, 871, 1287, 191, 4512, 4568, 4674, 5094, 5198, 5254,
        ],
        [
            0, 56, 561, 617, 872, 1270, 188, 4470, 4526, 4632, 5051, 5155, 5210,
        ],
        [
            0, 55, 561, 616, 872, 1271, 183, 4454, 4510, 4616, 5140, 5245, 5300,
        ],
        [
            2, 56, 561, 617, 873, 1269, 189, 4457, 4513, 4619, 5038, 5142, 5198,
        ],
        [
            0, 56, 562, 617, 873, 1193, 193, 4429, 4485, 4590, 5014, 5119, 5174,
        ],
        [
            1, 56, 560, 616, 871, 1263, 181, 4545, 4600, 4811, 5230, 5335, 5391,
        ],
        [
            2, 55, 560, 615, 872, 1261, 185, 4461, 4517, 4622, 5041, 5146, 5201,
        ],
    ];
    for [
        left,
        selected,
        confirm,
        confirmed,
        fade,
        shown,
        reread_delta,
        close,
        closed,
        fade_out,
        settlement,
        resume,
        resumed,
    ] in traces
    {
        for named in [false, true] {
            let mut round = run(false);
            let mut view = offer(BODY);
            view.power.mask.refresh_available = Some(left > 0);
            view.power.mask.refresh_counter = Some(MaskCounter::Count(left as u8));
            // Synthetic warm-up frame before the first logged action.
            see(&mut round, 0, PageId::MaskOffer, &view);
            let at = |offset| 200 + offset;
            let select = see(&mut round, at(0), PageId::MaskOffer, &view);
            let selected = deliver_at(
                &mut round,
                at(selected),
                select,
                ActionTag::SelectCard,
                DeliveryReport::Sent,
            );
            assert_eq!(
                selected.input,
                InputCommand::Tap(LogicalPoint::new(668, 335))
            );
            view.power.selected_center = Some(662);
            view.power.confirmation_ready = Some(true);
            let submit = see(&mut round, at(confirm), PageId::MaskOffer, &view);
            let sent = deliver_at(
                &mut round,
                at(confirmed),
                submit,
                ActionTag::MaskConfirm,
                DeliveryReport::Sent,
            );
            assert_eq!(sent.input, InputCommand::Tap(LogicalPoint::new(1130, 669)));
            let tx = sent.transaction.unwrap();
            let empty = RoundObservation::default();
            let transition = |round: &mut Round, offset| {
                let step = round.on_frame(
                    at(offset),
                    FrameSnapshot::unknown(at(offset) + 1, None),
                    &empty,
                );
                assert!(step.grants.is_empty());
            };
            transition(&mut round, fade);
            let read = if named {
                notice(BODY)
            } else {
                RoundObservation::default()
            };
            let frame = |round: &mut Round, offset, page, evidence: &RoundObservation| {
                let mut snapshot = FrameSnapshot::known(at(offset) + 1, page);
                snapshot.subtype = Some(0);
                round.on_frame(at(offset), snapshot, evidence)
            };
            assert!(
                frame(&mut round, shown, PageId::Notice, &read)
                    .grants
                    .is_empty()
            );
            // The first two traces predate the oldest retained performance file.
            let reread = shown + if reread_delta == 0 { 190 } else { reread_delta };
            let observed = frame(&mut round, reread, PageId::Notice, &read);
            if named {
                assert!(
                    matches!(observed.engine, EngineStep::Collected(token) if token.transaction == tx)
                );
                assert_eq!(observed.grants, [Ok(true)]);
            } else {
                assert!(observed.grants.is_empty());
            }
            assert!(
                frame(&mut round, reread + 120, PageId::Notice, &read)
                    .grants
                    .is_empty()
            );
            let close_step = frame(&mut round, close, PageId::Notice, &read);
            assert!(close_step.grants.is_empty());
            // One trace lands at 2999 ms when wall-clock log timestamps and
            // monotonic frame deltas are rounded independently.
            let close_step = if !named && close - reread == 2999 {
                assert!(matches!(close_step.engine, EngineStep::Wait(_)));
                frame(&mut round, close + 1, PageId::Notice, &read)
            } else {
                close_step
            };
            assert_eq!(
                close_step.notice_reason,
                Some(if named {
                    "关闭通知 · 已读取到账回执"
                } else {
                    "关闭通知 · 回执复核已超时"
                })
            );
            let close_intent = deliver_at(
                &mut round,
                at(closed),
                close_step,
                ActionTag::CloseNotice,
                DeliveryReport::Sent,
            );
            assert_eq!(
                close_intent.input,
                InputCommand::Tap(LogicalPoint::new(695, 674))
            );
            transition(&mut round, fade_out);
            assert!(
                frame(&mut round, settlement, PageId::Settlement, &empty)
                    .grants
                    .is_empty()
            );
            let step = frame(&mut round, resume, PageId::Settlement, &empty);
            assert!(step.grants.is_empty());
            // 0.2.14 used to tap as soon as the second frame landed. The new
            // settlement animation guard waits 450 ms from that confirmed frame.
            assert!(matches!(step.engine, EngineStep::Wait(_)));
            let settled = frame(&mut round, resume + 450, PageId::Settlement, &empty);
            assert!(settled.grants.is_empty());
            let go = deliver_at(
                &mut round,
                at(resumed + 450),
                settled,
                ActionTag::SettlementContinue,
                DeliveryReport::Sent,
            );
            assert_eq!(go.input, InputCommand::Tap(LogicalPoint::new(1140, 659)));
            assert_eq!(
                round
                    .goals
                    .target_receipt_count(GoalKind::Mask, &BODY.into()),
                if named { 1 } else { 0 }
            );
            assert_eq!(priorities(&mut round), (!named, false));
        }
    }
}
