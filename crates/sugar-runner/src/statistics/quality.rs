//! End-of-run evidence only. Drop counts include items subsequently replaced.
use super::{
    Arc, Deserialize, GoalKind, GoalLedger, PAGE_SIZE, Round, RoundGoal, RoundRecord, RoundResult,
    Season, Serialize, StorageResult,
};
use serde_json::{Value, json};
use sugar_core::{
    GearSlot, GoalActor, GoalName, GoalStatus, MaskSlot, MemoryIdentity, season_s4::DesireTarget,
};

const COMPARE_SIZE: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Evidence {
    plan: Value,
    equipment: Vec<Wear>,
    mask: Option<String>,
    marks: Vec<String>,
    verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Wear {
    slot: String,
    name: Option<String>,
    tier: Option<usize>,
    mark: Option<String>,
}

fn slot_name(slot: GearSlot) -> &'static str {
    match slot {
        GearSlot::Weapon => "武器",
        GearSlot::Armor => "防具",
        GearSlot::Accessory => "饰品",
    }
}

fn names(values: &[GoalName]) -> Vec<&str> {
    values.iter().map(GoalName::as_str).collect()
}

impl Evidence {
    pub(super) fn capture(round: &Round, ledger: &GoalLedger, storage: StorageResult) -> Self {
        // Keep ordered alternatives and exact quotas from the original plan,
        // even when wearing a mythic has removed an alternative this round.
        let targets = ledger
            .configured_goals()
            .map(|(kind, goal)| {
                let category = match kind {
                    GoalKind::Gear(slot) => slot_name(slot),
                    _ => super::category(kind),
                };
                let identity = match goal.memory_identity() {
                    MemoryIdentity::Unrestricted => Value::Null,
                    MemoryIdentity::Target => json!("target"),
                    MemoryIdentity::AnyOf(cards) => json!(names(cards)),
                };
                json!([
                    category,
                    goal.label(),
                    goal.required(),
                    goal.total(),
                    goal.has_priorities(),
                    names(goal.accepted()),
                    (goal.pending() != goal.accepted()).then(|| names(goal.pending())),
                    goal.strict_pending().map(names),
                    identity
                ])
            })
            .collect::<Vec<_>>();
        let actor = match ledger.actor() {
            GoalActor::Top => "top",
            GoalActor::Middle => "middle",
            GoalActor::Bottom => "bottom",
        };
        let desire = if round.config.run_season() == Season::S4 {
            match &round.config.season.s4.target {
                DesireTarget::Types(types) => {
                    json!(types.iter().map(|t| *t as u8).collect::<Vec<_>>())
                }
                DesireTarget::Composition {
                    name,
                    attributes,
                    base_first,
                } => json!([
                    name.as_str(),
                    attributes.iter().map(|t| *t as u8).collect::<Vec<_>>(),
                    base_first
                ]),
                DesireTarget::Named { name, kind } => json!([name.as_str(), *kind as u8]),
                DesireTarget::None => Value::Null,
            }
        } else {
            Value::Null
        };
        let equipment = GearSlot::ALL
            .into_iter()
            .filter_map(|slot| {
                let kind = GoalKind::Gear(slot);
                let item = ledger
                    .configured_goals()
                    .find(|(k, _)| *k == kind)
                    .map(|(_, item)| item);
                let worn = ledger
                    .worn_gear(slot)
                    .filter(|_| ledger.progress_known(kind));
                let mark = ledger
                    .slot_engraving(slot)
                    .filter(|_| ledger.progress_known(GoalKind::Engraving));
                if worn.is_none() && mark.is_none() {
                    return None;
                }
                let tier = worn
                    .and_then(|gear| {
                        item.filter(|goal| goal.has_priorities())?
                            .accepted()
                            .iter()
                            .position(|n| n == &gear.name)
                    })
                    .map(|i| i + 1);
                Some(Wear {
                    slot: slot_name(slot).to_owned(),
                    name: worn.map(|gear| {
                        item.map_or_else(
                            || gear.name.as_str().to_owned(),
                            |goal| goal.display_target(kind, gear.name.as_str()).into_owned(),
                        )
                    }),
                    tier,
                    mark: mark.map(|m| m.as_str().to_owned()),
                })
            })
            .collect();
        Self {
            plan: json!([actor, targets, desire]),
            equipment,
            mask: ledger
                .mask()
                .filter(|_| ledger.progress_known(GoalKind::Mask))
                .map(|m| m.as_str().to_owned()),
            marks: [MaskSlot::First, MaskSlot::Second]
                .into_iter()
                .filter_map(|slot| ledger.mask_engraving(slot))
                .filter(|_| ledger.progress_known(GoalKind::MaskEngraving))
                .map(|m| m.as_str().to_owned())
                .collect(),
            verified: ledger.status() != GoalStatus::Unverified
                && (storage != StorageResult::Qualified
                    || ledger.status() == GoalStatus::Collected)
                && ledger
                    .configured_goals()
                    .all(|(k, _)| ledger.progress_known(k)),
        }
    }
}

// Fewer missing required copies first. Equal benefits stay tied; elapsed time
// and historical receipts never decide which save is better.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Benefits {
    fewer_missing: std::cmp::Reverse<u64>,
    preferred: u64,
    tiers: [u8; 3],
}

fn benefits(row: &RoundRecord, evidence: &Evidence) -> Option<Benefits> {
    if !evidence.verified
        || row.groups.is_empty()
        || row.kept_unverified
        || row.result != RoundResult::Completed
    {
        return None;
    }
    let mut result = Benefits::default();
    for goal in &row.groups {
        let left = goal.remaining?;
        let done = goal.total.checked_sub(left)?;
        if goal.required? {
            result.fewer_missing.0 += u64::from(left);
        } else {
            result.preferred += u64::from(done);
        }
    }
    for item in &evidence.equipment {
        if let Some(tier @ 1..=3) = item.tier {
            result.tiers[tier - 1] += 1;
        }
    }
    Some(result)
}

#[derive(Clone, Debug)]
pub(super) struct Ranking {
    indices: Vec<usize>,
    tied: usize,
    qualified: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comparison {
    best: Save,
    tied: usize,
    qualified: bool,
    count: usize,
    offset: usize,
    page_size: usize,
    others: Vec<Save>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Save {
    number: u64,
    offset: usize,
    mode: String,
    map: Option<String>,
    elapsed_ms: u64,
    storage: Option<StorageResult>,
    groups: Vec<RoundGoal>,
    equipment: Vec<Wear>,
    mask: Option<String>,
    marks: Vec<String>,
}

impl Ranking {
    pub(super) fn new(rounds: &[Arc<RoundRecord>]) -> Option<Self> {
        let latest = rounds
            .iter()
            .rev()
            .find(|r| r.result == RoundResult::Completed && r.storage.is_some())?;
        let plan = &latest.quality.as_ref()?.plan;
        let mut ranked = Vec::new();
        let mut nearest = None;
        let mut has_qualified = false;
        for (index, row) in rounds.iter().enumerate() {
            let Some(evidence) = &row.quality else {
                continue;
            };
            if row.result != RoundResult::Completed
                || row.mode != latest.mode
                || evidence.plan != *plan
            {
                continue;
            }
            has_qualified |= row.storage == Some(StorageResult::Qualified);
            let Some(value) = benefits(row, evidence) else {
                continue;
            };
            match row.storage {
                Some(StorageResult::Qualified) if value.fewer_missing.0 == 0 => {
                    ranked.push((value, index))
                }
                Some(StorageResult::Kept | StorageResult::Discarded)
                    if value.fewer_missing.0 > 0 && nearest.is_none_or(|(old, _)| value > old) =>
                {
                    nearest = Some((value, index))
                }
                _ => {}
            }
        }
        if !has_qualified {
            ranked.push(nearest?);
        }
        ranked.sort_by_key(|(value, _)| std::cmp::Reverse(*value));
        let first = ranked.first()?.0;
        Some(Self {
            tied: ranked.iter().take_while(|(v, _)| *v == first).count(),
            indices: ranked.into_iter().map(|(_, i)| i).collect(),
            qualified: has_qualified,
        })
    }

    pub(super) fn page(&self, rounds: &[Arc<RoundRecord>], offset: usize) -> Comparison {
        let save = |index: usize| {
            let r = &rounds[index];
            let evidence = r.quality.as_ref().expect("ranked save requires evidence");
            Save {
                number: r.number,
                offset: (rounds.len() - 1 - index) / PAGE_SIZE * PAGE_SIZE,
                mode: r.mode.clone(),
                map: r.map.clone(),
                elapsed_ms: r.elapsed_ms,
                storage: r.storage,
                groups: r.groups.clone(),
                equipment: evidence.equipment.clone(),
                mask: evidence.mask.clone(),
                marks: evidence.marks.clone(),
            }
        };
        let count = self.indices.len();
        let offset = if offset < count - 1 { offset } else { 0 };
        Comparison {
            best: save(self.indices[0]),
            qualified: self.qualified,
            tied: self.tied,
            count,
            offset,
            page_size: COMPARE_SIZE,
            others: self
                .indices
                .iter()
                .skip(1 + offset)
                .take(COMPARE_SIZE)
                .map(|&i| save(i))
                .collect(),
        }
    }
}
