//! Session-scoped battle telemetry. This never writes a farm record.
use serde::Serialize;
use sugar_core::{
    PauseReason,
    combat::{CombatConfig, CombatPhase, EnemyVitals, Strategy, TaskMode, TeamVitals},
    round::Round,
};

impl crate::RunConfiguration {
    /// Apply the task to a freshly compiled profile. Stand-alone tasks retain
    /// visual resources and the link's route toggle, never storage/exit goals.
    pub fn set_combat(&mut self, config: CombatConfig) -> Result<(), &'static str> {
        config.validate()?;
        if config.mode != TaskMode::Farm {
            use sugar_core::{
                EventQuotas, GoalActor, GoalConfig, GoalLedger, GoalSection, round::RoundConfig,
            };
            let mut independent = RoundConfig::default();
            independent.common.reconnect = self.rules.common.reconnect;
            independent.common.debug = self.rules.common.debug;
            independent
                .routes
                .map
                .route_order
                .clone_from(&self.rules.routes.map.route_order);
            independent.routes.map.general_weights = self.rules.routes.map.general_weights;
            independent.routes.map.full_flow = true;
            independent.routes.event.enabled = true;
            independent.routes.event.smart = true;
            independent.routes.event.declare_battle = true;
            independent.routes.safety.enabled = true;
            independent.routes.shop.enabled = true;
            independent.recipient.enabled = true;
            independent.equipment.enabled = true;
            independent.equipment.supplemental =
                config.is_sortie() || self.rules.equipment.supplemental;
            independent.equipment.allow_mythic_supplemental = config.is_sortie();
            self.rules = independent;
            self.goals = GoalLedger::new(GoalConfig {
                actor: GoalActor::Top,
                section: GoalSection::FullFlow,
                opening_chapter: false,
                linked_s3: false,
                targets: Vec::new(),
                quotas: EventQuotas::default(),
            });
            self.vision.season = None;
        }
        self.rules.combat = config;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BattleReport {
    pub config: CombatConfig,
    pub phase: CombatPhase,
    pub decision: String,
    pub reason: String,
    pub cards_played: u32,
    pub battles: u32,
    pub turns: u32,
    pub elapsed_ms: u64,
    pub sorties: u16,
    pub wins: u16,
    pub ap: Option<u8>,
    pub hand_count: Option<u8>,
    pub auto: Option<bool>,
    pub manual_lock: bool,
    pub team_vitals: TeamVitals,
    pub enemy_vitals: Vec<EnemyVitals>,
    pub enemy_counts: Vec<Option<u8>>,
    pub ep: Option<u8>,
    pub ego_ready: Vec<usize>,
    pub hand: Vec<HandSlot>,
    pub rejected_inputs: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandSlot {
    pub slot: usize,
    pub cost: Option<u8>,
    pub kind: &'static str,
    pub tactic: &'static str,
    pub selected: bool,
    pub name: Option<String>,
    pub catalog_owner: Option<String>,
    pub portrait_owner: Option<String>,
    pub owner_marker: Option<[u16; 2]>,
}

impl BattleReport {
    pub(crate) fn from_round(
        round: &Round,
        elapsed_ms: u64,
        pause: Option<PauseReason>,
    ) -> Option<Self> {
        let config = round.config.combat;
        if config.mode == TaskMode::Farm && config.strategy == Strategy::Game {
            return None;
        }
        let state = &round.combat;
        let view = &state.view;
        let standalone = config.is_sortie() && !state.active();
        let hand = view
            .hand
            .iter()
            .enumerate()
            .filter(|(i, card)| {
                *i < usize::from(view.hand_count.unwrap_or_default()) || card.is_some()
            })
            .map(|(index, card)| HandSlot {
                slot: index + 1,
                cost: card.and_then(|c| c.cost),
                kind: card.map_or("未读", |c| c.kind.label()),
                tactic: view.tactics[index].label(),
                selected: state.selected_slot == Some(index),
                name: state.hand_labels[index].name.clone(),
                catalog_owner: state.hand_labels[index].catalog_owner.clone(),
                portrait_owner: state.hand_labels[index].portrait_owner.clone(),
                owner_marker: view.owner_markers[index].map(|p| p.0),
            })
            .collect();
        let (phase, decision, reason) = if standalone {
            let (phase, label) = match pause {
                Some(PauseReason::SortieComplete) => (CombatPhase::Finished, "出击完成"),
                Some(_) => (CombatPhase::Manual, "已暂停出击"),
                _ => (CombatPhase::Waiting, "独立出击"),
            };
            (phase, label.to_owned(), round.sortie.reason().to_owned())
        } else if pause == Some(PauseReason::BattleTakeover) && state.phase != CombatPhase::Manual {
            (
                CombatPhase::Manual,
                "请手动接管".into(),
                "画面持续未核实，已停止输入".into(),
            )
        } else if config.mode == TaskMode::Assist && !state.active() && pause.is_none() {
            (
                CombatPhase::Waiting,
                "等待战斗".into(),
                "进入战斗后自动出牌".into(),
            )
        } else {
            (state.phase, state.decision.clone(), state.reason.clone())
        };
        Some(Self {
            config,
            phase,
            decision,
            reason,
            elapsed_ms,
            hand,
            cards_played: state.cards_played,
            battles: state.battles,
            turns: state.turns,
            rejected_inputs: state.rejected_inputs,
            sorties: round.sortie.completed(),
            wins: round.sortie.wins(),
            ap: view.ap,
            hand_count: view.hand_count,
            auto: view.auto,
            manual_lock: view.manual_lock,
            team_vitals: view.team_vitals,
            enemy_vitals: view
                .enemies
                .iter()
                .zip(view.enemy_vitals)
                .filter_map(|(point, vitals)| point.map(|_| vitals))
                .collect(),
            enemy_counts: view
                .enemies
                .iter()
                .zip(view.enemy_counts)
                .filter_map(|(point, count)| point.map(|_| count))
                .collect(),
            ep: state.ego.ep,
            ego_ready: state
                .ego
                .slots
                .iter()
                .enumerate()
                .filter_map(|(index, slot)| {
                    (slot.ready == Some(true) && slot.point.is_some()).then_some(index + 1)
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use sugar_core::{
        EngineConfig, EventQuotas, GoalActor, GoalConfig, GoalLedger, GoalSection,
        combat::{CombatConfig, Strategy, TaskMode},
        round::RoundConfig,
    };
    use sugar_vision::Config;

    use crate::RunConfiguration;

    fn sample_config() -> RunConfiguration {
        RunConfiguration {
            engine: EngineConfig::default(),
            rules: RoundConfig::default(),
            goals: GoalLedger::new(GoalConfig {
                actor: GoalActor::Top,
                section: GoalSection::FullFlow,
                opening_chapter: false,
                linked_s3: false,
                targets: Vec::new(),
                quotas: EventQuotas::default(),
            }),
            vision: Config::default(),
        }
    }

    #[test]
    fn sortie_enables_supplemental_and_mythic_equipment_wear() {
        let mut cfg = sample_config();
        assert!(!cfg.rules.equipment.supplemental);
        assert!(!cfg.rules.equipment.allow_mythic_supplemental);
        cfg.set_combat(CombatConfig {
            mode: TaskMode::Sortie,
            strategy: Strategy::Yuki,
            ..Default::default()
        })
        .unwrap();
        assert!(cfg.rules.equipment.enabled);
        assert!(cfg.rules.equipment.supplemental);
        assert!(cfg.rules.equipment.allow_mythic_supplemental);
    }

    #[test]
    fn current_preserves_supplemental_and_keeps_mythic_off() {
        let mut cfg = sample_config();
        cfg.rules.equipment.supplemental = true;
        cfg.set_combat(CombatConfig {
            mode: TaskMode::Current,
            strategy: Strategy::Yuki,
            ..Default::default()
        })
        .unwrap();
        assert!(cfg.rules.equipment.enabled);
        assert!(cfg.rules.equipment.supplemental);
        assert!(!cfg.rules.equipment.allow_mythic_supplemental);
    }
}
