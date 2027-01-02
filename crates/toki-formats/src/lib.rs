//! Pure-Rust parsers for Dragon Ball Xenoverse 2 asset formats.
//!
//! This crate intentionally has no GPU or windowing dependencies so it can be
//! reused across native CLI tools, automated tests, and the WASM browser runtime.

pub mod acb;
pub mod acf;
pub mod ai;
pub mod aur;
pub mod avatar;
pub mod bac;
pub mod bcm;
pub mod bcs;
pub mod bdm;
pub mod bin_util;
pub mod body_shape;
pub mod bpe;
pub mod bsa;
pub mod camera;
pub mod camera_scene;
pub mod chara;
pub mod chara_select;
pub mod chara_sound;
pub mod chara_stats;
pub mod character_rules;
pub mod collision;
pub mod combination;
pub mod costume_item;
pub mod cpk;
pub mod crilayla;
pub mod dds;
pub mod dxbc;
pub mod ean;
pub mod ecf;
pub mod eepk;
pub mod ema;
pub mod emb;
pub mod emd;
pub mod emo;
pub mod emp;
pub mod ems;
pub mod emz;
pub mod ers;
pub mod esk;
pub mod etr;
pub mod event_motions;
pub mod event_voice;
pub mod excac;
pub mod fmp;
pub mod game_files;
pub mod havok;
pub mod hci;
pub mod iggy;
pub mod iggytex;
pub mod ki_blast;
pub mod lips;
pub mod menu_camera;
pub mod msg;
pub mod music_list;
pub mod nav;
pub mod owned_dlc;
pub mod png;
pub mod portrait;
pub mod power_up;
pub mod quest;
pub mod result;
pub mod scd;
pub mod sds;
pub mod shader_archive;
pub mod skill;
pub mod soul_text;
pub mod sound_files;
pub mod spm;
pub mod stage;
pub mod stage_list;
pub mod super_soul;
pub mod types;
pub mod utf;
pub mod vibration;
pub mod wgsl_cache;

use thiserror::Error;

/// Unified error type for binary format parsing.
#[derive(Debug, Error)]
pub enum FormatError {
    #[error("unexpected end of data: expected at least {expected} bytes, got {actual}")]
    UnexpectedEof { expected: usize, actual: usize },

    #[error("invalid magic bytes: expected {expected:?}, got {actual:?}")]
    InvalidMagic { expected: [u8; 4], actual: [u8; 4] },

    #[error("unsupported format feature: {0}")]
    Unsupported(&'static str),
}

pub type Result<T> = std::result::Result<T, FormatError>;
