//! What fighters do in the short scenes of a quest: the shared actions of
//! `CMN_M_QEA.bac` with their poses and cameras.
//!
//! The scenes themselves are in `data/event/battle/Common/Common.bev`. They
//! name an action from 1300 on, and the game (0x140079d8c) adds 28000 to it,
//! which is this file's place in a quest (29300, `MobAction::InitBacSlotTable`
//! in the decomp).

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::Result;
use crate::bac::BacFile;
use crate::bin_util::*;
use crate::ean::Ean;

pub const ACTIONS_PATH: &str = "data/chara/CMN/CMN_M_QEA.bac";
pub const POSES_PATH: &str = "data/chara/CMN/MCM.DBA.ean";
pub const SCENES_PATH: &str = "data/event/battle/Common/Common.bev";
pub const CAMERAS_PATH: &str = "data/chara/CMN/MCM.cam.ean";

/// The id of the first action of the file.
pub const FIRST_ACTION: i32 = 29300;
/// The EAN type of the poses and the kind of the cameras in its items.
pub const POSES_TYPE: i16 = 2;
pub const CAMERA_KIND: u16 = 9;

/// The scenes in which two casts join, and three.
pub const JOIN_TWO: i32 = 14;
pub const JOIN_THREE: i32 = 15;

/// One of the scenes. Those of quests give each cast one action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventScene {
    /// At 30 per second.
    pub frames: u32,
    /// The action of each cast, counted as a fighter does. The first action
    /// that has a camera also has the view.
    pub actions: BTreeMap<usize, i32>,
    /// Who transforms (`BattleEventMob_Hensin`): in which frame, and the part
    /// set it puts on.
    pub forms: BTreeMap<usize, (u32, u32)>,
    /// From which frame on somebody is gone (`BattleEventMob_Hide`).
    pub gone: BTreeMap<usize, u32>,
}

impl EventScene {
    /// All scenes of a `.bev` file, by number.
    pub fn parse_all(d: &[u8]) -> Result<BTreeMap<i32, Self>> {
        const SCENE: usize = 0x1C;
        const TRACK: usize = 8;
        const STEP: usize = 0x34;
        /// The track of steps about casts.
        const CASTS: u16 = 0;
        /// Steps that start an action: any, and one of the shared file.
        const ACT: i16 = 0;
        const ACT_SHARED: i16 = 21;
        const HIDE: i16 = 5;
        const TRANSFORM: i16 = 7;
        /// The three stages of Super Saiyan. Others of these numbers stand for
        /// something else (0x140078f20), in no scene that a quest has.
        const PART_SETS: std::ops::RangeInclusive<i32> = 100..=102;
        /// 0x140079d8c
        const FIRST_SHARED: i32 = 1300;

        expect_magic(d, b"#AEV")?;
        let count = u32_at(d, 8)? as usize;
        let start = u32_at(d, 0x0C)? as usize;
        let mut scenes = BTreeMap::new();
        for scene in (start..).step_by(SCENE).take(count) {
            let mut scene_of_casts = Self {
                frames: u32_at(d, scene + 8)?,
                ..Self::default()
            };
            let tracks = u32_at(d, scene + 0x14)? as usize;
            for track in (tracks..)
                .step_by(TRACK)
                .take(u32_at(d, scene + 0x10)? as usize)
            {
                if u16_at(d, track)? != CASTS {
                    continue;
                }
                let steps = u32_at(d, track + 4)? as usize;
                for step in (steps..).step_by(STEP).take(u16_at(d, track + 2)?.into()) {
                    // Some steps have no cast (not in a quest's scenes).
                    let Ok(cast) = usize::try_from(i16_at(d, step + 10)?) else {
                        continue;
                    };
                    let Self {
                        actions,
                        forms,
                        gone,
                        ..
                    } = &mut scene_of_casts;
                    let number = i32::from(i16_at(d, step + 14)?);
                    let frame = u32::from(u16_at(d, step)?);
                    // What it sets is on, or off.
                    let is_on = i32_at(d, step + 0x14)? > 0;
                    let action = match i16_at(d, step + 12)? {
                        ACT if number < FIRST_SHARED => number,
                        ACT => FIRST_ACTION + number - FIRST_SHARED,
                        ACT_SHARED => FIRST_ACTION + number,
                        HIDE => {
                            match is_on {
                                true => gone.remove(&cast),
                                false => gone.insert(cast, frame),
                            };
                            continue;
                        }
                        // On is what it looks like before.
                        TRANSFORM if !is_on && PART_SETS.contains(&number) => {
                            forms.insert(cast, (frame, number as u32));
                            continue;
                        }
                        _ => continue,
                    };
                    actions.entry(cast).or_insert(action);
                }
            }
            scenes.insert(i32_at(d, scene + 4)?, scene_of_casts);
        }
        Ok(scenes)
    }
}

#[derive(Debug, Clone)]
pub struct EventMotions {
    pub actions: BacFile,
    pub poses: Arc<Ean>,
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
            poses: Arc::new(Ean::parse_some(poses, has_pose)?),
            cameras: Ean::parse_some(cameras, has_camera)?,
            actions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_names_the_action_of_each_cast() {
        let mut d = vec![0; 0x200];
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, b"#AEV");
        for (at, value) in [
            (0x08, 1u32),
            (0x0C, 0x10),
            // The scene: number, frames, tracks.
            (0x14, 14),
            (0x18, 125),
            (0x20, 2),
            (0x24, 0x2C),
            // Its tracks: kind and count, steps. The first is about the view.
            (0x2C, 4 | 1 << 16),
            (0x30, 0),
            (0x34, 6 << 16),
            (0x38, 0x40),
        ] {
            put(at, &value.to_le_bytes());
        }
        // Frame, cast, kind, argument and whether it is on, of each step.
        let steps = [
            [0i16, 1, 21, 706, 0],
            [0, 0, 0, 1378, 0],
            [0, 0, 5, 0, 0],
            [5, 0, 5, 0, 1],
            [15, 0, 7, 101, 0],
            [80, 1, 5, 0, 0],
        ];
        for (i, step) in steps.iter().enumerate() {
            for (at, value) in [0, 10, 12, 14, 0x14].iter().zip(step) {
                put(0x40 + i * 0x34 + at, &value.to_le_bytes());
            }
        }
        let scene = EventScene {
            frames: 125,
            actions: BTreeMap::from([(0, FIRST_ACTION + 78), (1, FIRST_ACTION + 706)]),
            forms: BTreeMap::from([(0, (15, 101))]),
            gone: BTreeMap::from([(1, 80)]),
        };
        let scenes = EventScene::parse_all(&d).unwrap();
        assert_eq!(scenes, BTreeMap::from([(14, scene)]));
    }
}
