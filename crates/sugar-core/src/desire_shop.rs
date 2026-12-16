use crate::{
    ActionSpec, ActionTag, Completion, GoalFact, GoalName, PageId, RuleContext, RuleDecision,
    TransactionId,
    reward_flow::{RewardPlan, RewardProof},
    season_s4::{
        DesireCard, DesireStage, DesireTarget, S4Evidence, paid_inheritance_matches,
        unique_highlight,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesireShopStage {
    Inherit,
    Receipt,
}

#[derive(Clone, Debug, Default)]
pub struct DesireShopEvidence {
    pub stage: Option<DesireShopStage>,
    pub receipt_name: Option<GoalName>,
    pub close_ready: bool,
    pub candidates: [Option<GoalName>; 2],
    pub highlighted: [Option<bool>; 2],
    pub confirm_ready: Option<bool>,
    pub skip_ready: bool,
}

impl DesireShopEvidence {
    pub fn from_season(view: &S4Evidence) -> Option<Self> {
        let stage = match view.stage {
            Some(DesireStage::Inherit) => DesireShopStage::Inherit,
            Some(DesireStage::Receipt) => DesireShopStage::Receipt,
            _ => return None,
        };
        Some(Self {
            stage: Some(stage),
            receipt_name: view.receipt.as_ref().and_then(|card| card.name.clone()),
            close_ready: view.close_ready,
            candidates: [0, 1]
                .map(|slot| view.cards[slot].as_ref().and_then(|card| card.name.clone())),
            highlighted: [view.highlighted[0], view.highlighted[1]],
            confirm_ready: view.confirm_ready,
            skip_ready: view.skip_ready,
        })
    }
}

#[derive(Clone, Debug)]
struct Selection {
    slot: usize,
    other: Option<GoalName>,
    at: u64,
    seq: u64,
    retried: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DesireShopState {
    target: Option<GoalName>,
    inherit_since: Option<u64>,
    receipt_since: Option<u64>,
    selected: Option<Selection>,
    inherit_confirmed: bool,
    verified_receipt: bool,
    // Keep a single complete observation together with its goal verdict.
    verified_card: Option<(DesireCard, bool)>,
}

impl DesireShopState {
    pub fn begin(&mut self, name: GoalName) {
        *self = Self {
            target: Some(name),
            ..Self::default()
        };
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn decide(
        &mut self,
        ctx: &RuleContext,
        view: &DesireShopEvidence,
        tx: Option<TransactionId>,
    ) -> Option<RewardPlan> {
        self.decide_with_season(ctx, view, tx, None)
    }

    pub fn verified_receipt(&self) -> bool {
        self.verified_receipt
    }

    pub fn verified_card(&self) -> Option<&DesireCard> {
        self.verified_card.as_ref().map(|(card, _)| card)
    }

    pub fn decide_with_season(
        &mut self,
        ctx: &RuleContext,
        view: &DesireShopEvidence,
        tx: Option<TransactionId>,
        season: Option<(&S4Evidence, &DesireTarget, bool)>,
    ) -> Option<RewardPlan> {
        if !ctx.frame.is_complete() || ctx.frame.flags.network_retry {
            return None;
        }
        let typed = season.and_then(|(evidence, _, _)| DesireShopEvidence::from_season(evidence));
        let view = typed.as_ref().unwrap_or(view);
        if ctx.frame.page != PageId::DesireReward {
            return None;
        }
        let target = self.target.clone()?;
        let idle = || Some(RewardPlan::plain(RuleDecision::Idle));
        let tap = |tag, point, completion| {
            Some(RewardPlan::plain(RuleDecision::Offer(
                ActionSpec::input(tag, point, completion).expect("pinned desire point"),
            )))
        };
        match view.stage {
            Some(DesireShopStage::Inherit) => {
                let began = *self.inherit_since.get_or_insert(ctx.now_ms);
                let candidate = if let Some((evidence, policy, _)) = season {
                    (0..2).find(|&slot| {
                        evidence.cards[slot].as_ref().is_some_and(|card| {
                            paid_inheritance_matches(card, &target, policy) == Some(true)
                        })
                    })
                } else {
                    view.candidates
                        .iter()
                        .position(|name| name.as_ref() == Some(&target))
                };
                if let Some(slot) = candidate {
                    let select = || {
                        tap(
                            ActionTag::DesireActor,
                            [[398, 369], [883, 369]][slot],
                            Completion::SamePage,
                        )
                    };
                    let other = &view.candidates[1 - slot];
                    let Some(choice) = &mut self.selected else {
                        self.selected = Some(Selection {
                            slot,
                            other: other.clone(),
                            at: ctx.now_ms,
                            seq: ctx.frame.sequence,
                            retried: false,
                        });
                        return select();
                    };
                    if choice.slot == slot
                        && ctx.frame.sequence > choice.seq
                        && ctx.now_ms > choice.at
                        && choice
                            .other
                            .as_ref()
                            .zip(other.as_ref())
                            .is_none_or(|(a, b)| a == b)
                    {
                        // The engine owns the confirmation deadline and retry budget.
                        if unique_highlight(&view.highlighted, slot)
                            && view.confirm_ready == Some(true)
                        {
                            // After delivery the engine waits for the result. Only count
                            // unread frames once this rule can act again.
                            self.inherit_confirmed = true;
                            self.inherit_since = None;
                            return tap(
                                ActionTag::DesireConfirm,
                                [1130, 669],
                                Completion::Advanced,
                            );
                        }
                        // SamePage selection has no pending action in the engine.
                        if !self.inherit_confirmed
                            && !choice.retried
                            && ctx.now_ms.saturating_sub(choice.at) >= 1_200
                            && view.highlighted == [Some(false); 2]
                            && view.confirm_ready == Some(false)
                        {
                            choice.retried = true;
                            choice.at = ctx.now_ms;
                            choice.seq = ctx.frame.sequence;
                            return select();
                        }
                    }
                }
                if !self.inherit_confirmed
                    && ctx.now_ms.saturating_sub(began) >= 2_000
                    && view.skip_ready
                {
                    return tap(
                        ActionTag::DesireInheritSkip,
                        [915, 669],
                        Completion::Advanced,
                    );
                }
            }
            Some(DesireShopStage::Receipt) => {
                let began = *self.receipt_since.get_or_insert(ctx.now_ms);
                if !view.close_ready {
                    return idle();
                }
                let incomplete = season.is_some_and(|(ev, policy, _)| {
                    view.receipt_name.as_ref() == Some(&target)
                        && policy.incomplete_receipt(ev.receipt.as_ref())
                });
                // A close retry can lose the badge. Never assemble a card from
                // different frames or carry evidence across purchases.
                let card = season.and_then(|(ev, _, _)| ev.receipt.as_ref());
                let reuse = incomplete
                    && self
                        .verified_card()
                        .zip(card)
                        .is_some_and(|(old, partial)| {
                            old.name == partial.name
                                && partial.kind.is_none_or(|kind| old.kind == Some(kind))
                                && partial.level.is_none_or(|level| old.level == Some(level))
                                && crate::season_s4::subtract(&partial.attributes, &old.attributes)
                                    .is_empty()
                        });
                let unresolved = view.receipt_name.is_none() || (incomplete && !reuse);
                if unresolved && ctx.now_ms.saturating_sub(began) < 2_000 {
                    return idle();
                }
                let Some(id) = tx else {
                    return idle();
                };
                let verified = (self.inherit_since.is_none() || self.inherit_confirmed)
                    && view.receipt_name.as_ref() == Some(&target);
                self.verified_receipt = verified;
                if !reuse {
                    self.verified_card = card
                        .filter(|_| verified && !incomplete)
                        .map(|card| (card.clone(), season.is_some_and(|(_, _, ready)| ready)));
                }
                let qualified = verified
                    && self
                        .verified_card
                        .as_ref()
                        .map_or(season.is_none(), |(_, ready)| *ready);
                let action = ActionSpec::transaction(ActionTag::DesireReceiptClose, [640, 675], id)
                    .expect("pinned desire receipt");
                let mut plan = RewardPlan::tracked(
                    action,
                    qualified.then_some(GoalFact::Desire(target)),
                    RewardProof::OwnedDesireReceipt,
                );
                if unresolved {
                    plan.commit.assignment = Some((crate::GoalKind::Desire, id));
                }
                return Some(plan);
            }
            None if season.is_some_and(|(ev, _, _)| {
                matches!(ev.stage, Some(DesireStage::Offer | DesireStage::Manifest))
            }) =>
            {
                self.clear();
                return None;
            }
            None => {}
        }
        let since = if self.inherit_confirmed {
            Some(*self.inherit_since.get_or_insert(ctx.now_ms))
        } else {
            self.selected.as_ref().map(|s| s.at).or(self.inherit_since)
        };
        if since.is_some_and(|at| {
            ctx.now_ms.saturating_sub(at) >= ActionTag::DesireActor.policy().timeout_ms
        }) {
            return Some(RewardPlan::plain(RuleDecision::Hold(
                crate::PauseReason::ActionNeedsUser,
            )));
        }
        idle()
    }
}
