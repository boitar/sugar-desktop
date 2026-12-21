//! Semantic receipts for a single gesture. A successful transport is never
//! sufficient proof of a played card, nor is a whole-screen animation.
use super::{CardKind, CombatCard, CombatView};
use crate::{ActionTag, AttemptId, DeliveryReport, LogicalPoint, rules_common::BattleObservation};

const INPUT_RESULT_MS: u64 = 6_000;

pub(super) fn near(a: LogicalPoint, b: LogicalPoint) -> bool {
    a.0[0].abs_diff(b.0[0]) <= 6 && a.0[1].abs_diff(b.0[1]) <= 6
}

fn enemy_near(a: LogicalPoint, b: LogicalPoint) -> bool {
    // Large idle-swaying monsters can drift 8-14 px horizontally between frames.
    a.0[0].abs_diff(b.0[0]) <= 18 && a.0[1].abs_diff(b.0[1]) <= 12
}

fn same_card(a: Option<CombatCard>, b: Option<CombatCard>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.cost == b.cost
                && a.kind == b.kind
                && near(a.point, b.point)
                && (a.kind == CardKind::Status
                    || a.identity == b.identity
                    || (a.identity != 0
                        && b.identity != 0
                        && (a.identity ^ b.identity).count_ones() <= 6))
        }
        _ => false,
    }
}

fn same_art(a: CombatCard, b: CombatCard) -> bool {
    a.kind == b.kind
        && a.identity != 0
        && b.identity != 0
        && (a.identity ^ b.identity).count_ones() <= 4
}

/// Hand fans reflow and costs can change during a turn. Compare appearances
/// across the hand and count each unread slot as a possible remaining copy.
fn selected_copy_left(old: &CombatView, new: &CombatView, slot: usize) -> bool {
    let (Some(was), Some(is), Some(selected)) = (old.hand_count, new.hand_count, old.hand[slot])
    else {
        return false;
    };
    if usize::from(is) > new.hand.len() || new.hand.iter().skip(is.into()).any(Option::is_some) {
        return false;
    }
    let before = old
        .hand
        .iter()
        .take(was.into())
        .flatten()
        .filter(|&&card| same_art(selected, card))
        .count();
    let possible_after = new
        .hand
        .iter()
        .take(is.into())
        .filter(|slot| {
            slot.is_none_or(|card| {
                card.kind == CardKind::Unknown || card.identity == 0 || same_art(selected, card)
            })
        })
        .count();
    before > possible_after
}

/// Fan-angle shifts between adjacent copies of the same card can push their
/// 32-bit art hashes slightly past `same_art`'s 4-bit ceiling (`before = 1`,
/// `possible_after = 1`). When the hand genuinely shrank, every remaining slot
/// is read, and the exact non-zero AP cost was spent, a drop in `(kind, cost)`
/// count confirms the played copy left the hand.
fn selected_kind_cost_left(old: &CombatView, new: &CombatView, slot: usize) -> bool {
    let (Some(was), Some(is), Some(selected)) = (old.hand_count, new.hand_count, old.hand[slot])
    else {
        return false;
    };
    if is >= was
        || usize::from(is) > new.hand.len()
        || new.hand.iter().skip(is.into()).any(Option::is_some)
        || !new.hand.iter().take(is.into()).all(Option::is_some)
    {
        return false;
    }
    let matches_selected =
        |card: CombatCard| card.kind == selected.kind && card.cost == selected.cost;
    let before = old
        .hand
        .iter()
        .take(was.into())
        .flatten()
        .filter(|&&card| matches_selected(card))
        .count();
    let after = new
        .hand
        .iter()
        .take(is.into())
        .flatten()
        .filter(|&&card| matches_selected(card))
        .count();
    before > after
}

pub(super) fn same_hand(a: &CombatView, b: &CombatView) -> bool {
    a.hand_count == b.hand_count && a.hand.iter().zip(&b.hand).all(|(&x, &y)| same_card(x, y))
}

fn field_progressed(old: &CombatView, new: &CombatView) -> bool {
    old.enemies.iter().flatten().count() > new.enemies.iter().flatten().count()
        || old.enemy_vitals.iter().zip(&new.enemy_vitals).any(|(a, b)| {
            a.hp_percent.zip(b.hp_percent).is_some_and(|(x, y)| y < x)
                || a.tenacity_percent
                    .zip(b.tenacity_percent)
                    .is_some_and(|(x, y)| y < x)
                || a.shield.zip(b.shield).is_some_and(|(x, y)| y < x)
        })
        || old
            .enemy_counts
            .iter()
            .zip(&new.enemy_counts)
            .any(|(a, b)| a.zip(*b).is_some_and(|(x, y)| y < x))
        || old.team_vitals.shield.unwrap_or(0) < new.team_vitals.shield.unwrap_or(0)
        || old
            .team_vitals
            .hp
            .zip(new.team_vitals.hp)
            .is_some_and(|(x, y)| y > x)
}

fn stable_board(a: &CombatView, b: &CombatView) -> bool {
    a.auto == b.auto
        && a.manual_lock == b.manual_lock
        && a.manual_toolbar == b.manual_toolbar
        && a.ap == b.ap
        && match (a.end_turn, b.end_turn) {
            (None, None) => true,
            (Some(x), Some(y)) => near(x, y),
            _ => false,
        }
        && same_hand(a, b)
        && a.enemy_counts == b.enemy_counts
        && a.enemies
            .iter()
            .zip(&b.enemies)
            .all(|(&x, &y)| match (x, y) {
                (None, None) => true,
                (Some(x), Some(y)) => enemy_near(x, y),
                _ => false,
            })
        && (a.signature == 0) == (b.signature == 0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Effect {
    Declare,
    CloseInfo,
    Choice(usize),
    Auto(bool),
    Speed,
    Play(usize),
    End,
}

impl Effect {
    pub fn tag(self) -> ActionTag {
        match self {
            Self::Declare => ActionTag::BattleStart,
            Self::CloseInfo => ActionTag::EnemyInfoClose,
            Self::Choice(_) => ActionTag::BattleCardChoice,
            Self::Auto(_) => ActionTag::BattleAuto,
            Self::Speed => ActionTag::BattleSpeed,
            Self::Play(_) => ActionTag::BattlePlay,
            Self::End => ActionTag::BattleEndTurn,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Sample {
    pub obs: BattleObservation,
    pub at: u64,
    pub sequence: u64,
}

impl Sample {
    pub fn stable_with(&self, later: &Self) -> bool {
        let a = &self.obs;
        let b = &later.obs;
        if self.sequence >= later.sequence
            || later.at.saturating_sub(self.at) > 900
            || a.card_choice != b.card_choice
        {
            return false;
        }
        if a.card_choice {
            return a.combat.choice_tap == b.combat.choice_tap
                && a.combat.signature == b.combat.signature
                && a.combat
                    .choices
                    .iter()
                    .zip(b.combat.choices)
                    .all(|(&x, y)| same_card(x, y));
        }
        if a.enemy_info != b.enemy_info
            || a.declaration_needed.or(a.declaration_sample)
                != b.declaration_needed.or(b.declaration_sample)
        {
            return false;
        }
        if a.enemy_info == Some(true) {
            return true;
        }
        if a.declaration_needed.or(a.declaration_sample) == Some(true) {
            return a.combat.auto == b.combat.auto && a.combat.auto_point == b.combat.auto_point;
        }
        a.combat.auto_point == b.combat.auto_point
            && a.combat.speed == b.combat.speed
            && a.combat.speed_point == b.combat.speed_point
            && stable_board(&a.combat, &b.combat)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Pending {
    pub effect: Effect,
    pub before: Sample,
    pub attempt: AttemptId,
    pub report: Option<DeliveryReport>,
    pub sent_at: u64,
    pub left_turn: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Feedback {
    Await,
    VerifyShorterHand,
    Verified,
    AdvancedWithoutReceipt,
    RetryDeclaration,
    Takeover,
}

impl Pending {
    /// After losing control we only need proof of a new manual turn state.
    /// Another card leaving the hand can release the drag, never credit it.
    pub fn hand_advanced(&self, now: &Sample) -> bool {
        let old = &self.before.obs.combat;
        let new = &now.obs.combat;
        self.report.is_some()
            && (new.auto == Some(false) || (old.manual_lock && new.manual_lock))
            && new.end_turn.is_some()
            && new.signature != 0
            && !now.obs.card_choice
            && now.obs.enemy_info == Some(false)
            && old.ap.zip(new.ap).is_some_and(|(a, b)| a != b)
            && old
                .hand_count
                .zip(new.hand_count)
                .is_some_and(|(a, b)| b < a)
            && (0..old.hand.len()).any(|slot| selected_copy_left(old, new, slot))
    }

    pub fn check(&mut self, now: Sample) -> Feedback {
        use Feedback::*;
        if self.report.is_none() {
            return if now.at.saturating_sub(self.sent_at) >= INPUT_RESULT_MS {
                Takeover
            } else {
                Await
            };
        }
        let elapsed = now.at.saturating_sub(self.sent_at);
        let obs = now.obs;
        let old = &self.before.obs.combat;
        let new = &obs.combat;
        // A new choice panel hides the hand and auto switch. It proves progress,
        // not that a card was played, a turn ended or auto was switched off.
        if (matches!(self.effect, Effect::Play(_) | Effect::End)
            || self.effect == Effect::Auto(false) && self.report == Some(DeliveryReport::Sent))
            && !self.before.obs.card_choice
            && obs.card_choice
            && (new.choices.iter().flatten().count() >= 2 || new.choice_tap.is_some())
        {
            return AdvancedWithoutReceipt;
        }
        // An iconless toolbar can only be used if we already had the same
        // verified manual HUD when issuing the gesture, never on a new blur.
        let manual = new.auto == Some(false) || (old.manual_lock && new.manual_lock);
        let confirmed = match self.effect {
            Effect::Declare => {
                obs.declaration_needed.or(obs.declaration_sample) == Some(false)
                    || new.end_turn.is_some() && new.hand_count.is_some()
            }
            Effect::CloseInfo => obs.enemy_info == Some(false),
            Effect::Choice(slot) => {
                (!obs.card_choice && (new.auto.is_some() || new.hand_count.is_some()))
                    || (slot == usize::MAX
                        && obs.card_choice
                        && new.choice_tap.is_some()
                        && (old.choice_tap != new.choice_tap
                            || (old.signature != 0
                                && new.signature != 0
                                && old.signature != new.signature)))
            }
            Effect::Auto(on) => new.auto == Some(on),
            Effect::Speed => new.speed == Some(true),
            Effect::End => {
                if new.end_turn.is_none() && manual {
                    self.left_turn = true;
                }
                manual
                    && new.end_turn.is_some()
                    && new.hand_count.is_some()
                    && (self.left_turn || old.ap.zip(new.ap).is_some_and(|(a, b)| b > a))
                    && (old.ap != new.ap || !same_hand(old, new))
            }
            Effect::Play(slot) => {
                if manual
                    && new.end_turn.is_none()
                    && self.report == Some(DeliveryReport::Sent)
                    && elapsed >= 1_100
                {
                    self.left_turn = true;
                }
                if manual
                    && new.end_turn.is_some()
                    && new.signature != 0
                    && let (Some(was), Some(is)) = (old.hand_count, new.hand_count)
                {
                    let card = old.hand[slot];
                    let paid = card
                        .and_then(|c| c.cost)
                        .zip(old.ap.zip(new.ap))
                        .is_some_and(|(cost, (before, after))| {
                            cost != 0 && before.checked_sub(after) == Some(cost)
                        });
                    let ap_gained = old
                        .ap
                        .zip(new.ap)
                        .is_some_and(|(before, after)| after > before);
                    let spent_card = selected_copy_left(old, new, slot);
                    if is < was && !spent_card {
                        if self.report == Some(DeliveryReport::Sent) && elapsed >= 1_100 {
                            if selected_kind_cost_left(old, new, slot)
                                && (paid || field_progressed(old, new))
                            {
                                return Verified;
                            }
                            if field_progressed(old, new) {
                                return AdvancedWithoutReceipt;
                            }
                        }
                        if elapsed < INPUT_RESULT_MS {
                            return VerifyShorterHand;
                        }
                    }
                    let slot_replaced = old.hand[slot]
                        .zip(new.hand[slot])
                        .is_some_and(|(a, b)| a.kind != b.kind || a.cost != b.cost);
                    if is >= was && elapsed >= 1_100 {
                        if self.report == Some(DeliveryReport::Sent) && field_progressed(old, new) {
                            return AdvancedWithoutReceipt;
                        }
                        if new.hand.iter().take(is.into()).all(Option::is_some)
                            && ((spent_card && !paid && !ap_gained)
                                || (self.report == Some(DeliveryReport::Sent)
                                    && (slot_replaced
                                        || ((paid || ap_gained) && !same_hand(old, new)))))
                        {
                            return AdvancedWithoutReceipt;
                        }
                    }
                    if spent_card && (is < was || paid || ap_gained) {
                        true
                    } else if self.left_turn
                        && self.report == Some(DeliveryReport::Sent)
                        && (old.ap != new.ap || !same_hand(old, new))
                    {
                        return AdvancedWithoutReceipt;
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
        };
        if confirmed {
            return Verified;
        }
        if self.effect == Effect::Declare
            && self.report == Some(DeliveryReport::Sent)
            && elapsed >= 1_600
            && obs.declaration_needed.or(obs.declaration_sample) == Some(true)
        {
            return RetryDeclaration;
        }
        let limit = if matches!(self.effect, Effect::End) || self.left_turn {
            28_000
        } else {
            INPUT_RESULT_MS
        };
        if elapsed >= limit { Takeover } else { Await }
    }
}
