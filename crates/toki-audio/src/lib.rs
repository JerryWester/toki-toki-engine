//! Sound: decodes the game's cue sheets and waves, mixes them, and plays what a
//! battle sounds like. It only reads the simulation and never changes it.

pub mod bank;
pub mod battle;
mod compressor;
pub mod hca;
pub mod lips;
pub mod mixer;
pub mod mob_sound;
pub mod plan;
pub mod talk;
