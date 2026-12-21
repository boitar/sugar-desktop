//! Combat observations contain evidence only. Unknown controls are not disabled controls.
use crate::LogicalPoint;

/// Enemy positions are sorted by screen x, not by the order they act.
pub const MAX_ENEMIES: usize = 5;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CombatView {
    /// None covers a hidden, locked, obscured or transitioning button.
    pub auto: Option<bool>,
    pub auto_point: Option<LogicalPoint>,
    /// A verified menu strip without a crossed-swords button. Only a
    /// confirmed sortie session may treat this as a manual battle.
    pub manual_toolbar: bool,
    /// A padlock positively identified inside the auto ring. Unlike an empty
    /// toolbar this is evidence of manual control, not an off toggle to tap.
    pub manual_lock: bool,
    pub speed: Option<bool>,
    pub speed_point: Option<LogicalPoint>,
    /// A visible blue check, never the cross shown before declaration.
    pub end_turn: Option<LogicalPoint>,
    pub ap: Option<u8>,
    pub hand_count: Option<u8>,
    /// Left to right. Missing slots have no trustworthy playable position.
    pub hand: [Option<CombatCard>; 10],
    /// Independently verified group-start portraits over visible cards.
    /// Absence has no implications for either this card or neighbouring ones.
    pub owner_markers: [Option<LogicalPoint>; 10],
    /// Optional mainland table evidence, indexed by the physical hand slot.
    pub tactics: [CardTactic; 10],
    /// Separate full-size in-battle prompts (keep, activate, task).
    pub choices: [Option<CombatCard>; 4],
    /// Actionable tap for a bottom-hand selection/discard overlay (the enabled
    /// confirm `[✓]` circle, or a hand card / select-all pill while confirm is
    /// still disabled).
    pub choice_tap: Option<LogicalPoint>,
    /// Verified target anchors in screen order, with no synthetic centre fallback.
    pub enemies: [Option<LogicalPoint>; MAX_ENEMIES],
    /// Finite actions before a monster acts. Infinity and unread digits give
    /// no priority. Aligned by index with the verified enemy anchors.
    pub enemy_counts: [Option<u8>; MAX_ENEMIES],
    pub team_vitals: TeamVitals,
    /// Aligned with the verified targets and their countdowns.
    pub enemy_vitals: [EnemyVitals; MAX_ENEMIES],
    /// Zero means no stable board evidence was found.
    pub signature: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BattleHandLabel {
    pub name: Option<String>,
    /// The unique original owner in the local data. This never asserts a
    /// current battle owner for borrowed or copied cards.
    pub catalog_owner: Option<String>,
    /// The independently matched portrait directly above this hand slot.
    pub portrait_owner: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamVitals {
    pub hp: Option<u32>,
    pub max_hp: Option<u32>,
    pub hp_percent: Option<u8>,
    pub shield: Option<u32>,
    /// Only the currently visible status icons. Unknown if the row is obscured.
    pub status_icons: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnemyVitals {
    pub hp: Option<u32>,
    pub hp_percent: Option<u8>,
    pub shield: Option<u32>,
    pub tenacity_percent: Option<u8>,
    pub status_icons: Option<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CombatCard {
    pub point: LogicalPoint,
    pub cost: Option<u8>,
    pub kind: CardKind,
    /// Compact perceptual hash of this card. Zero means unavailable.
    pub identity: u32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CardKind {
    Attack,
    Skill,
    Power,
    /// Unplayable status/curse card (e.g. Wound / 狀態異常 with a ⊘ cost mark).
    Status,
    #[default]
    Unknown,
}

/// A hint affects ranking only. No bonus points, damage or card draw are
/// ever booked based on the printed effect.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardTactic {
    #[default]
    Unknown,
    Heal,
    Shield,
    RecoverAp,
    HealAndRecover,
    Draw,
    AreaAttack,
}

impl CardTactic {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Heal => "治愈",
            Self::Shield => "护盾",
            Self::RecoverAp => "回复行动点",
            Self::HealAndRecover => "治愈并回复行动点",
            Self::Draw => "抽牌",
            Self::AreaAttack => "全体攻击",
        }
    }
}
