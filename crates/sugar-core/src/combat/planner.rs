//! A ten-card hand has at most 1,024 subsets. Plan the affordable set with a
//! small 0/1 knapsack, play only its first card, then re-read the actual hand.
//! Duplicate names and cards with cost zero are distinct, single-use slots.
use super::{CardKind, CardTactic, CombatCard, CombatConfig, CombatView, Priority, Target};
use crate::LogicalPoint;

const MAX_AP: usize = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Plan {
    Play {
        index: usize,
        target: LogicalPoint,
        cost: u8,
        budget: u8,
        count: u8,
        tactic_reason: Option<&'static str>,
    },
    End(LogicalPoint),
    Wait(&'static str),
}

#[derive(Default, Clone, Copy)]
struct Set {
    score: u16,
    slots: u16,
}

pub(super) fn choose_target(view: &CombatView, target: Target) -> Option<LogicalPoint> {
    let candidates = view
        .enemies
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| p.map(|p| (i, p)))
        .filter(|(_, p)| (525..=1240).contains(&p.0[0]) && (110..=497).contains(&p.0[1]));
    let n = candidates.clone().count();
    // For an even group, use the central pair and prefer the one nearer the
    // centre of the enemy field. Missing countdowns never outrank real ones.
    candidates
        .enumerate()
        .min_by_key(|(pos, (index, point))| {
            let x = point.0[0];
            let rank = match target {
                Target::Left => x,
                Target::Right => 1280 - x,
                Target::Center => 0,
                Target::Urgent => u16::from(view.enemy_counts[*index].unwrap_or(u8::MAX)),
            };
            let hp = if target == Target::Urgent && view.enemy_counts[*index].is_some() {
                view.enemy_vitals[*index].hp_percent.unwrap_or(100)
            } else {
                100
            };
            (rank, hp, (pos * 2 + 1).abs_diff(n), x.abs_diff(920))
        })
        .map(|(_, (_, point))| point)
}

fn weight(kind: CardKind, priority: Priority) -> u16 {
    match (kind, priority) {
        (CardKind::Unknown | CardKind::Status, _) => 0,
        (CardKind::Attack, Priority::Attack) => 70,
        (CardKind::Skill | CardKind::Power, Priority::Skill) => 70,
        (CardKind::Attack, Priority::Balanced | Priority::Tactical) => 28,
        (CardKind::Power, _) => 22,
        _ => 18,
    }
}

fn valid_hand_position(card: &CombatCard) -> bool {
    (90..=1160).contains(&card.point.0[0]) && (485..=688).contains(&card.point.0[1])
}

fn tactical_bonus(view: &CombatView, index: usize, imminent: bool) -> (u16, Option<&'static str>) {
    // Resolve the most relevant advantage. A cheap draw is not a good setup
    // when the last enemy action is due or the hand is already full.
    let low_health = view.team_vitals.hp_percent.is_some_and(|hp| hp <= 40);
    let multiple = view.enemies.iter().flatten().count() >= 2;
    let can_draw = view.hand_count.is_some_and(|count| count <= 8);
    match view.tactics[index] {
        CardTactic::Heal | CardTactic::HealAndRecover if low_health => {
            (100, Some("队伍血量偏低，优先治愈"))
        }
        CardTactic::Shield if low_health || imminent => {
            (95, Some("队伍血量偏低或敌方即将行动，优先护盾"))
        }
        CardTactic::AreaAttack if multiple => (78, Some("场上有多名敌人，优先全体攻击")),
        CardTactic::RecoverAp | CardTactic::HealAndRecover if !imminent => {
            (98, Some("先用可回复行动点的牌，结算后重算预算"))
        }
        CardTactic::Draw if !imminent && can_draw => (70, Some("手牌有空位，抽牌后重新规划")),
        _ => (0, None),
    }
}

/// The visual module never labels an unknown icon as a skill. A skill here
/// means a play on the battle field, not a click on the EGO sidebar.
/// Non-executable single-frame advice. Sending still requires a fresh
/// confirmed frame and all state-machine guardrails.
pub fn plan(view: &CombatView, cfg: CombatConfig) -> Plan {
    let Some(end) = view.end_turn else {
        return Plan::Wait("等待回合操作区出现");
    };
    if view.enemy_counts.contains(&Some(0)) {
        return Plan::Wait("等待敌方当前行动结束");
    }
    let (Some(ap), Some(size)) = (view.ap, view.hand_count) else {
        return Plan::Wait("等待行动点和手牌数读清");
    };
    if ap as usize > MAX_AP
        || usize::from(size) > view.hand.len()
        || view.signature == 0
        || view.hand.iter().skip(size.into()).any(Option::is_some)
    {
        return Plan::Wait("手牌区尚未稳定");
    }
    let mut best = [Set::default(); MAX_AP + 1];
    let mut all_costs_known = true;
    let mut may_be_playable = false;
    let target = choose_target(view, cfg.target);
    // A zero-cost setup still advances enemy intent. Apply the temporary
    // priority while selecting the affordable set, not only after it has
    // already dropped the attack from consideration.
    let imminent = view
        .enemies
        .iter()
        .zip(view.enemy_counts)
        .any(|(point, count)| point.is_some() && count == Some(1));
    let priority = if matches!(cfg.priority, Priority::Balanced | Priority::Tactical) && imminent {
        Priority::Attack
    } else {
        cfg.priority
    };
    let tactic = |index| {
        if cfg.priority == Priority::Tactical {
            tactical_bonus(view, index, imminent)
        } else {
            (0, None)
        }
    };
    for (i, slot) in view.hand.iter().take(size.into()).enumerate() {
        let Some(card) = slot.as_ref().filter(|c| valid_hand_position(c)) else {
            all_costs_known = false;
            continue;
        };
        if card.kind == CardKind::Status {
            continue;
        }
        let Some(cost) = card.cost.filter(|c| usize::from(*c) <= MAX_AP) else {
            all_costs_known = false;
            continue;
        };
        if cost > ap || card.point.0[1] >= 645 {
            continue;
        }
        may_be_playable = true;
        if card.kind == CardKind::Unknown || card.identity == 0 || target.is_none() {
            continue;
        }
        // A small AP-use bonus breaks ties without privileging one costly card
        // over a full affordable combination. No invented damage/HP estimates.
        let value = weight(card.kind, priority) + u16::from(cost) * 4 + tactic(i).0;
        for b in (usize::from(cost)..=usize::from(ap)).rev() {
            let prior = best[b - usize::from(cost)];
            if prior.score + value > best[b].score {
                best[b] = Set {
                    score: prior.score + value,
                    slots: prior.slots | (1 << i),
                };
            }
        }
    }
    let chosen = best[usize::from(ap)].slots;
    if chosen == 0 {
        if !all_costs_known {
            return Plan::Wait("手牌或费用未读全，不结束回合");
        }
        if may_be_playable {
            return Plan::Wait("有可用手牌，等待卡牌类别和敌方位置确认");
        }
        if !cfg.auto_end_turn {
            return Plan::Wait("无可用手牌，已关闭自动结束回合");
        }
        if !(1100..=1250).contains(&end.0[0]) || !(540..=695).contains(&end.0[1]) {
            return Plan::Wait("结束回合按钮位置未核实");
        }
        return Plan::End(end);
    }
    let selected = view
        .hand
        .iter()
        .enumerate()
        .filter(|(i, _)| chosen & (1 << i) != 0)
        .filter_map(|(i, c)| Some((i, c.as_ref()?, c.as_ref()?.cost?)))
        .max_by_key(|(i, card, cost)| {
            (
                tactic(*i).0,
                match priority {
                    Priority::Attack => card.kind == CardKind::Attack,
                    Priority::Skill => matches!(card.kind, CardKind::Skill | CardKind::Power),
                    Priority::Balanced | Priority::Tactical => *cost == 0,
                },
                card.kind == CardKind::Power,
                std::cmp::Reverse(*cost),
                std::cmp::Reverse(*i),
            )
        });
    if let (Some((index, _, cost)), Some(target)) = (selected, target) {
        let budget = view
            .hand
            .iter()
            .enumerate()
            .filter(|(i, _)| chosen & (1 << i) != 0)
            .filter_map(|(_, card)| card.as_ref()?.cost)
            .sum();
        Plan::Play {
            index,
            target,
            cost,
            budget,
            count: chosen.count_ones() as u8,
            tactic_reason: tactic(index).1,
        }
    } else {
        Plan::Wait("未找到可核实的出牌目标")
    }
}

pub(super) fn choice(view: &CombatView, priority: Priority) -> Option<(usize, LogicalPoint)> {
    view.choices
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.map(|c| (i, c)))
        .filter(|(_, card)| card.point.in_bounds() && (150..=560).contains(&card.point.0[1]))
        .max_by_key(|(i, card)| {
            (
                weight(card.kind, priority),
                std::cmp::Reverse(card.cost.unwrap_or(u8::MAX)),
                std::cmp::Reverse(*i),
            )
        })
        .map(|(i, card)| (i, card.point))
}
