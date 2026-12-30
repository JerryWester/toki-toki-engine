//! What fighters do in the short scenes of a quest: the shared actions of
//! `CMN_M_QEA.bac` with their poses and cameras.
//!
//! The scenes themselves are in `data/event/battle/Common/Common.bev`. They
//! name an action from 1300 on, and the game (0x140079d8c) adds 28000 to it,
//! which is this file's place in a quest (29300, `MobAction::InitBacSlotTable`
//! in the decomp).

use crate::Result;
use crate::bac::BacFile;
use crate::ean::Ean;

pub const ACTIONS_PATH: &str = "data/chara/CMN/CMN_M_QEA.bac";
pub const POSES_PATH: &str = "data/chara/CMN/MCM.DBA.ean";
pub const CAMERAS_PATH: &str = "data/chara/CMN/MCM.cam.ean";

/// The id of the first action of the file.
pub const FIRST_ACTION: i32 = 29300;
/// The EAN type of the poses and the kind of the cameras in its items.
pub const POSES_TYPE: i16 = 2;
pub const CAMERA_KIND: u16 = 9;

/// Two casts join (scene 14): what the first does and what the second does,
/// whose action has the camera.
pub const JOIN_TWO: [i32; 2] = [FIRST_ACTION + 78, FIRST_ACTION + 77];

/// Somebody powers up (scene 158, a step of the kind 21, which counts from the
/// first action: 0x140077d80).
pub const POWER_UP: i32 = FIRST_ACTION + 706;

#[derive(Debug, Clone)]
pub struct EventMotions {
    pub actions: BacFile,
    pub poses: Ean,
    pub cameras: Ean,
}

impl EventMotions {
    /// Reads some of the actions with what they need. The files have hundreds
    /// of others.
    pub fn parse(actions: &[u8], poses: &[u8], cameras: &[u8], ids: &[i32]) -> Result<Self> {
        let mut actions = BacFile::parse(actions)?;
        for entry in &mut actions.entries {
            if !ids.contains(&(FIRST_ACTION + entry.index as i32)) {
                entry.clear();
            }
        }
        let entries = &actions.entries;
        let has_pose = |clip: usize| {
            let mut items = entries.iter().flat_map(|e| e.animations());
            items.any(|a| a.ean_type == POSES_TYPE && usize::try_from(a.ean_index) == Ok(clip))
        };
        let has_camera = |clip: usize| {
            let mut items = entries.iter().flat_map(|e| e.cameras());
            items.any(|c| c.kind == CAMERA_KIND && usize::from(c.ean_index) == clip)
        };
        Ok(Self {
            poses: Ean::parse_some(poses, has_pose)?,
            cameras: Ean::parse_some(cameras, has_camera)?,
            actions,
        })
    }
}
