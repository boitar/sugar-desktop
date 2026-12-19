//! No ledger injection: select the item and actor, then drive the actual paid transaction.
use sugar_core::{
    ActionIntent, ActionTag, DeliveryReport, EngineConfig, EngineEvent, EngineStep, FrameSnapshot,
    GearQuality, GearSlot, GoalActor, GoalConfig, GoalFact, GoalKind, GoalLedger, GoalSection,
    GoalTarget, InputCommand, LogicalPoint, MarkKind, PageId,
    reward_equipment::{EngravingRead, GearEvidence, GearIdentity},
    reward_flow::ShopWear,
    round::{Round, RoundConfig, RoundObservation, RoundStep},
    route_shop::{Match, ShelfCategory, ShelfMargin, ShopItem},
    season_s3::{S3Gate, S3RouteStyle},
    seasons::Season,
};

const NAME: &str = "黑曜石剑";
const MARK: &str = "双弃抽安息";
const SLOT: GearSlot = GearSlot::Weapon;

struct Replay {
    round: Round,
    seq: u64,
}

impl Replay {
    fn frame(&mut self, page: PageId, obs: &RoundObservation) -> RoundStep {
        self.seq += 1;
        let mut frame = FrameSnapshot::known(self.seq, page);
        if page == PageId::EquipmentRecipient {
            frame.subtype = Some(1);
        }
        self.round.on_frame(self.seq * 300, frame, obs)
    }

    fn send(
        &mut self,
        page: PageId,
        obs: &RoundObservation,
        tag: ActionTag,
        report: DeliveryReport,
    ) -> ActionIntent {
        for _ in 0..12 {
            if let EngineStep::Act(action) = self.frame(page, obs).engine {
                assert_eq!(action.action, tag);
                self.round.control(
                    self.seq * 300 + 1,
                    EngineEvent::Delivery(action.attempt, report),
                );
                return action;
            }
        }
        panic!("missing {tag:?} on {page:?}");
    }

    fn buy(body: bool, report: DeliveryReport) -> (Self, ActionIntent) {
        let (mut r, detail) = Self::selected(body);
        let buy = r.send(
            PageId::EquipmentRecipient,
            &detail,
            ActionTag::PaidRewardConfirm,
            report,
        );
        assert_eq!(r.count(), 0);
        (r, buy)
    }

    fn selected(body: bool) -> (Self, RoundObservation) {
        let mut cfg = RoundConfig::default();
        cfg.season.season = Season::S3;
        cfg.season.farming = true;
        cfg.season.s3.route_style = S3RouteStyle::Fixed;
        cfg.season.s3.first_floor_gate = S3Gate::Minimum(1);
        cfg.routes.shop.enabled = true;
        cfg.routes.safety.enabled = true;
        cfg.recipient.enabled = true;
        cfg.equipment.enabled = true;
        cfg.equipment.engraving_enabled = true;
        cfg.equipment.s3_linked = true;
        let mut targets = vec![
            GoalTarget::strict_marks(
                MarkKind::Equipment,
                "装备刻印",
                vec![MARK.into(), "迅捷增伤".into()],
                vec![],
            )
            .unwrap(),
        ];
        if body {
            targets.push(GoalTarget::collection(
                GoalKind::Gear(SLOT),
                NAME,
                vec![NAME.into()],
                1,
                true,
            ));
        }
        let ledger = GoalLedger::new(GoalConfig {
            actor: GoalActor::Top,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: true,
            targets,
            quotas: Default::default(),
        });
        let mut r = Self {
            round: Round::new(EngineConfig::default(), cfg, ledger, 0),
            seq: 0,
        };
        let mut shelf = RoundObservation::default();
        shelf.season.s3.floor1_end_shop = true;
        shelf.route.shop.items = [ShopItem {
            category: Some(ShelfCategory::Other),
            margin: Some(ShelfMargin::Available),
            ..Default::default()
        }; 5];
        shelf.route.shop.items[3].category = Some(ShelfCategory::Gear);
        shelf.route.shop.items[3].engraving = Some(Match::Yes);
        shelf.shop_item_names[3] = Some(NAME.into());
        r.send(
            PageId::Shop,
            &shelf,
            ActionTag::ShopOpen,
            DeliveryReport::Sent,
        );
        let mut detail = RoundObservation::default();
        detail.equipment.recipient = GearEvidence {
            name: Some(NAME.into()),
            identity: GearIdentity::Known,
            slot: Some(SLOT),
            quality: Some(GearQuality::Rare),
            mark: EngravingRead::Known(MARK.into()),
        };
        r.send(
            PageId::EquipmentRecipient,
            &detail,
            ActionTag::SelectCard,
            DeliveryReport::Sent,
        );
        detail.recipient.selected = [Some(true), Some(false), Some(false)];
        detail.recipient.paid_ready = Some(true);
        detail.recipient.shop_preview = true;
        (r, detail)
    }

    fn count(&self) -> u32 {
        self.round
            .goals
            .target_receipt_count(GoalKind::Engraving, &MARK.into())
    }

    fn return_to_safety(&mut self) {
        let obs = RoundObservation::default();
        for page in [PageId::Shop, PageId::Safety] {
            for _ in 0..2 {
                self.frame(page, &obs);
            }
        }
        for _ in 0..9 {
            let step = self.frame(PageId::Safety, &obs);
            if let EngineStep::Act(a) = step.engine {
                assert_ne!(a.action, ActionTag::EscapeMenu);
                break;
            }
        }
        assert!(!self.round.season.s3.abort_ready());
    }
}

fn named_notice() -> RoundObservation {
    let mut notice = RoundObservation::default();
    notice.recipient.readback.purchase_gear = Some((SLOT, NAME.into()));
    notice
}

fn direct_wear(mark: Option<&str>) -> RoundObservation {
    let mut post = RoundObservation::default();
    post.recipient.readback.shop_wear = Some(ShopWear {
        actor: GoalActor::Top,
        slot: SLOT,
        name: NAME.into(),
        mark: mark.map(Into::into),
    });
    post
}

#[test]
fn shop_confirmation_keeps_only_the_original_checkout_eligible_for_direct_wear() {
    for mark in [Some(MARK), None, Some("其他刻印")] {
        let (mut r, buy) = Replay::buy(true, DeliveryReport::Sent);
        let blank = RoundObservation::default();
        let confirm = r.send(
            PageId::Confirmation,
            &blank,
            ActionTag::DismissModal,
            DeliveryReport::Sent,
        );
        assert_eq!(
            confirm.input,
            InputCommand::Tap(LogicalPoint::new(843, 454))
        );
        let post = direct_wear(mark);
        for _ in 0..2 {
            r.frame(PageId::EquipmentRecipient, &post);
        }
        assert_eq!(r.round.engine.visit(), buy.visit);
        assert!(r.round.goals.worn_gear(SLOT).is_none());
        r.frame(PageId::Shop, &blank);
        let step = r.frame(PageId::Shop, &blank);
        assert!(
            matches!(step.engine, EngineStep::Collected(token) if Some(token.transaction) == buy.transaction)
        );
        for _ in 0..2 {
            r.frame(PageId::Notice, &named_notice());
        }
        assert_eq!(r.round.goals.worn_gear(SLOT).unwrap().name.as_str(), NAME);
        assert_eq!(
            r.round
                .goals
                .target_receipt_count(GoalKind::Gear(SLOT), &NAME.into()),
            1
        );
        assert_eq!(r.count(), u32::from(mark == Some(MARK)));
    }
}

#[test]
fn unconfirmed_or_cancelled_checkout_cannot_recover_wear_from_the_dialog() {
    for (report, cancel, refuse) in [
        (DeliveryReport::NotSent, false, false),
        (DeliveryReport::DeliveryUnknown, false, false),
        (DeliveryReport::Sent, true, false),
        (DeliveryReport::Sent, false, true),
    ] {
        let (mut r, buy) = Replay::buy(true, DeliveryReport::Sent);
        let mut dialog = RoundObservation::default();
        if refuse {
            dialog.common.modal.ocr_meaning =
                Some(sugar_core::modal::ModalMeaning::FreeEquipmentRefine);
        }
        let tap = r.send(
            PageId::Confirmation,
            &dialog,
            ActionTag::DismissModal,
            report,
        );
        assert_eq!(
            tap.input,
            InputCommand::Tap(LogicalPoint::new(if refuse { 435 } else { 843 }, 454))
        );
        if cancel {
            r.round.control(
                r.seq * 300 + 2,
                EngineEvent::VerifiedCancel(buy.transaction.unwrap()),
            );
        }
        for _ in 0..2 {
            r.frame(PageId::EquipmentRecipient, &direct_wear(Some(MARK)));
        }
        for _ in 0..2 {
            r.frame(PageId::Shop, &RoundObservation::default());
        }
        assert!(r.round.goals.worn_gear(SLOT).is_none());
        assert_eq!(r.count(), 0);
    }
}

#[test]
fn reopening_the_same_item_after_returning_to_the_shelf_cannot_credit_an_old_purchase() {
    let (mut r, buy) = Replay::buy(true, DeliveryReport::Sent);
    let blank = RoundObservation::default();
    r.send(
        PageId::Confirmation,
        &blank,
        ActionTag::DismissModal,
        DeliveryReport::Sent,
    );
    for _ in 0..2 {
        r.frame(PageId::Shop, &blank);
    }
    // The original transaction can still receive a named banner.
    assert_eq!(r.round.engine.active_receipt_count(), 1);
    let post = direct_wear(Some(MARK));
    for _ in 0..2 {
        r.frame(PageId::EquipmentRecipient, &post);
    }
    assert_ne!(r.round.engine.visit(), buy.visit);
    for _ in 0..2 {
        r.frame(PageId::Shop, &blank);
    }
    assert!(r.round.goals.worn_gear(SLOT).is_none());
    assert_eq!(r.count(), 0);
}

#[test]
fn later_refresh_confirmation_and_credit_change_belong_only_to_the_refresh() {
    use sugar_core::{modal::ModalMeaning, route_shop::RefreshPrice};
    let (mut r, buy) = Replay::buy(true, DeliveryReport::Sent);
    r.send(
        PageId::Confirmation,
        &RoundObservation::default(),
        ActionTag::DismissModal,
        DeliveryReport::Sent,
    );
    let mut shop = RoundObservation::default();
    shop.route.shop.items = [ShopItem {
        category: Some(ShelfCategory::Other),
        ..ShopItem::default()
    }; 5];
    shop.route.shop.credits = Some(500);
    shop.route.shop.refresh_price = Some(RefreshPrice::Paid);
    shop.route.shop.refresh_available = Some(true);
    r.send(
        PageId::Shop,
        &shop,
        ActionTag::ShopRefresh,
        DeliveryReport::Sent,
    );
    let mut prompt = RoundObservation::default();
    prompt.common.modal.ocr_meaning = Some(ModalMeaning::PaidShopRefresh);
    let refresh = r.send(
        PageId::Confirmation,
        &prompt,
        ActionTag::ShopRefreshConfirm,
        DeliveryReport::Sent,
    );
    assert_ne!(refresh.transaction, buy.transaction);
    shop.route.shop.credits = Some(470);
    let mut collected = Vec::new();
    for _ in 0..5 {
        if let EngineStep::Collected(token) = r.frame(PageId::Shop, &shop).engine {
            collected.push(token.transaction);
        }
    }
    assert_eq!(collected, [refresh.transaction.unwrap()]);
    assert!(r.round.goals.worn_gear(SLOT).is_none());
    assert_eq!(r.count(), 0);
}

#[test]
fn e05_unresolved_paid_mark_does_not_authorize_deleting_the_cultivation_save() {
    for body in [false, true] {
        let (mut r, _) = Replay::buy(body, DeliveryReport::Sent);
        r.return_to_safety();
        assert!(r.round.goals.progress_unknown());
        r.round.entry.begin_new_run(1);
        r.round.common.flow.result = true;
        r.round.common.flow.boss = true;
        r.round.common.flow.cleared = true;
        let mut storage = RoundObservation::default();
        storage.common.storage.removable = [Some(true), Some(false), Some(false)];
        storage.common.storage.delete_points[0] = Some(sugar_core::LogicalPoint::new(100, 200));
        r.send(
            PageId::StorageList,
            &storage,
            ActionTag::StorageContinue,
            DeliveryReport::Sent,
        );
        for _ in 0..3 {
            r.frame(PageId::Formation, &RoundObservation::default());
        }
        assert!(r.round.common.flow.storage_completed);
        assert_eq!(r.round.common.flow.storage_result, None);
        assert_eq!(r.round.qualified_saves(), 0);
    }
}

#[test]
fn notice_while_reviewing_safety_can_still_resolve_the_original_purchase() {
    for late in [false, true] {
        let (mut r, _) = Replay::buy(false, DeliveryReport::Sent);
        let blank = RoundObservation::default();
        for page in [PageId::Shop, PageId::Shop, PageId::Safety, PageId::Safety] {
            assert!(matches!(r.frame(page, &blank).engine, EngineStep::Wait(_)));
        }
        if late {
            r.seq += 7;
        }
        for _ in 0..2 {
            r.frame(PageId::Notice, &named_notice());
        }
        assert_eq!(r.count(), u32::from(!late));
        assert_eq!(r.round.goals.progress_unknown(), late);
    }
}

#[test]
fn changed_shop_detail_declines_before_payment_even_for_another_wanted_mark() {
    for change in 0..5 {
        let (mut r, mut detail) = Replay::selected(change == 0);
        let gear = &mut detail.equipment.recipient;
        match change {
            0 => gear.name = Some("幻影匕首".into()),
            1 => gear.slot = Some(GearSlot::Armor),
            2 => gear.mark = EngravingRead::Known("迅捷增伤".into()),
            3 => gear.mark = EngravingRead::Blank,
            _ => detail.recipient.selected[1] = Some(true),
        }
        let decline = r.send(
            PageId::EquipmentRecipient,
            &detail,
            ActionTag::SkipReward,
            DeliveryReport::Sent,
        );
        assert!(decline.transaction.is_none());
        for _ in 0..2 {
            r.frame(PageId::Shop, &RoundObservation::default());
        }
        assert!(!r.round.goals.progress_unknown());
        assert_eq!(r.count(), 0);
    }
}

#[test]
fn unread_checkout_keeps_selection_for_a_short_recheck_then_declines_if_still_unread() {
    for recovers in [true, false] {
        let (mut r, mut detail) = Replay::selected(false);
        let selected_at = r.seq;
        detail.equipment.recipient.mark = EngravingRead::Unread;
        for _ in 0..3 {
            assert!(matches!(
                r.frame(PageId::EquipmentRecipient, &detail).engine,
                EngineStep::Wait(_)
            ));
        }
        if recovers {
            detail.equipment.recipient.mark = EngravingRead::Known(MARK.into());
            r.send(
                PageId::EquipmentRecipient,
                &detail,
                ActionTag::PaidRewardConfirm,
                DeliveryReport::Sent,
            );
            for _ in 0..2 {
                r.frame(PageId::Notice, &named_notice());
            }
            assert_eq!(r.count(), 1);
        } else {
            r.send(
                PageId::EquipmentRecipient,
                &detail,
                ActionTag::SkipReward,
                DeliveryReport::Sent,
            );
            assert!((2000..2300).contains(&((r.seq - selected_at) * 300)));
            assert_eq!(r.count(), 0);
        }
        assert!(!r.round.goals.progress_unknown());
    }
}

#[test]
fn name_alone_cannot_replace_an_uncertain_delivery() {
    let (mut r, _) = Replay::buy(false, DeliveryReport::DeliveryUnknown);
    for _ in 0..2 {
        r.frame(PageId::Notice, &named_notice());
    }
    assert_eq!(r.count(), 0);
    assert!(r.round.goals.progress_unknown());
}

#[test]
fn rejected_input_or_verified_cancel_does_not_mask_a_real_failure() {
    for report in [DeliveryReport::Sent, DeliveryReport::NotSent] {
        let (mut r, tx) = Replay::buy(false, report);
        if report == DeliveryReport::Sent {
            r.round.control(
                r.seq * 300 + 2,
                EngineEvent::VerifiedCancel(tx.transaction.unwrap()),
            );
        }
        assert!(!r.round.goals.progress_unknown());
        assert_eq!(r.count(), 0);
        r.send(
            PageId::Safety,
            &RoundObservation::default(),
            ActionTag::EscapeMenu,
            DeliveryReport::Sent,
        );
    }
}

#[test]
fn direct_wear_needs_this_checkout_actor_slot_and_new_icon() {
    let worn = ShopWear {
        actor: GoalActor::Top,
        slot: SLOT,
        name: NAME.into(),
        mark: Some(MARK.into()),
    };
    for (report, cancel, seen) in [
        (DeliveryReport::NotSent, false, worn.clone()),
        (DeliveryReport::Sent, true, worn.clone()),
        (
            DeliveryReport::Sent,
            false,
            ShopWear {
                actor: GoalActor::Middle,
                ..worn.clone()
            },
        ),
        (
            DeliveryReport::Sent,
            false,
            ShopWear {
                slot: GearSlot::Armor,
                ..worn.clone()
            },
        ),
        (
            DeliveryReport::Sent,
            false,
            ShopWear {
                name: "其他装备".into(),
                ..worn.clone()
            },
        ),
    ] {
        let (mut r, buy) = Replay::buy(true, report);
        if cancel {
            r.round.control(
                r.seq * 300 + 2,
                EngineEvent::VerifiedCancel(buy.transaction.unwrap()),
            );
        }
        let mut post = RoundObservation::default();
        post.recipient.readback.shop_wear = Some(seen);
        r.frame(PageId::EquipmentRecipient, &post);
        for _ in 0..2 {
            r.frame(PageId::Shop, &RoundObservation::default());
        }
        assert!(r.round.goals.worn_gear(SLOT).is_none());
        assert_eq!(r.count(), 0);
    }
    let (mut r, mut view) = Replay::selected(true);
    view.recipient.shop_preview = false;
    view.recipient.readback.shop_wear = Some(worn);
    r.send(
        PageId::EquipmentRecipient,
        &view,
        ActionTag::PaidRewardConfirm,
        DeliveryReport::Sent,
    );
    r.frame(PageId::EquipmentRecipient, &view);
    for _ in 0..2 {
        r.frame(PageId::Shop, &RoundObservation::default());
    }
    assert!(r.round.goals.worn_gear(SLOT).is_none());
}

#[test]
fn shop_wear_and_mark_have_independent_evidence_and_credit_once() {
    for mark in [None, Some("其他刻印"), Some(MARK)] {
        let (mut r, _) = Replay::buy(true, DeliveryReport::Sent);
        let post = direct_wear(mark);
        for _ in 0..2 {
            r.frame(PageId::EquipmentRecipient, &post);
        }
        assert_eq!(r.count(), 0);
        for _ in 0..4 {
            r.frame(PageId::Shop, &RoundObservation::default());
        }
        assert_eq!(r.round.goals.worn_gear(SLOT).unwrap().name.as_str(), NAME);
        assert_eq!(r.count(), u32::from(mark == Some(MARK)));
        assert_eq!(
            r.round
                .goals
                .target_receipt_count(GoalKind::Gear(SLOT), &NAME.into()),
            1
        );
    }
}

#[test]
fn marked_purchase_credits_once_with_or_without_a_body_target() {
    for body in [false, true] {
        let (mut r, buy) = Replay::buy(body, DeliveryReport::Sent);
        let notice = named_notice();
        r.frame(PageId::Notice, &notice);
        let receipt = r.frame(PageId::Notice, &notice);
        assert!(
            matches!(receipt.engine, EngineStep::Collected(t) if Some(t.transaction) == buy.transaction),
            "{:?}",
            receipt.engine
        );
        assert_eq!(r.count(), 1);
        assert_eq!(r.round.goals.slot_engraving(SLOT).unwrap().as_str(), MARK);
        assert_eq!(r.round.goals.worn_gear(SLOT).unwrap().name.as_str(), NAME);
        assert!(!r.round.goals.progress_unknown());
        r.send(
            PageId::Notice,
            &notice,
            ActionTag::CloseNotice,
            DeliveryReport::Sent,
        );
        r.return_to_safety();
        assert_eq!(r.count(), 1);
    }
}

#[test]
fn missing_wrong_or_unattributed_receipts_never_trigger_a_false_floor_exit() {
    for seen in [
        None,
        Some((GearSlot::Armor, NAME)),
        Some((SLOT, "烽烟蔽日")),
    ] {
        let (mut r, _) = Replay::buy(false, DeliveryReport::Sent);
        if let Some((slot, name)) = seen {
            let mut notice = RoundObservation::default();
            notice.recipient.readback.purchase_gear = Some((slot, name.into()));
            r.send(
                PageId::Notice,
                &notice,
                ActionTag::CloseNotice,
                DeliveryReport::Sent,
            );
        }
        r.return_to_safety();
        assert!(r.round.goals.progress_unknown());
        assert_eq!(r.count(), 0);
        assert!(!r.round.goals.restarted().progress_unknown());
    }
}

#[test]
fn worn_receipt_can_resolve_an_uncertain_purchase_after_shop_echo() {
    let (mut r, _) = Replay::buy(true, DeliveryReport::DeliveryUnknown);
    for _ in 0..2 {
        r.frame(PageId::Shop, &RoundObservation::default());
    }
    assert!(r.round.goals.progress_unknown());
    let mut notice = RoundObservation::default();
    notice.recipient.readback.fact = Some(GoalFact::WornEquipment {
        slot: SLOT,
        name: NAME.into(),
        quality: Some(GearQuality::Rare),
        unknown: false,
    });
    for _ in 0..2 {
        r.frame(PageId::ItemReceipt, &notice);
    }
    assert_eq!(r.count(), 1);
    assert!(!r.round.goals.progress_unknown());
    r.return_to_safety();
}

#[test]
fn s5_paid_gear_direct_return_confirms_on_credits_drop_and_sold_slot() {
    let setup = || {
        let mut cfg = RoundConfig::default();
        cfg.season.season = Season::S5;
        cfg.season.farming = true;
        cfg.routes.shop.enabled = true;
        cfg.routes.safety.enabled = true;
        cfg.recipient.enabled = true;
        cfg.recipient.actor = GoalActor::Middle;
        cfg.equipment.enabled = true;
        cfg.equipment.actor = GoalActor::Middle;
        let ledger = GoalLedger::new(GoalConfig {
            actor: GoalActor::Middle,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: false,
            targets: vec![GoalTarget::collection(
                GoalKind::Gear(GearSlot::Armor),
                "堕落之冠",
                vec!["堕落之冠".into()],
                1,
                true,
            )],
            quotas: Default::default(),
        });
        let mut r = Replay {
            round: Round::new(EngineConfig::default(), cfg, ledger, 0),
            seq: 0,
        };
        let mut shelf = RoundObservation::default();
        shelf.route.shop.credits = Some(300);
        shelf.route.shop.items = [ShopItem {
            category: Some(ShelfCategory::Other),
            margin: Some(ShelfMargin::Available),
            ..Default::default()
        }; 5];
        shelf.route.shop.items[2].category = Some(ShelfCategory::Gear);
        shelf.shop_item_names[2] = Some("堕落之冠".into());
        r.send(
            PageId::Shop,
            &shelf,
            ActionTag::ShopOpen,
            DeliveryReport::Sent,
        );
        let mut detail = RoundObservation::default();
        detail.equipment.recipient = GearEvidence {
            name: Some("堕落之冠".into()),
            identity: GearIdentity::Known,
            slot: Some(GearSlot::Armor),
            quality: Some(GearQuality::Legendary),
            mark: EngravingRead::Blank,
        };
        r.send(
            PageId::EquipmentRecipient,
            &detail,
            ActionTag::SelectCard,
            DeliveryReport::Sent,
        );
        detail.recipient.selected = [Some(false), Some(true), Some(false)];
        detail.recipient.paid_ready = Some(true);
        detail.recipient.shop_preview = false;
        (r, detail, shelf)
    };

    // Happy path: credits drop and slot becomes Unavailable on two consecutive Shop frames.
    let (mut r, detail, mut shelf) = setup();
    let buy = r.send(
        PageId::EquipmentRecipient,
        &detail,
        ActionTag::PaidRewardConfirm,
        DeliveryReport::Sent,
    );
    shelf.route.shop.credits = Some(150);
    shelf.route.shop.items[2].margin = Some(ShelfMargin::Unavailable);
    r.frame(PageId::Shop, &shelf);
    let step = r.frame(PageId::Shop, &shelf);
    assert!(
        matches!(step.engine, EngineStep::Collected(token) if Some(token.transaction) == buy.transaction),
        "expected PaidRewardConfirm collection on direct Shop return, got {:?}",
        step.engine
    );
    assert_eq!(
        r.round.goals.worn_gear(GearSlot::Armor).unwrap().name.as_str(),
        "堕落之冠"
    );
    assert_eq!(
        r.round
            .goals
            .target_receipt_count(GoalKind::Gear(GearSlot::Armor), &"堕落之冠".into()),
        1
    );
    assert!(!r.round.goals.progress_unknown());

    // Negative cases: unchanged credits, still-available slot, or NotSent must never credit.
    for (report, credits_after, margin_after) in [
        (DeliveryReport::Sent, Some(300), Some(ShelfMargin::Unavailable)),
        (DeliveryReport::Sent, Some(150), Some(ShelfMargin::Available)),
        (DeliveryReport::NotSent, Some(150), Some(ShelfMargin::Unavailable)),
        (DeliveryReport::DeliveryUnknown, Some(150), Some(ShelfMargin::Unavailable)),
    ] {
        let (mut r, detail, mut shelf) = setup();
        r.send(
            PageId::EquipmentRecipient,
            &detail,
            ActionTag::PaidRewardConfirm,
            report,
        );
        shelf.route.shop.credits = credits_after;
        shelf.route.shop.items[2].margin = margin_after;
        for _ in 0..3 {
            r.frame(PageId::Shop, &shelf);
        }
        assert!(r.round.goals.worn_gear(GearSlot::Armor).is_none());
        assert_eq!(
            r.round
                .goals
                .target_receipt_count(GoalKind::Gear(GearSlot::Armor), &"堕落之冠".into()),
            0
        );
    }
}

#[test]
fn s5_tw_memory_notice_credits_memory_assignment() {
    use sugar_core::MemoryIdentity;
    for (tw_notice, canonical) in [
        ("記憶：喪失", "丧失"),
        ("記憶：金光", "金色"),
        ("記憶：怨懟", "埋怨"),
        ("記憶：強迫", "强制"),
        ("记忆：丧失", "丧失"),
    ] {
        let mut cfg = RoundConfig::default();
        cfg.season.season = Season::S5;
        cfg.season.farming = true;
        cfg.power.memory_enabled = true;
        cfg.power.actor = Some(GoalActor::Middle);
        cfg.recipient.enabled = true;
        cfg.recipient.actor = GoalActor::Middle;
        let ledger = GoalLedger::new(GoalConfig {
            actor: GoalActor::Middle,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: false,
            targets: vec![GoalTarget::memory(
                format!("记忆：{canonical}"),
                true,
                MemoryIdentity::AnyOf(vec![canonical.into()]),
            )],
            quotas: Default::default(),
        });
        let mut r = Replay {
            round: Round::new(EngineConfig::default(), cfg, ledger, 0),
            seq: 0,
        };
        let mut offer = RoundObservation::default();
        offer.power.cards_ready = Some(true);
        for (c, name) in offer
            .power
            .candidates
            .iter_mut()
            .zip([Some("压抑"), Some(canonical), Some("渴望")])
        {
            c.title = name.map(Into::into);
            c.recommended = Some(false);
            c.refresh_available = Some(false);
            c.refresh_remaining = Some(0);
        }
        r.send(
            PageId::MemoryOffer,
            &offer,
            ActionTag::SelectCard,
            DeliveryReport::Sent,
        );
        offer.power.confirmation_ready = Some(true);
        offer.power.selected_center = Some(640);
        r.send(
            PageId::MemoryOffer,
            &offer,
            ActionTag::MemoryConfirm,
            DeliveryReport::Sent,
        );
        let mut assign = RoundObservation::default();
        assign.recipient.memory_title = Some(canonical.into());
        r.send(
            PageId::CardRecipient,
            &assign,
            ActionTag::SelectCard,
            DeliveryReport::Sent,
        );
        assign.recipient.selected = [Some(false), Some(true), Some(false)];
        assign.recipient.free_ready = Some(true);
        let confirm = r.send(
            PageId::CardRecipient,
            &assign,
            ActionTag::FreeRewardConfirm,
            DeliveryReport::Sent,
        );
        let mut notice = RoundObservation::default();
        notice.recipient.readback.notice_name = Some(tw_notice.into());
        r.frame(PageId::Notice, &notice);
        let step = r.frame(PageId::Notice, &notice);
        assert!(
            matches!(step.engine, EngineStep::Collected(token) if Some(token.transaction) == confirm.transaction),
            "expected TW memory notice {tw_notice} to collect, got {:?}",
            step.engine
        );
        assert_eq!(
            r.round.goals.item(GoalKind::Memory).unwrap().remaining(),
            0
        );
        assert!(!r.round.goals.progress_unknown());
    }
}
