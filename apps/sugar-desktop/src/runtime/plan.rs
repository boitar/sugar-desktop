//! Project the same compiled goals for the offline preview, live console and profile preview.
use serde::Serialize;
use serde_json::{Value, json};
use sugar_core::{
    GearSlot, GoalActor, GoalLedger,
    round::Round,
    seasons::Season,
    settings::{SettingsCatalog, SugarSettings},
    strategy::BuildPlan,
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalRow {
    label: String,
    kind: String,
    category: &'static str,
    required: bool,
    total: u32,
    remaining: Option<u32>,
    acquired: Option<u32>,
    unavailable: bool,
    owned: Option<String>,
}

pub(super) fn goal_rows(ledger: &GoalLedger) -> Vec<GoalRow> {
    let mut rows: Vec<_> = ledger
        .progress_rows()
        .into_iter()
        .map(|row| GoalRow {
            category: row.category(),
            kind: format!("{:?}", row.kind),
            label: row.label,
            required: row.required,
            total: row.total,
            remaining: row.remaining,
            acquired: row.remaining.map(|n| row.total.saturating_sub(n)),
            unavailable: row.unavailable,
            owned: row.owned,
        })
        .collect();
    rows.sort_by_key(|row| (!row.required, row.remaining == Some(0)));
    rows
}

#[derive(Clone, Debug, Serialize)]
struct Upgrade {
    slot: &'static str,
    current: String,
    target: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanView {
    season: &'static str,
    map: Option<String>,
    actor: &'static str,
    full_flow: bool,
    focus: String,
    next: String,
    reason: String,
    upgrades: Vec<Upgrade>,
}

impl PlanView {
    pub(super) fn from_live(plan: &BuildPlan, ledger: &GoalLedger) -> Self {
        let season = match plan.season {
            Season::Unspecified => "常规",
            Season::S1 => "S1",
            Season::S3 => "S3",
            Season::S4 => "S4",
            Season::S5 => "S5",
        };
        Self {
            season,
            map: plan.map.clone(),
            actor: match ledger.actor() {
                GoalActor::Top => "上位",
                GoalActor::Middle => "中位",
                GoalActor::Bottom => "下位",
            },
            full_flow: ledger.full_flow(),
            focus: plan.focus.clone(),
            next: plan.next.clone(),
            reason: plan.reason.clone(),
            upgrades: plan
                .upgrades
                .iter()
                .map(|upgrade| Upgrade {
                    slot: match upgrade.slot {
                        GearSlot::Weapon => "武器",
                        GearSlot::Armor => "防具",
                        GearSlot::Accessory => "饰品",
                    },
                    current: upgrade.current.clone(),
                    target: upgrade.target.clone(),
                })
                .collect(),
        }
    }
}

pub(crate) fn preview(
    settings: &SugarSettings,
    catalog: &SettingsCatalog<'_>,
) -> Result<Value, String> {
    let compiled = settings
        .compile(catalog, false)
        .map_err(|error| error.to_string())?;
    let round = Round::new(
        compiled.engine,
        compiled.round,
        GoalLedger::new(compiled.goals),
        0,
    );
    let plan = BuildPlan::from_round(&round);
    let quotas = round.goals.configured_quotas();
    Ok(json!({
        "goals": goal_rows(&round.goals),
        "plan": PlanView::from_live(&plan, &round.goals),
        "quotas": {"remove": quotas.remove, "copy": quotas.copy},
        "saveCleared": round.config.common.save_cleared_runs,
        "continueAfterGoal": round.config.entry.continue_after_goal,
    }))
}
