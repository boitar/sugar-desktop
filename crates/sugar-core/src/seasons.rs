//! A season supplies its own choices and preferences to the shared round engine.
use crate::{
    ActionSpec, ActionTag, BoardFingerprint, Completion, GoalLedger, LogicalPoint, PageId,
    RuleContext, RuleDecision, TransactionId,
    reward_flow::RewardPlan,
    route_handlers::{RouteConfig, RouteObservation},
    route_map::FloorProgress,
};
use crate::{
    season_s1::{S1, S1Config, S1Evidence},
    season_s3::{S3, S3Config, S3Evidence},
    season_s4::{S4, S4Config, S4Evidence},
    season_s5::{S5, S5Config, S5Evidence},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Season {
    #[default]
    Unspecified,
    S1,
    S3,
    S4,
    S5,
    S6,
}

impl Season {
    pub const fn from_element(element: u8) -> Self {
        match element {
            1 => Self::S1,
            3 => Self::S3,
            4 => Self::S4,
            5 => Self::S5,
            6 => Self::S6,
            _ => Self::Unspecified,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SeasonConfig {
    pub season: Season,
    pub event_season: Season,
    pub farming: bool,
    pub debug: bool,
    pub collecting: bool,
    pub s1: S1Config,
    pub s3: S3Config,
    pub s4: S4Config,
    pub s5: S5Config,
}

impl SeasonConfig {
    pub(crate) fn s1_events(&self) -> bool {
        self.season == Season::S1 || self.event_season == Season::S1
    }

    pub(crate) fn final_shop_takeover(&self) -> bool {
        self.season == Season::S5 && self.s5.pause_qualified_final_shop
    }

    pub(crate) fn desire_preferences(&self) -> bool {
        use crate::season_s4::DesireTarget;
        self.season == Season::S4
            && match &self.s4.target {
                DesireTarget::Types(kinds) => !kinds.is_empty(),
                DesireTarget::Named { .. } | DesireTarget::Composition { .. } => true,
                DesireTarget::None => false,
            }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SeasonOption {
    pub engraving_direct: bool,
    pub engraving_later: bool,
    pub survival_direct: bool,
    pub survival_later: bool,
    pub memory_direct: bool,
    pub memory_later: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct S6Evidence {
    pub dish_bookmark: bool,
    pub gathering_ready: Option<bool>,
    pub save_materials_ready: Option<bool>,
    pub direct_pick: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SeasonEvidence {
    pub s1: S1Evidence,
    pub s3: S3Evidence,
    pub s4: S4Evidence,
    pub s5: S5Evidence,
    pub s6: S6Evidence,
    // Same ordering as the verified EventEvidence options, from their pinned catalog rows.
    pub event: Vec<SeasonOption>,
    pub floor: Option<FloorProgress>,
    pub blocked_transaction: bool,
    pub escaping: bool,
}

impl SeasonEvidence {
    pub fn normalize(&self, mut frame: crate::FrameSnapshot) -> crate::FrameSnapshot {
        if frame.page == PageId::Unknown
            && !frame.flags.network_retry
            && !frame.flags.overlay_incomplete
            && self.s1.expanded_controls_verified
            && self.s1.expanded.is_some()
        {
            frame.page = PageId::ExpandedMap;
            frame.quality = crate::FrameQuality::Known;
            frame.subtype = None;
        }
        if self.s4.foreground_verified
            && matches!(
                frame.page,
                PageId::Unknown | PageId::Notice | PageId::CardRecipient | PageId::DesireReward
            )
            && !frame.flags.network_retry
            && !frame.flags.overlay_incomplete
        {
            frame.page = PageId::DesireReward;
            frame.quality = crate::FrameQuality::Known;
            frame.subtype = None;
            frame.rotation = self.s4.rotation.or(frame.rotation);
        }
        if frame.page == PageId::ExpandedMap {
            frame.rotation = self.s1.expanded_rotation.or(frame.rotation);
        }
        frame.board = self.source_board(frame.page).or(frame.board);
        frame
    }

    pub fn source_board(&self, page: PageId) -> Option<BoardFingerprint> {
        match page {
            PageId::BossChoice => self.s5.source_board(),
            PageId::DesireReward => self.s4.source_board(),
            PageId::ExpandedMap => self.s1.expanded.as_ref().map(|board| board.fingerprint()),
            _ => None,
        }
    }
}

pub trait SeasonPlugin {
    fn configure_route(
        &mut self,
        _ctx: &RuleContext,
        _cfg: &SeasonConfig,
        _ev: &SeasonEvidence,
        _ledger: &GoalLedger,
        _rules: &mut RouteConfig,
        _route: &mut RouteObservation,
    ) {
    }

    fn decide(
        &mut self,
        _ctx: &RuleContext,
        _cfg: &SeasonConfig,
        _ev: &SeasonEvidence,
        _ledger: &GoalLedger,
        _tx: Option<TransactionId>,
    ) -> Option<RewardPlan> {
        None
    }
}

#[derive(Clone, Debug, Default)]
pub struct SeasonState {
    pub s1: S1,
    pub s3: S3,
    pub s4: S4,
    pub s5: S5,
    active: Season,
    s1_events: bool,
}

impl SeasonState {
    fn plugin(&mut self, season: Season) -> Option<&mut dyn SeasonPlugin> {
        match season {
            Season::S1 => Some(&mut self.s1),
            Season::S3 => Some(&mut self.s3),
            Season::S4 => Some(&mut self.s4),
            Season::S5 => Some(&mut self.s5),
            Season::S6 | Season::Unspecified => None,
        }
    }

    pub fn observe(&mut self, ctx: &RuleContext, cfg: &SeasonConfig, ev: &SeasonEvidence) {
        if !ctx.frame.is_complete()
            || ctx.frame.flags.network_retry
            || crate::is_interrupt_page(ctx.frame.page)
        {
            return;
        }
        // S1 events can change independently of the equipped season.
        if self.active != cfg.season || ctx.frame.page == PageId::Formation {
            *self = Self {
                active: cfg.season,
                s1_events: cfg.s1_events(),
                ..Self::default()
            };
        } else if self.s1_events != cfg.s1_events() {
            self.s1 = S1::default();
            self.s1_events = cfg.s1_events();
        }
        if self.s1_events {
            self.s1.observe(ctx, ev);
        }
        if cfg.season == Season::S3 {
            self.s3.observe(ctx, ev);
        }
        // A visible desire receipt must still close even without an active S4 goal.
        self.s4.observe(ctx, ev);
        if cfg.season == Season::S5 {
            self.s5.observe(ctx, ev);
        }
    }

    pub fn configure_route(
        &mut self,
        ctx: &RuleContext,
        cfg: &SeasonConfig,
        ev: &SeasonEvidence,
        ledger: &GoalLedger,
        rules: &mut RouteConfig,
        route: &mut RouteObservation,
    ) {
        if let Some(plugin) = self.plugin(cfg.season) {
            plugin.configure_route(ctx, cfg, ev, ledger, rules, route);
        }
        // Taboo tunnels can belong to the map's event pack rather than the equipped season.
        if cfg.event_season == Season::S1 && cfg.season != Season::S1 {
            self.s1.configure_route(ctx, cfg, ev, ledger, rules, route);
        }
    }

    pub fn decide(
        &mut self,
        ctx: &RuleContext,
        cfg: &SeasonConfig,
        ev: &SeasonEvidence,
        ledger: &GoalLedger,
        tx: Option<TransactionId>,
    ) -> Option<RewardPlan> {
        if !ctx.frame.is_complete() || ctx.frame.flags.network_retry {
            return None;
        }
        match ctx.frame.page {
            PageId::ExpandedMap => return self.s1.decide(ctx, cfg, ev, ledger, tx),
            PageId::DesireReward => return self.s4.decide(ctx, cfg, ev, ledger, tx),
            PageId::S6Overlay => {
                if ev.s6.dish_bookmark {
                    return Some(tap(
                        ActionTag::SimpleRewardConfirm,
                        [1140, 672],
                        Completion::Departed,
                    ));
                }
                if ev.s6.direct_pick {
                    // S6 2-card Ego/Food skill choice ("請選擇功能。"): tap right card directly.
                    return Some(tap(
                        ActionTag::SelectCard,
                        [770, 360],
                        Completion::Departed,
                    ));
                }
                if let Some(ready) = ev.s6.save_materials_ready {
                    return Some(if ready {
                        tap(
                            ActionTag::SimpleRewardConfirm,
                            [1140, 672],
                            Completion::Departed,
                        )
                    } else {
                        // Tap "自動選擇" (Auto Select) at bottom-center; once ingredients are
                        // selected the right "決定" button turns orange.
                        tap(ActionTag::SelectCard, [675, 672], Completion::SamePage)
                    });
                }
                return match ev.s6.gathering_ready {
                    Some(false) => {
                        // Dispatch Support (subtype 3) lists 1-3 clickable enemy icons at y=315..390
                        // that open Enemy Info; tap its upper description area [640, 200] instead.
                        // Gathering Action (subtype 2) has 1-3 art cards where [570, 340] always hits a card.
                        let point = if ctx.frame.subtype == Some(3) {
                            [640, 200]
                        } else {
                            [570, 340]
                        };
                        Some(tap(ActionTag::SelectCard, point, Completion::SamePage))
                    }
                    Some(true) => Some(tap(
                        ActionTag::SimpleRewardConfirm,
                        [1140, 672],
                        Completion::Departed,
                    )),
                    None => None,
                };
            }
            _ => {}
        }
        if ctx.frame.page == PageId::Route
            && cfg.event_season == Season::S1
            && cfg.season != Season::S1
            && let Some(decision) = self.s1.decide(ctx, cfg, ev, ledger, tx)
        {
            return Some(decision);
        }
        self.plugin(cfg.season)?.decide(ctx, cfg, ev, ledger, tx)
    }

    pub fn acknowledge(&mut self, action: ActionTag) {
        self.s4.acknowledge(action);
    }

    pub fn desire_shop_target<'a>(&self, cfg: &'a SeasonConfig) -> Option<&'a crate::GoalName> {
        self.s4.shop_target(cfg)
    }

    pub fn accept_paid_desire(&mut self, ev: &S4Evidence, cfg: &SeasonConfig) {
        self.s4.accept_paid_desire(ev, cfg);
    }
}

pub(crate) fn tap(
    tag: ActionTag,
    point: impl Into<LogicalPoint>,
    completion: Completion,
) -> RewardPlan {
    RewardPlan::plain(
        ActionSpec::input(tag, point, completion).map_or(RuleDecision::Idle, RuleDecision::Offer),
    )
}

pub(crate) fn idle() -> RewardPlan {
    RewardPlan::plain(RuleDecision::Idle)
}
