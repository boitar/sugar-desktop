//! Retry checkpoints shared by all chapters and seasonal elements.
use crate::reward_equipment::{GearEvidence, GearIdentity};
use crate::{
    GearSlot, GoalLedger, GoalName, PageId, PageVisit, RuleContext, entry::Chapter,
    reward_equipment::EquipmentConfig, route_map::FloorProgress,
    rules_common::CheckpointObservation, settings::OctopusExit,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct OctopusConfig {
    pub retry_missed_target: bool,
    pub retry_missing_first_floor: bool,
    pub pause_on_target: bool,
    pub exit: OctopusExit,
}

impl OctopusConfig {
    fn safe(self, chapter: Chapter) -> bool {
        match self.exit {
            OctopusExit::Direct => false,
            OctopusExit::Safe => true,
            OctopusExit::ByChapter => chapter == Chapter::Zero,
        }
    }
}

pub(crate) fn is_octopus(name: &GoalName) -> bool {
    matches!(
        name.as_str(),
        "混沌之识" | "乱世之触" | "怪异之壳" | "灾难之像" | "随机之球" | "乱数球体" | "错乱之骰"
    )
}

pub(crate) fn wants_octopus(ledger: &GoalLedger, gear: &EquipmentConfig) -> bool {
    GearSlot::ALL.into_iter().any(|slot| {
        ledger
            .gear_targets(slot)
            .into_iter()
            .any(|name| is_octopus(gear.aliases.get(name).unwrap_or(name)))
    })
}

pub(crate) fn target_octopus_reward(
    reward: &GearEvidence,
    ledger: &GoalLedger,
    config: &EquipmentConfig,
) -> bool {
    let Some(name) = reward
        .name
        .as_ref()
        .filter(|_| reward.identity == GearIdentity::Known)
    else {
        return false;
    };
    let name = config.aliases.get(name).unwrap_or(name);
    is_octopus(name)
        && GearSlot::ALL.into_iter().any(|slot| {
            reward.slot.is_none_or(|read| read == slot)
                && ledger
                    .gear_targets(slot)
                    .iter()
                    .any(|target| config.aliases.get(*target).unwrap_or(target) == name)
        })
}

#[derive(Default)]
pub(crate) struct OctopusRetry {
    boss_shop: Option<bool>,
    waypoint_pending: bool,
    safe_visit: Option<PageVisit>,
    first_floor_checked: bool,
    missing_first_floor: bool,
    triggered_on: Option<(PageVisit, &'static str)>,
}

pub(crate) struct OctopusEvidence {
    pub chapter: Chapter,
    pub floor: Option<FloorProgress>,
    pub reached_second_floor: bool,
    pub before_boss_shop: bool,
    pub first_boss_shop: bool,
    pub prior_page: Option<PageId>,
    pub checkpoint: CheckpointObservation,
    pub waypoint: bool,
    pub wanted: bool,
    pub entered_run: bool,
    pub first_floor_seen: bool,
    pub first_floor_unread: bool,
    pub miss_reason: Option<&'static str>,
    pub blocked: bool,
}

impl OctopusRetry {
    /// A pending miss can be superseded by a later read or by a safe-exit gate.
    /// Expose it to statistics only on the visit that actually requested a retry.
    pub(crate) fn triggered_reason(&self, visit: PageVisit) -> Option<&'static str> {
        self.triggered_on
            .filter(|(at, _)| *at == visit)
            .map(|(_, reason)| reason)
    }

    pub(crate) fn observe(
        &mut self,
        ctx: &RuleContext,
        cfg: OctopusConfig,
        ev: OctopusEvidence,
    ) -> bool {
        self.triggered_on = None;
        if !ev.wanted || !(cfg.retry_missed_target || cfg.retry_missing_first_floor) {
            return false;
        }
        let page = ctx.frame.page;
        self.waypoint_pending |= ev.waypoint;
        if page == PageId::Shop && ev.before_boss_shop {
            self.boss_shop = Some(ev.first_boss_shop || ev.floor == Some(FloorProgress::First));
        }
        let shop_return =
            matches!(page, PageId::Safety | PageId::Route) && ev.prior_page == Some(PageId::Shop);
        let boss_shop = if shop_return {
            self.boss_shop.take()
        } else {
            None
        };
        if ev.prior_page == Some(PageId::Shop) && page != PageId::Shop && !shop_return {
            self.boss_shop = None;
        }
        if ev.entered_run && (boss_shop == Some(true) || ev.reached_second_floor) {
            if !self.first_floor_checked && cfg.retry_missing_first_floor {
                self.missing_first_floor = !ev.first_floor_seen && !ev.first_floor_unread;
            }
            self.first_floor_checked = true;
        }
        let checkpoint = page == PageId::CheckpointNotice
            && matches!(ev.checkpoint, CheckpointObservation::Reached(1 | 3));
        let waypoint_return = page == PageId::Route && std::mem::take(&mut self.waypoint_pending);
        if checkpoint || waypoint_return || boss_shop.is_some() || ev.reached_second_floor {
            self.safe_visit = Some(ctx.visit);
        }
        let safe = cfg.safe(ev.chapter);
        let reason = if self.missing_first_floor {
            Some("首层未遇章鱼")
        } else {
            ev.miss_reason.filter(|_| cfg.retry_missed_target)
        };
        let triggered = !ev.blocked
            && if safe {
                matches!(
                    page,
                    PageId::Route | PageId::Safety | PageId::CheckpointNotice
                ) && self.safe_visit == Some(ctx.visit)
            } else {
                page == PageId::Route
            };
        self.triggered_on = reason
            .filter(|_| triggered)
            .map(|reason| (ctx.visit, reason));
        self.triggered_on.is_some()
    }
}
