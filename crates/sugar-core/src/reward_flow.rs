//! Postconditions owned by Engine transactions and checked on confirmed new frames.
use crate::{
    ActionSpec, BoardFingerprint, FrameSnapshot, GoalActor, GoalFact, GoalName, PageId,
    RuleDecision, frame::FrameKey,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemovalModal {
    Partial,
    MemoryLimit,
    Skip,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreasuryLayout {
    Live,
    Legacy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TreasuryWitness {
    pub layout: TreasuryLayout,
    pub visible: [Option<bool>; 3],
}

/// Post-purchase art in the selected actor's slot matches the detail icon.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShopWear {
    pub actor: GoalActor,
    pub slot: crate::GearSlot,
    pub name: GoalName,
    pub mark: Option<GoalName>,
}

#[derive(Clone, Debug, Default)]
pub struct RewardReadback {
    pub fact: Option<GoalFact>,
    /// A same-wearer engraving board may precede the body notice. This only
    /// keeps its receipt alive; an unread card does not grant a mask.
    pub unread_equipped_mask_actor: Option<GoalActor>,
    pub notice_name: Option<GoalName>,
    pub purchase_gear: Option<(crate::GearSlot, GoalName)>,
    pub shop_wear: Option<ShopWear>,
    pub removal_count: Option<u8>,
    pub removal_complete: bool,
    pub copy_notice: bool,
    pub removal_modal: Option<RemovalModal>,
    pub desire_stage_verified: bool,
    pub treasury: Option<TreasuryWitness>,
    pub codex_modal: Option<crate::codex_entry::CodexModal>,
}

impl RewardReadback {
    pub fn merge(&mut self, evidence: &Self) {
        self.shop_wear = self.shop_wear.take().or_else(|| evidence.shop_wear.clone());
        self.fact = self.fact.take().or_else(|| evidence.fact.clone());
        self.unread_equipped_mask_actor = self
            .unread_equipped_mask_actor
            .or(evidence.unread_equipped_mask_actor);
        self.notice_name = self
            .notice_name
            .take()
            .or_else(|| evidence.notice_name.clone());
        self.purchase_gear = self
            .purchase_gear
            .take()
            .or_else(|| evidence.purchase_gear.clone());
        self.removal_count = self.removal_count.or(evidence.removal_count);
        self.removal_complete |= evidence.removal_complete;
        self.copy_notice |= evidence.copy_notice;
        self.removal_modal = self.removal_modal.or(evidence.removal_modal);
        self.desire_stage_verified |= evidence.desire_stage_verified;
        self.treasury = self.treasury.or(evidence.treasury);
        self.codex_modal = self.codex_modal.or(evidence.codex_modal);
    }
}

pub(crate) const GATE_RECHECK_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RewardProof {
    Pages(&'static [PageId]),
    BoardChanged,
    NamedReward,
    NamedRewardOrPages(&'static [PageId]),
    MaskBody,
    CopyReward(&'static [PageId]),
    Removal {
        count: u8,
    },
    RemovalPartialPrompt,
    RemovalMemoryLimit,
    PaidPurchase,
    /// The same marked item and the intended wearer were both verified at checkout.
    PaidEngravedGear,
    OwnedDesireReceipt,
    PaidDesire,
    CodexTransition {
        pages: &'static [PageId],
        modal: Option<crate::codex_entry::CodexModal>,
        board_changed: bool,
        changed_from: Option<(PageId, BoardFingerprint)>,
    },
    Treasury {
        slot: u8,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RewardCommit {
    pub clear_queued_event_removal: bool,
    pub reject_wrong_shop_engraving: bool,
    pub consume_opening: bool,
    pub shop_purchase: bool,
    pub gear_mark: Option<(crate::GearSlot, crate::TransactionId)>,
    pub assignment: Option<(crate::GoalKind, crate::TransactionId)>,
    /// Index in the configured card list, never in the shrinking list of missing copies.
    pub card_target: Option<usize>,
    pub memory_exhausted: bool,
    pub workshop_finished: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RewardPlan {
    decision: RuleDecision,
    pub commit: RewardCommit,
}

impl RewardPlan {
    pub fn plain(decision: RuleDecision) -> Self {
        Self {
            decision,
            commit: RewardCommit::default(),
        }
    }

    pub fn tracked(spec: ActionSpec, fact: Option<GoalFact>, proof: RewardProof) -> Self {
        Self::tracked_many(spec, fact.into_iter().collect(), proof)
    }

    pub fn tracked_many(mut spec: ActionSpec, facts: Vec<GoalFact>, proof: RewardProof) -> Self {
        assert!(
            spec.transaction_id().is_some(),
            "reward postcondition needs a transaction"
        );
        spec.reward = Some(RewardFollowup::new(facts, proof));
        Self::plain(RuleDecision::Offer(spec))
    }

    pub fn with_desire_target(mut self, name: GoalName) -> Self {
        if let RuleDecision::Offer(spec) = &mut self.decision
            && let Some(followup) = spec.reward.as_mut()
        {
            followup.paid_desire_target = Some(name);
        }
        self
    }

    pub(crate) fn with_shop_preview(mut self) -> Self {
        if let RuleDecision::Offer(spec) = &mut self.decision
            && let Some(followup) = spec.reward.as_mut()
        {
            followup.fitting = ShopFitting::Preview;
        }
        self
    }

    pub fn with_actor(mut self, actor: GoalActor) -> Self {
        if let RuleDecision::Offer(spec) = &mut self.decision
            && let Some(followup) = spec.reward.as_mut()
        {
            followup.actor = Some(actor);
        }
        self
    }

    pub fn decision(&self) -> &RuleDecision {
        &self.decision
    }

    pub fn into_decision(self) -> RuleDecision {
        self.decision
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShopFitting {
    None,
    Preview,
    Worn { mark_verified: bool },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RewardFollowup {
    proof: RewardProof,
    pub(crate) facts: Vec<GoalFact>,
    pub(crate) actor: Option<GoalActor>,
    pub(crate) paid_desire_target: Option<GoalName>,
    treasury_absence: Option<(TreasuryWitness, u64)>,
    fitting: ShopFitting,
}

impl RewardFollowup {
    pub(crate) fn awaits_shop_mark(&self) -> bool {
        self.proof == RewardProof::PaidEngravedGear
    }

    fn new(facts: Vec<GoalFact>, proof: RewardProof) -> Self {
        Self {
            proof,
            facts,
            actor: None,
            paid_desire_target: None,
            treasury_absence: None,
            fitting: ShopFitting::None,
        }
    }

    pub(crate) fn verified_facts(&self, readback: &RewardReadback) -> Vec<GoalFact> {
        self.facts
            .iter()
            .filter(|fact| self.proof_variant_allows_fact(fact, readback))
            .cloned()
            .collect()
    }

    fn proof_variant_allows_fact(&self, fact: &GoalFact, readback: &RewardReadback) -> bool {
        if let ShopFitting::Worn { mark_verified } = self.fitting {
            return match fact {
                GoalFact::Gear { .. } | GoalFact::WornEquipment { .. } => true,
                GoalFact::Engraving { .. } => mark_verified,
                _ => false,
            };
        }
        if self.proof == RewardProof::PaidPurchase {
            return purchase_supports(fact, readback);
        }
        !matches!(self.proof, RewardProof::CopyReward(_))
            || matches!(fact, GoalFact::Copy(_))
            || readback.fact.as_ref() == Some(fact)
            || fact_name(fact)
                .zip(readback.notice_name.as_ref())
                .is_some_and(|(expected, actual)| expected == actual)
    }

    // Some(false) acknowledges a cancellation/partial prompt without awarding the proposed facts.
    pub(crate) fn verify(
        &mut self,
        frame: FrameSnapshot,
        origin: FrameKey,
        readback: &RewardReadback,
        released: bool,
        sent: bool,
    ) -> Option<bool> {
        use PageId::*;
        let page = frame.page;
        // The shop can equip directly without a notice. Observe only the original
        // checkout, never a later visit, and let the existing return end the action.
        if self.fitting != ShopFitting::None && sent {
            if !released
                && page == EquipmentRecipient
                && frame.subtype == Some(1)
                && let Some(worn) = &readback.shop_wear
                && self.actor == Some(worn.actor)
                && self.facts.iter().any(|fact| {
                    matches!(fact, GoalFact::WornEquipment { slot, name, unknown: false, .. }
                        if *slot == worn.slot && *name == worn.name)
                })
                && (worn.mark.is_some() || self.fitting == ShopFitting::Preview)
            {
                let mark_verified = self.awaits_shop_mark()
                    && self.facts.iter().any(|fact| {
                        matches!(fact, GoalFact::Engraving { slot, name, .. }
                        if *slot == worn.slot && worn.mark.as_ref() == Some(name))
                    });
                self.fitting = ShopFitting::Worn { mark_verified };
            }
            if page == Shop && matches!(self.fitting, ShopFitting::Worn { .. }) {
                return Some(true);
            }
        }
        let reached = |pages: &[PageId]| page != origin.page && pages.contains(&page);
        let named = || {
            readback
                .fact
                .as_ref()
                .is_some_and(|fact| self.facts.contains(fact))
                || page == Notice
                    && readback.notice_name.as_ref().is_some_and(|name| {
                        self.facts.iter().any(|fact| fact_name(fact) == Some(name))
                    })
        };
        let verified = match self.proof {
            RewardProof::Pages(pages) if origin.page == EquipmentRecipient => {
                // The banner may fade in after the input was released. Only a
                // direct transition needs the original input context.
                sent && ((!released && reached(pages))
                    || matches!(page, Notice | ItemReceipt)
                        && readback.purchase_gear.as_ref().is_some_and(|(slot, name)| {
                            self.facts.iter().any(|fact| matches!(fact,
                                GoalFact::WornEquipment {slot: expected, name: title, unknown:false,..}
                                if expected == slot && title == name))
                        }))
            }
            RewardProof::Pages(pages) => {
                // The card banner can become legible after it releases the input.
                if page == Notice
                    && let [
                        GoalFact::Memory {
                            card_name: Some(card),
                            ..
                        },
                    ] = self.facts.as_slice()
                {
                    sent && readback.notice_name.as_ref().and_then(memory_card_name)
                        == Some(card.as_str())
                } else {
                    !released
                        && reached(pages)
                        && (sent
                            || !self
                                .facts
                                .iter()
                                .any(|fact| matches!(fact, GoalFact::Memory { .. })))
                }
            }
            RewardProof::BoardChanged => !released && origin.board_changed(frame.key()),
            RewardProof::NamedReward => named(),
            RewardProof::NamedRewardOrPages(pages) => {
                named() || sent && !released && page != Notice && reached(pages)
            }
            // After a notice the input has already been released. Only a
            // matching mask receipt, never a generic same-name card, can pay it.
            RewardProof::MaskBody => {
                if page == Notice {
                    matches!(
                        self.facts.as_slice(),
                        [expected @ GoalFact::Mask(_)] if readback.fact.as_ref() == Some(expected)
                    )
                } else {
                    // A direct, confirmed successor is useful when the game skips
                    // the banner. An escape menu, crash or failed delivery is not.
                    !released && sent && reached(&[Settlement, CheckpointNotice, Route])
                }
            }
            RewardProof::CopyReward(pages) => {
                page == Notice && readback.copy_notice || !released && reached(pages)
            }
            RewardProof::Removal { count } => {
                if frame.is_confirmation_dialog()
                    && (readback.removal_modal == Some(RemovalModal::MemoryLimit)
                        || count == 1
                            && !matches!(origin.page, Confirmation | NetworkDialog)
                            && readback.removal_modal == Some(RemovalModal::Partial))
                {
                    return Some(false);
                }
                matches!(page, Notice | ItemReceipt | Removal)
                    && (readback.removal_count == Some(count)
                        || readback.removal_count.is_none() && readback.removal_complete)
            }
            RewardProof::RemovalPartialPrompt => {
                return (frame.is_confirmation_dialog()
                    && readback.removal_modal == Some(RemovalModal::Partial))
                .then_some(false);
            }
            RewardProof::RemovalMemoryLimit => {
                return (frame.is_confirmation_dialog()
                    && readback.removal_modal == Some(RemovalModal::MemoryLimit))
                .then_some(false);
            }
            RewardProof::PaidPurchase => {
                matches!(page, Notice | ItemReceipt)
                    && self
                        .facts
                        .iter()
                        .any(|fact| purchase_supports(fact, readback))
            }
            RewardProof::PaidEngravedGear => {
                matches!(page, Notice | ItemReceipt)
                    && self.facts.iter().any(|fact| {
                        let GoalFact::WornEquipment {
                            slot,
                            name,
                            unknown: false,
                            ..
                        } = fact
                        else {
                            return false;
                        };
                        let named = readback
                            .purchase_gear
                            .as_ref()
                            .map(|(s, n)| s == slot && n == name);
                        match &readback.fact {
                            Some(GoalFact::WornEquipment {
                                slot: seen,
                                name: title,
                                unknown: false,
                                ..
                            }) => named != Some(false) && seen == slot && title == name,
                            None => sent && named == Some(true) && readback.notice_name.is_none(),
                            _ => false,
                        }
                    })
            }
            // This action closes a result whose card identity was already read on page 59.
            RewardProof::OwnedDesireReceipt => page == Shop,
            RewardProof::PaidDesire => {
                return (page == DesireReward && readback.desire_stage_verified).then_some(false);
            }
            RewardProof::CodexTransition {
                pages,
                modal,
                board_changed,
                changed_from,
            } => {
                let expected_modal = modal.is_some()
                    && modal == readback.codex_modal
                    && matches!(page, Confirmation | NetworkDialog)
                    && !origin.same_screen(frame.key());
                let changed = match changed_from {
                    Some((expected, before)) => {
                        page == expected && frame.board.is_some_and(|board| board != before)
                    }
                    None => origin.board_changed(frame.key()),
                };
                !released
                    && (expected_modal
                        || if board_changed {
                            changed && (pages.is_empty() || pages.contains(&page))
                        } else {
                            reached(pages)
                        })
            }
            RewardProof::Treasury { slot } => {
                if !released && matches!(page.raw(), 23 | 25..=38 | 56..=60) {
                    true
                } else if origin.same_screen(frame.key())
                    && origin.board == frame.board
                    && let Some(witness) = readback.treasury
                    && witness.visible.get(usize::from(slot)) == Some(&Some(false))
                    && witness.visible.iter().all(Option::is_some)
                {
                    let settled = self.treasury_absence.is_some_and(|(previous, seq)| {
                        seq.saturating_add(1) == frame.sequence && previous == witness
                    });
                    self.treasury_absence = Some((witness, frame.sequence));
                    settled
                } else {
                    self.treasury_absence = None;
                    false
                }
            }
        };
        verified.then_some(true)
    }
}

fn purchase_supports(fact: &GoalFact, readback: &RewardReadback) -> bool {
    use GoalFact::*;
    // A bare mark has no item identity. Only the verified assignment above
    // can carry a proposed mark across checkout.
    if matches!(fact, Engraving { .. }) {
        return false;
    }
    if readback.fact.as_ref() == Some(fact) {
        return true;
    }
    match fact {
        Card(name) => readback.notice_name.as_ref() == Some(name),
        Gear { slot, name, .. } => {
            readback
                .purchase_gear
                .as_ref()
                .is_some_and(|(seen_slot, seen)| seen_slot == slot && seen == name)
                || matches!(
                    &readback.fact,
                    Some(WornEquipment { slot: seen_slot, name: seen, .. })
                    if seen_slot == slot && seen == name
                )
        }
        // An item receipt is not evidence of who wore it or of its engraving.
        _ => false,
    }
}

pub(crate) struct VerifiedReward {
    pub facts: Vec<GoalFact>,
    pub actor: Option<GoalActor>,
    pub desire_target: Option<GoalName>,
}

pub(crate) fn memory_card_name(card: &GoalName) -> Option<&str> {
    let title = card.as_str();
    title
        .strip_prefix("记忆：")
        .or_else(|| title.strip_prefix("记忆:"))
}

fn fact_name(fact: &GoalFact) -> Option<&GoalName> {
    use GoalFact::*;
    match fact {
        Gear { name, .. }
        | WornEquipment { name, .. }
        | Engraving { name, .. }
        | Memory { name, .. }
        | MaskEngraving { name, .. }
        | Card(name)
        | Mask(name)
        | Desire(name)
        | Taboo(name) => Some(name),
        Remove(_) | Copy(_) => None,
    }
}
