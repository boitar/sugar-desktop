//! Shelf scan, removal-service entry, and free or paid refresh confirmation.
use crate::{
    ActionSpec, ActionTag, BoardFingerprint, Completion, GearSlot, GoalLedger, GoalName,
    LogicalPoint, PageId, PageVisit, ReceiptEvidence, RuleContext, RuleDecision, TransactionId,
    power_handlers::MarkFamily, season_s3::engraving_family,
};

const GOODS_POINTS: [LogicalPoint; 5] = [
    LogicalPoint::new(80, 579),
    LogicalPoint::new(330, 599),
    LogicalPoint::new(580, 611),
    LogicalPoint::new(830, 599),
    LogicalPoint::new(1080, 579),
];
const LEAVE: LogicalPoint = LogicalPoint::new(1150, 674);
const REMOVAL: LogicalPoint = LogicalPoint::new(890, 221);
pub const REFRESH: LogicalPoint = LogicalPoint::new(150, 674);
const LOAD_MS: u64 = 2_000;
const PREVIEW_WAIT_MS: u64 = 3_000;
const FREE_REFRESH_ATTEMPTS: u8 = 2;

pub fn shelf_position(point: LogicalPoint) -> Option<usize> {
    GOODS_POINTS
        .iter()
        .position(|slot| *slot == point)
        .map(|index| index + 1)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShopConfig {
    pub enabled: bool,
    pub debug: bool,
    pub gear_first: bool,
    pub removal_allowed: bool,
    pub skip_removal_without_preset: bool,
    pub removal_minimum: Option<u32>,
    pub refresh_minimum: Option<u32>,
    pub neutral_target: bool,
    pub desire_target: bool,
    pub gear_target: bool,
    pub engraving_target: bool,
    pub gear_complete: bool,
    pub farming_needs_engraving: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShelfCategory {
    Card,
    Gear,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShelfMargin {
    Available,
    Unaffordable,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Match {
    No,
    Yes,
    Unread,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefreshPrice {
    Free,
    Paid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShopItemKind {
    Card,
    Gear,
    Desire,
    UnreadCard,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShopItem {
    pub category: Option<ShelfCategory>,
    pub margin: Option<ShelfMargin>,
    pub card: Option<Match>,
    pub desire: Option<Match>,
    pub gear: Option<Match>,
    pub engraving: Option<Match>,
    pub engraving_family: Option<MarkFamily>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShopChoice {
    pub item: ShopItemKind,
    pub index: usize,
    pub engraving_only: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShopEvidence {
    pub items: [ShopItem; 5],
    pub gear_ranks: [Option<(GearSlot, usize)>; 5],
    pub stock: Option<BoardFingerprint>,
    pub shelf_art: Option<BoardFingerprint>,
    pub escaping: bool,
    pub blocked: bool,
    pub removal_unavailable: bool,
    pub no_removal_preset: bool,
    pub retry_at_exit: bool,
    pub guarded_exit: bool,
    pub credits: Option<u32>,
    pub refresh_price: Option<RefreshPrice>,
    pub refresh_available: Option<bool>,
    pub free_remaining: Option<u8>,
    pub refresh_modal: Option<ShopRefreshModal>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShopRefreshModal {
    Free(LogicalPoint),
    Paid(TransactionId),
}

impl ShopEvidence {
    pub(crate) fn removal_stopped(&self, cfg: &ShopConfig) -> bool {
        cfg.skip_removal_without_preset && self.no_removal_preset
    }

    pub(crate) fn match_names(
        &mut self,
        names: &[Option<GoalName>; 5],
        ledger: &GoalLedger,
        wants_desire: impl Fn(&GoalName) -> bool,
        equipment: &crate::reward_equipment::EquipmentConfig,
    ) {
        use crate::{GoalKind, reward_equipment::canonical};
        let gear = GearSlot::ALL.map(|slot| ledger.gear_targets(slot));
        let pending_marks = ledger
            .item(GoalKind::Engraving)
            .filter(|item| item.remaining() > 0)
            .map_or(&[][..], |item| item.pending());
        for ((item, name), rank) in self.items.iter_mut().zip(names).zip(&mut self.gear_ranks) {
            *rank = None;
            if let Some(family) = item.engraving_family
                && !pending_marks.is_empty()
                && pending_marks.iter().all(|target| {
                    engraving_family(target.as_str()).is_some_and(|wanted| wanted != family)
                })
            {
                item.engraving = Some(Match::No);
            }
            let as_match = |matched: Option<bool>, prior: Option<Match>| {
                Some(matched.map_or(prior.unwrap_or(Match::Unread), |matched| {
                    if matched { Match::Yes } else { Match::No }
                }))
            };
            match item.category {
                Some(ShelfCategory::Card) => {
                    item.card = as_match(
                        name.as_ref()
                            .map(|name| ledger.wants(GoalKind::Card, Some(name))),
                        item.card,
                    );
                    item.desire = as_match(name.as_ref().map(&wants_desire), item.desire);
                }
                Some(ShelfCategory::Gear) => {
                    let Some(name) = name.as_ref().map(|n| canonical(equipment, n)) else {
                        item.gear = as_match(None, item.gear);
                        continue;
                    };
                    let target =
                        GearSlot::ALL
                            .into_iter()
                            .zip(&gear)
                            .find_map(|(slot, targets)| {
                                targets
                                    .iter()
                                    .position(|target| canonical(equipment, target) == name)
                                    .map(|index| (slot, index))
                            });
                    // A reserved body still qualifies for the mark pass, even if
                    // the shelf cannot identify its engraving yet.
                    let body = target.is_some_and(|(slot, _)| {
                        !equipment.s3_linked
                            || !equipment.engraving_enabled
                            || !ledger.mark_reserved(slot)
                    });
                    item.gear = as_match(Some(body), item.gear);
                    // An accepted lower tier may be a valid mark carrier even
                    // when the body is complete. Keep its configured position.
                    *rank = equipment
                        .listed_gear(ledger, name)
                        .and_then(|(slot, tier, _)| {
                            ledger
                                .item(GoalKind::Gear(slot))?
                                .has_priorities()
                                .then_some((slot, tier))
                        });
                    if target.is_none()
                        && !pending_marks.is_empty()
                        && equipment.reject_mark_preview(ledger, name)
                    {
                        item.engraving = Some(Match::No);
                    }
                }
                _ => {}
            }
        }
    }
}

impl ShopItem {
    fn desired(self, cfg: &ShopConfig, mark_seen: bool) -> Option<(ShopItemKind, bool)> {
        use ShopItemKind::{Card, Desire, Gear, UnreadCard};
        match self.category? {
            ShelfCategory::Card => {
                if cfg.desire_target && self.desire == Some(Match::Yes) {
                    Some((Desire, false))
                } else if cfg.neutral_target && self.card == Some(Match::Yes) {
                    Some((Card, false))
                } else if cfg.desire_target && self.desire != Some(Match::No)
                    || cfg.neutral_target && self.card != Some(Match::No)
                {
                    Some((UnreadCard, false))
                } else {
                    None
                }
            }
            ShelfCategory::Gear => {
                let mark = cfg.engraving_target && !mark_seen && self.engraving != Some(Match::No);
                (mark || cfg.gear_target && self.gear != Some(Match::No)).then_some((Gear, mark))
            }
            ShelfCategory::Other => None,
        }
    }

    fn named(self, kind: ShopItemKind) -> bool {
        match kind {
            ShopItemKind::Gear => matches!(self.gear, Some(Match::Yes | Match::No)),
            ShopItemKind::UnreadCard => false,
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShelfKey {
    Names(BoardFingerprint),
    Art(BoardFingerprint),
    Page(BoardFingerprint),
}

impl ShelfKey {
    fn read(view: &ShopEvidence, board: Option<BoardFingerprint>) -> Option<Self> {
        view.stock
            .map(Self::Names)
            .or_else(|| view.shelf_art.map(Self::Art))
            .or_else(|| board.map(Self::Page))
    }

    fn changed(
        self,
        view: &ShopEvidence,
        board: Option<BoardFingerprint>,
    ) -> Option<BoardFingerprint> {
        let (before, after) = match self {
            Self::Names(before) => (before, view.stock),
            Self::Art(before) => (before, view.shelf_art),
            Self::Page(before) => (before, board),
        };
        after.filter(|after| *after != before)
    }
}

#[derive(Clone, Copy, Debug)]
struct Preview {
    visit: PageVisit,
    retry_at: u64,
    retried: bool,
    allow_retry: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PaidRefresh {
    shelf: Option<ShelfKey>,
    credits: Option<u32>,
    origin_sequence: u64,
    retry_at: u64,
    confirmation: Option<RefreshConfirmation>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FreeRefresh {
    stock: Option<ShelfKey>,
    remaining: Option<u8>,
    attempts: u8,
    origin_sequence: u64,
    confirmed: bool,
    progress: Option<(u64, FreeProgress)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FreeProgress {
    Stock(BoardFingerprint),
    Remaining(u8),
    LastFree(BoardFingerprint, Option<BoardFingerprint>),
}

impl FreeProgress {
    fn stable_with(self, previous: Self) -> bool {
        match (self, previous) {
            (Self::LastFree(art, names), Self::LastFree(old_art, old_names)) => {
                // Compare names when both shelves were fully read, otherwise compare artwork.
                names.zip(old_names).map_or(art == old_art, |(a, b)| a == b)
            }
            _ => self == previous,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RefreshConfirmation {
    id: TransactionId,
    until: u64,
    last_sequence: u64,
    changed_stock: Option<BoardFingerprint>,
    lower_credits: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PendingGearPurchase {
    id: TransactionId,
    index: usize,
    credits_before: u32,
    last_sequence: u64,
    confirmed_credits: Option<u32>,
    shop_frames: u8,
}

#[derive(Clone, Debug, Default)]
pub struct RouteShop {
    unaffordable: bool,
    checked_marks: [bool; 5],
    handled_goods: [bool; 5],
    unread_previews: [bool; 5],
    unread_since: Option<u64>,
    credit_retry: Option<u64>,
    credit_blocked: bool,
    removal_credit_retry: Option<u64>,
    removal_attempts: u8,
    removal_done: bool,
    removal_requested: bool,
    goods_done: bool,
    choice: Option<ShopChoice>,
    choice_name: Option<GoalName>,
    choice_credits: Option<u32>,
    last_credits: Option<u32>,
    pending_purchase: Option<PendingGearPurchase>,
    preview: Option<Preview>,
    refresh_at: u64,
    paid_refresh: Option<PaidRefresh>,
    free_refresh: Option<FreeRefresh>,
    unverified_refresh: bool,
}

impl RouteShop {
    pub fn choice(&self) -> Option<ShopChoice> {
        self.choice
    }

    pub(crate) fn planned_name(&self) -> Option<&GoalName> {
        self.choice_name.as_ref()
    }

    pub(crate) fn record_name(&mut self, names: &[Option<GoalName>; 5]) {
        if let Some(name) = self.choice.and_then(|choice| names[choice.index].clone()) {
            self.choice_name = Some(name);
        }
    }

    pub(crate) fn record_purchase_attempt(&mut self, sent_tx: Option<TransactionId>) {
        if let Some(choice) = self.choice {
            self.handled_goods[choice.index] = true;
            if let Some(id) = sent_tx
                && choice.item == ShopItemKind::Gear
                && let Some(credits_before) = self.choice_credits
            {
                self.pending_purchase = Some(PendingGearPurchase {
                    id,
                    index: choice.index,
                    credits_before,
                    last_sequence: 0,
                    confirmed_credits: None,
                    shop_frames: 0,
                });
            }
        }
    }

    pub(crate) fn purchase_confirmed(
        &mut self,
        frame: crate::FrameSnapshot,
        view: &ShopEvidence,
    ) -> Option<TransactionId> {
        let complete_shelf =
            frame.is_complete() && !frame.flags.network_retry && frame.page == PageId::Shop;
        if self.paid_refresh.is_some() || self.free_refresh.is_some() {
            self.pending_purchase = None;
            return None;
        }
        if self.pending_purchase.is_none() {
            if complete_shelf && view.credits.is_some() {
                self.last_credits = view.credits;
            }
            return None;
        }
        let pending = self.pending_purchase.as_mut()?;
        if frame.sequence <= pending.last_sequence {
            return None;
        }
        let consecutive = pending.last_sequence.checked_add(1) == Some(frame.sequence);
        pending.last_sequence = frame.sequence;
        if complete_shelf {
            pending.shop_frames = pending.shop_frames.saturating_add(1);
            if pending.shop_frames > 4 {
                self.pending_purchase = None;
                return None;
            }
        }
        let sold = complete_shelf
            && view.items[pending.index].margin == Some(ShelfMargin::Unavailable);
        let credits = view
            .credits
            .filter(|&credits| sold && credits < pending.credits_before);
        let verified = consecutive && credits.is_some() && credits == pending.confirmed_credits;
        pending.confirmed_credits = credits;
        verified.then_some(pending.id)
    }

    pub(crate) fn acknowledge_purchase(&mut self, receipt: ReceiptEvidence) {
        if receipt.action == ActionTag::PaidRewardConfirm
            && self
                .pending_purchase
                .is_some_and(|pending| pending.id == receipt.transaction)
        {
            self.pending_purchase = None;
        }
    }

    pub(crate) fn retire_purchase(&mut self, id: TransactionId) {
        if self
            .pending_purchase
            .is_some_and(|pending| pending.id == id)
        {
            self.pending_purchase = None;
        }
    }

    pub fn reject_wrong_engraving(&mut self, index: usize) {
        if let Some(skip) = self.handled_goods.get_mut(index) {
            *skip = true;
        }
    }

    pub fn removal_requested(&self) -> bool {
        self.removal_requested
    }

    pub(crate) fn observe_removal_entry(&mut self) {
        self.removal_done |= self.removal_requested;
    }

    pub fn clear_removal_request(&mut self) {
        self.removal_requested = false;
    }

    pub fn forget_shelf(&mut self) {
        *self = Self::default();
    }

    pub fn payment_pending(&self) -> bool {
        self.paid_refresh.is_some()
    }

    pub(crate) fn refresh_credits_before(&self) -> Option<u32> {
        self.paid_refresh.and_then(|payment| payment.credits)
    }

    pub(crate) fn free_refresh_pending(&self) -> bool {
        self.free_refresh.is_some()
    }

    // Called before Engine::on_frame. The engine still requires a matching live transaction.
    pub fn refresh_receipt(
        &mut self,
        frame: crate::FrameSnapshot,
        view: &ShopEvidence,
    ) -> Option<ReceiptEvidence> {
        let payment = self.paid_refresh.as_mut()?;
        let confirmation = payment.confirmation.as_mut()?;
        if frame.sequence <= confirmation.last_sequence {
            return None;
        }
        let consecutive = confirmation.last_sequence.checked_add(1) == Some(frame.sequence);
        confirmation.last_sequence = frame.sequence;
        let complete_shelf =
            frame.is_complete() && !frame.flags.network_retry && frame.page == PageId::Shop;
        let stock = payment
            .shelf
            .filter(|_| complete_shelf)
            .and_then(|shelf| shelf.changed(view, frame.board));
        let credits = view.credits.filter(|credits| {
            complete_shelf && payment.credits.is_some_and(|before| *credits < before)
        });
        let verified = consecutive
            && (stock.is_some() && stock == confirmation.changed_stock
                || credits.is_some() && credits == confirmation.lower_credits);
        confirmation.changed_stock = stock;
        confirmation.lower_credits = credits;
        verified.then_some(ReceiptEvidence {
            transaction: confirmation.id,
            action: ActionTag::ShopRefreshConfirm,
        })
    }

    pub fn acknowledge_refresh(&mut self, receipt: ReceiptEvidence) {
        if receipt.action == ActionTag::ShopRefreshConfirm
            && self
                .paid_refresh
                .and_then(|payment| payment.confirmation)
                .map(|entry| entry.id)
                == Some(receipt.transaction)
        {
            self.paid_refresh = None;
            self.reset_stock_scan();
        }
    }

    pub(crate) fn retire_refresh(&mut self, id: TransactionId, expired: bool) {
        if self
            .paid_refresh
            .and_then(|payment| payment.confirmation)
            .is_some_and(|confirmation| confirmation.id == id)
        {
            self.paid_refresh = None;
            self.unverified_refresh |= expired;
        }
    }

    pub(crate) fn observe_detail(&mut self, frame: crate::FrameSnapshot) {
        let Some(choice) = self.choice.filter(|_| self.preview.is_some()) else {
            return;
        };
        let expected = match choice.item {
            ShopItemKind::Gear => (PageId::EquipmentRecipient, Some(1)),
            ShopItemKind::Card | ShopItemKind::Desire | ShopItemKind::UnreadCard => {
                (PageId::CardRecipient, Some(2))
            }
        };
        if (frame.page, frame.subtype) == expected {
            self.finish_preview();
        }
    }

    pub fn decide(
        &mut self,
        ctx: &RuleContext,
        cfg: &ShopConfig,
        view: &ShopEvidence,
    ) -> RuleDecision {
        if !ctx.frame.is_complete() {
            return RuleDecision::Idle;
        }
        if matches!(ctx.frame.page, PageId::Confirmation | PageId::NetworkDialog) {
            return match view.refresh_modal {
                Some(ShopRefreshModal::Free(point)) => self.confirm_free_refresh(ctx, point),
                Some(ShopRefreshModal::Paid(id)) => self.confirm_refresh(ctx, view, id),
                None => RuleDecision::Idle,
            };
        }
        if ctx.frame.page != PageId::Shop {
            return RuleDecision::Idle;
        }
        if !ctx.has_suspended {
            // The engine has finished the navigation. The shelf is still visible or has returned.
            self.clear_removal_request();
        }
        if self.paid_refresh.is_some_and(|payment| {
            payment.confirmation.is_none()
                && ctx.frame.sequence > payment.origin_sequence
                && ctx.now_ms >= payment.retry_at
                && !ctx.has_suspended
        }) {
            self.paid_refresh = None;
        }
        if view.escaping || !cfg.enabled || self.unverified_refresh {
            return self.depart(view);
        }
        if let Some(confirmation) = self.paid_refresh.and_then(|payment| payment.confirmation) {
            if ctx.now_ms < confirmation.until {
                return RuleDecision::Idle;
            }
            self.retire_refresh(confirmation.id, true);
            return self.depart(view);
        }
        if self.free_refresh.is_some()
            && let Some(decision) = self.advance_free_refresh(ctx, cfg, view)
        {
            return decision;
        }
        if self
            .pending_purchase
            .is_some_and(|pending| pending.confirmed_credits.is_some())
        {
            return RuleDecision::Idle;
        }
        if ctx.now_ms < self.refresh_at {
            return RuleDecision::Idle;
        }
        if self.preview.is_none()
            && !cfg.gear_first
            && !view.blocked
            && let Some(action) = self.removal(ctx, cfg, view)
        {
            return action;
        }
        let want_gear_or_card = cfg.gear_target || cfg.engraving_target || cfg.neutral_target;
        let browse = (want_gear_or_card || cfg.desire_target) && !self.goods_done;
        if !browse {
            return self.depart_after_goods(ctx, cfg, view);
        }
        if let Some(decision) = self.retry_preview(ctx, view) {
            return decision;
        }
        // Returning from detail can change displayed artwork while the merchandise stays put.
        // Preserve preview decisions until a refresh is verified or the shop is left.
        if let Some(action) = self.scan(ctx, cfg, view) {
            return action;
        }
        self.refresh(ctx, cfg, view, want_gear_or_card)
    }

    fn removal(
        &mut self,
        ctx: &RuleContext,
        cfg: &ShopConfig,
        view: &ShopEvidence,
    ) -> Option<RuleDecision> {
        if cfg.debug || !cfg.removal_allowed || self.removal_done || view.removal_stopped(cfg) {
            return None;
        }
        if view.removal_unavailable {
            self.removal_done = true;
            return None;
        }
        if let Some(minimum) = cfg.removal_minimum.filter(|minimum| *minimum > 0) {
            if view.credits.is_none()
                && self
                    .removal_credit_retry
                    .is_none_or(|seq| seq == ctx.frame.sequence)
            {
                self.removal_credit_retry = Some(ctx.frame.sequence);
                return Some(RuleDecision::Idle);
            }
            self.removal_credit_retry = None;
            if view.credits.is_none_or(|balance| balance < minimum) {
                self.removal_done = true;
                return None;
            }
        }
        self.removal_attempts += 1;
        self.removal_done = self.removal_attempts >= 2;
        self.removal_requested = true;
        self.goods_done |= cfg.gear_first;
        Some(offer(
            ActionTag::Navigate,
            REMOVAL,
            Completion::Page(PageId::Removal),
        ))
    }

    fn depart(&self, view: &ShopEvidence) -> RuleDecision {
        if view.guarded_exit && view.blocked {
            return RuleDecision::Idle;
        }
        offer(ActionTag::LeaveShop, LEAVE, Completion::Departed)
    }

    fn depart_after_goods(
        &mut self,
        ctx: &RuleContext,
        cfg: &ShopConfig,
        view: &ShopEvidence,
    ) -> RuleDecision {
        if cfg.gear_first
            && !view.retry_at_exit
            && !view.blocked
            && let Some(action) = self.removal(ctx, cfg, view)
        {
            return action;
        }
        self.depart(view)
    }

    fn scan(
        &mut self,
        ctx: &RuleContext,
        cfg: &ShopConfig,
        view: &ShopEvidence,
    ) -> Option<RuleDecision> {
        // Re-evaluate these five slots on each visit. A gap in one slot only
        // delays a refresh, never a clearly available target elsewhere.
        let mut incomplete = false;
        let mut first = None;
        let mut unread_card = None;
        for (index, item) in view.items.iter().copied().enumerate() {
            if self.handled_goods[index] {
                continue;
            }
            let Some(category) = item.category else {
                incomplete = true;
                continue;
            };
            let relevant = match category {
                ShelfCategory::Card => cfg.neutral_target || cfg.desire_target,
                ShelfCategory::Gear => cfg.engraving_target || cfg.gear_target,
                ShelfCategory::Other => false,
            };
            if !relevant {
                continue;
            }
            let Some(margin) = item.margin else {
                incomplete = true;
                continue;
            };
            if margin != ShelfMargin::Available {
                self.unaffordable |= margin == ShelfMargin::Unaffordable
                    && (category != ShelfCategory::Card || cfg.neutral_target);
                continue;
            }
            let Some((kind, engraving_only)) = item.desired(cfg, self.checked_marks[index]) else {
                continue;
            };
            if self.unread_previews[index] && !item.named(kind) {
                continue;
            }
            let choice = ShopChoice {
                index,
                item: kind,
                engraving_only,
            };
            if engraving_only && cfg.gear_target {
                first = Some(choice);
                break;
            }
            if kind == ShopItemKind::UnreadCard {
                unread_card.get_or_insert(choice);
            } else {
                first.get_or_insert(choice);
            }
        }
        let Some(mut choice) = first.or(unread_card) else {
            return incomplete.then(|| self.unread_shelf(ctx, cfg, view));
        };
        if choice.item == ShopItemKind::Gear {
            choice.index = self.preferred_gear(view, choice.index, choice.engraving_only);
        }
        let named = view.items[choice.index].named(choice.item);
        self.unread_since = None;
        self.unread_previews[choice.index] |= !named;
        self.choice = Some(choice);
        self.choice_credits = view.credits.or(self.last_credits);
        self.pending_purchase = None;
        self.preview = Some(Preview {
            visit: ctx.visit,
            retry_at: ctx.now_ms.saturating_add(PREVIEW_WAIT_MS),
            retried: false,
            allow_retry: named,
        });
        self.choice_name = None;
        Some(offer(
            ActionTag::ShopOpen,
            GOODS_POINTS[choice.index],
            Completion::SamePage,
        ))
    }

    // Compare like-for-like mark hints. Detail still verifies the full effect.
    fn preferred_gear(&self, view: &ShopEvidence, index: usize, marks: bool) -> usize {
        let first = view.items[index];
        (index + 1..view.items.len())
            .filter_map(|i| {
                let (other, priority) = view.gear_ranks[i]?;
                let item = view.items[i];
                let comparable = if marks {
                    item.engraving == first.engraving
                        && item.engraving_family == first.engraving_family
                } else {
                    item.gear == Some(Match::Yes)
                };
                let better = match view.gear_ranks[index] {
                    Some((slot, rank)) => slot == other && priority < rank,
                    None => marks && first.gear == Some(Match::No),
                };
                (comparable
                    && better
                    && item.margin == Some(ShelfMargin::Available)
                    && item.category == Some(ShelfCategory::Gear)
                    && !(marks && self.checked_marks[i])
                    && !self.handled_goods[i])
                    .then_some((priority, i))
            })
            .min()
            .map_or(index, |(_, i)| i)
    }

    fn retry_preview(&mut self, ctx: &RuleContext, view: &ShopEvidence) -> Option<RuleDecision> {
        let (preview, choice) = self.preview.as_mut().zip(self.choice)?;
        if preview.visit != ctx.visit {
            self.finish_preview();
            self.choice = None;
            self.choice_name = None;
            return None;
        }
        let item = view.items[choice.index];
        let category = match choice.item {
            ShopItemKind::Gear => ShelfCategory::Gear,
            ShopItemKind::Card | ShopItemKind::Desire | ShopItemKind::UnreadCard => {
                ShelfCategory::Card
            }
        };
        if !view.blocked
            && (item.category.is_some_and(|current| current != category)
                || item
                    .margin
                    .is_some_and(|margin| margin != ShelfMargin::Available))
        {
            // Selection never opened, and fresh evidence rules out this slot.
            // Leave it eligible if another observation shows an available item.
            self.preview = None;
            self.choice = None;
            self.choice_name = None;
            return None;
        }
        if ctx.now_ms < preview.retry_at {
            return Some(RuleDecision::Idle);
        }
        if preview.allow_retry
            && !preview.retried
            && !view.blocked
            && item.category == Some(category)
            && item.margin == Some(ShelfMargin::Available)
        {
            preview.retried = true;
            preview.retry_at = ctx.now_ms.saturating_add(PREVIEW_WAIT_MS);
            return Some(offer(
                ActionTag::ShopOpen,
                GOODS_POINTS[choice.index],
                Completion::SamePage,
            ));
        }
        self.finish_preview();
        self.choice = None;
        self.choice_name = None;
        None
    }

    fn finish_preview(&mut self) {
        self.preview = None;
        if let Some(choice) = self.choice {
            // Looking at the mark does not consume a later body upgrade.
            if choice.engraving_only {
                self.checked_marks[choice.index] = true;
            } else {
                self.handled_goods[choice.index] = true;
            }
        }
    }

    fn reset_stock_scan(&mut self) {
        self.choice = None;
        self.choice_name = None;
        self.choice_credits = None;
        self.last_credits = None;
        self.pending_purchase = None;
        self.unaffordable = false;
        self.checked_marks = [false; 5];
        self.handled_goods = [false; 5];
        self.unread_previews = [false; 5];
        self.unread_since = None;
        self.credit_retry = None;
    }

    fn refresh(
        &mut self,
        ctx: &RuleContext,
        cfg: &ShopConfig,
        view: &ShopEvidence,
        want_gear_or_card: bool,
    ) -> RuleDecision {
        let shelf = ShelfKey::read(view, ctx.frame.board);
        let free = view.refresh_price == Some(RefreshPrice::Free);
        if (!want_gear_or_card && !free) || (!free && self.unaffordable && !view.retry_at_exit) {
            return self.depart_after_goods(ctx, cfg, view);
        }
        if !free
            && self
                .paid_refresh
                .is_some_and(|payment| payment.shelf == shelf && ctx.now_ms < payment.retry_at)
        {
            return RuleDecision::Idle;
        }
        if cfg.gear_complete
            && !cfg.neutral_target
            && !cfg.engraving_target
            && !cfg.farming_needs_engraving
            && !(cfg.desire_target && free)
        {
            return self.depart_after_goods(ctx, cfg, view);
        }
        let minimum = (!free)
            .then_some(cfg.refresh_minimum)
            .flatten()
            .filter(|minimum| *minimum > 0);
        if minimum.is_some() && self.credit_blocked {
            return self.depart_after_goods(ctx, cfg, view);
        }
        let Some(available) = view.refresh_available else {
            return self.unread_shelf(ctx, cfg, view);
        };
        self.unread_since = None;
        if !available || view.refresh_price.is_none() {
            return self.depart_after_goods(ctx, cfg, view);
        }
        if let Some(minimum) = minimum {
            if self.credit_retry == Some(ctx.frame.sequence) {
                return RuleDecision::Idle;
            }
            match view.credits {
                None if self.credit_retry.is_none() => {
                    self.credit_retry = Some(ctx.frame.sequence);
                    return RuleDecision::Idle;
                }
                None => {
                    self.credit_blocked = true;
                    self.credit_retry = None;
                    return self.depart_after_goods(ctx, cfg, view);
                }
                Some(balance) if balance < minimum => {
                    self.credit_retry = None;
                    return self.depart_after_goods(ctx, cfg, view);
                }
                Some(_) => {}
            }
        }
        if free {
            self.pending_purchase = None;
            self.last_credits = None;
            self.begin_free_refresh(ctx, view, 1);
            return offer(ActionTag::ShopRefresh, REFRESH, Completion::SamePage);
        }
        self.pending_purchase = None;
        self.last_credits = None;
        self.refresh_at = ctx.now_ms.saturating_add(LOAD_MS);
        self.paid_refresh = Some(PaidRefresh {
            shelf,
            credits: view.credits,
            origin_sequence: ctx.frame.sequence,
            retry_at: self.refresh_at.saturating_add(1_000),
            confirmation: None,
        });
        offer(ActionTag::ShopRefresh, REFRESH, Completion::SamePage)
    }

    fn begin_free_refresh(&mut self, ctx: &RuleContext, view: &ShopEvidence, attempts: u8) {
        self.free_refresh = Some(FreeRefresh {
            stock: ShelfKey::read(view, ctx.frame.board),
            remaining: view.free_remaining,
            attempts,
            origin_sequence: ctx.frame.sequence,
            confirmed: false,
            progress: None,
        });
        self.refresh_at = ctx.now_ms.saturating_add(LOAD_MS);
    }

    fn advance_free_refresh(
        &mut self,
        ctx: &RuleContext,
        cfg: &ShopConfig,
        view: &ShopEvidence,
    ) -> Option<RuleDecision> {
        let attempt = self.free_refresh.as_mut().expect("pending free refresh");
        if ctx.frame.sequence <= attempt.origin_sequence {
            return Some(RuleDecision::Idle);
        }
        let expired = ctx.now_ms >= self.refresh_at.saturating_add(750);
        if ctx.frame.flags.network_retry || view.blocked {
            return Some(if expired {
                RuleDecision::Recover(crate::Recovery::Watchdog)
            } else {
                RuleDecision::Idle
            });
        }
        let progress = view
            .free_remaining
            .filter(|remaining| attempt.remaining.is_some_and(|before| *remaining < before))
            .map(FreeProgress::Remaining)
            .or_else(|| {
                let stock = attempt.stock?;
                let changed = stock.changed(view, ctx.frame.board)?;
                let same_count =
                    attempt.remaining.is_some() && attempt.remaining == view.free_remaining;
                match (stock, view.refresh_price) {
                    (ShelfKey::Art(_), Some(RefreshPrice::Free)) if same_count => None,
                    (ShelfKey::Art(_), Some(RefreshPrice::Paid)) => {
                        Some(FreeProgress::LastFree(changed, view.stock))
                    }
                    _ => Some(FreeProgress::Stock(changed)),
                }
            });
        let verified = attempt
            .progress
            .zip(progress)
            .is_some_and(|((seq, previous), current)| {
                Some(seq) == ctx.frame.sequence.checked_sub(1) && current.stable_with(previous)
            });
        attempt.progress = progress.map(|progress| (ctx.frame.sequence, progress));
        if verified {
            self.free_refresh = None;
            self.reset_stock_scan();
            return None;
        }
        if ctx.now_ms < self.refresh_at || progress.is_some() && !expired {
            return Some(RuleDecision::Idle);
        }
        let attempts = attempt.attempts;
        if attempts < FREE_REFRESH_ATTEMPTS
            && (cfg.neutral_target || cfg.gear_target || cfg.engraving_target || cfg.desire_target)
            && view.refresh_price == Some(RefreshPrice::Free)
            && view.refresh_available == Some(true)
        {
            self.begin_free_refresh(ctx, view, attempts + 1);
            return Some(offer(ActionTag::ShopRefresh, REFRESH, Completion::SamePage));
        }
        self.free_refresh = None;
        self.goods_done = true;
        Some(self.depart(view))
    }

    fn confirm_free_refresh(&mut self, ctx: &RuleContext, confirm: LogicalPoint) -> RuleDecision {
        let Some(attempt) = self.free_refresh.as_mut() else {
            return RuleDecision::Idle;
        };
        if ctx.frame.sequence <= attempt.origin_sequence {
            return RuleDecision::Idle;
        }
        if attempt.confirmed {
            if ctx.now_ms < self.refresh_at {
                return RuleDecision::Idle;
            }
            // The engine owns the single Back and its exit check.
            return RuleDecision::Hold(crate::PauseReason::ActionNeedsUser);
        }
        attempt.confirmed = true;
        self.refresh_at = ctx.now_ms.saturating_add(LOAD_MS);
        offer(ActionTag::DismissModal, confirm, Completion::Advanced)
    }

    fn confirm_refresh(
        &mut self,
        ctx: &RuleContext,
        view: &ShopEvidence,
        id: TransactionId,
    ) -> RuleDecision {
        let (Some(payment), Some(point)) =
            (self.paid_refresh.as_mut(), crate::modal::confirm_point(ctx))
        else {
            return RuleDecision::Idle;
        };
        if ctx.frame.flags.network_retry
            || view.blocked
            || ctx.frame.sequence <= payment.origin_sequence
            || payment.confirmation.is_some()
        {
            return RuleDecision::Idle;
        }
        payment.confirmation = Some(RefreshConfirmation {
            id,
            until: ctx
                .now_ms
                .saturating_add(ActionTag::ShopRefreshConfirm.policy().timeout_ms),
            last_sequence: ctx.frame.sequence,
            changed_stock: None,
            lower_credits: None,
        });
        self.refresh_at = ctx.now_ms.saturating_add(LOAD_MS);
        RuleDecision::Offer(
            ActionSpec::transaction(ActionTag::ShopRefreshConfirm, point, id)
                .expect("valid paid shop refresh"),
        )
    }

    fn unread_shelf(
        &mut self,
        ctx: &RuleContext,
        cfg: &ShopConfig,
        view: &ShopEvidence,
    ) -> RuleDecision {
        let since = *self.unread_since.get_or_insert(ctx.now_ms);
        if !cfg.debug && ctx.now_ms.saturating_sub(since) >= LOAD_MS {
            return self.depart(view);
        }
        RuleDecision::Idle
    }
}

fn offer(tag: ActionTag, point: LogicalPoint, completion: Completion) -> RuleDecision {
    RuleDecision::Offer(ActionSpec::input(tag, point, completion).expect("valid shop action"))
}
