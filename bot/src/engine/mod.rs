//! Core bot execution engine: `.gbot` model, runner, auto-attack, Maid Remake, and runtime options.

pub mod auto_attack;
pub mod boosts;
pub mod chain_act;
pub mod consumables;
pub mod drop_filter;
pub mod enhance;
pub mod gbot;
#[cfg(test)]
pub(crate) mod gbot_sim;
#[cfg(test)]
mod gbot_sweep_tests;
pub mod maid;
pub mod movement;
pub mod options;
pub mod pace;
pub mod progress;
pub mod relogin;
pub mod run_record;
pub mod script_options;
pub mod runner;
pub mod sense;
pub mod skill_rules;
pub mod smart_combat;
pub mod spend;
pub mod world;
