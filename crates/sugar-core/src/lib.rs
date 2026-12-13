//! Pure, deterministic orchestration. Frame evidence and transport results enter as values.
mod engine;
mod frame;
pub mod modal;
pub mod notice;
pub mod octopus;
mod page_loop;
mod policy;

pub use engine::*;
pub use frame::*;
pub use page_loop::PageLoopEvidence;
pub mod opening_neutral;
pub use policy::*;

mod goals;
pub mod route_events;
pub mod route_handlers;
pub mod route_map;
pub mod route_safety;
pub mod route_shop;
pub mod route_survey;
pub mod route_survey_runtime;
pub use goals::*;
pub mod combat;
pub mod round;
pub mod rules_common;
pub mod sortie;

pub mod dice;
pub mod reward_cards;
pub mod reward_flow;

pub mod mask_portrait;
pub mod power_handlers;
pub mod reward_equipment;
pub mod reward_handlers;
pub mod rewards;

pub mod desire_shop;

pub mod entry;

pub mod codex_affixes;
pub mod codex_entry;

pub mod season_s1;
pub mod season_s3;
pub mod season_s4;
pub mod season_s5;
pub mod seasons;
pub mod settings;
pub mod strategy;
