//! `camera_action_effect.acm`: the close views that the usual battle camera
//! goes to during some moves (`CameraScene` in the game).
//!
//! A tree of 16-byte nodes, by [`Group`] and by who acts, leads to the views
//! of 0x4c bytes. Their offsets are 0 in the file, since the game works them
//! out as it loads it (`DBXV2.exe` 0x1400979c0 picks from them).

use crate::bin_util::*;
use crate::{FormatError, Result};

pub const CAMERA_SCENE_PATH: &str = "data/system/camera_action_effect.acm";

const NODE_SIZE: usize = 0x10;
const NODE_COUNT: usize = 0x08;
const GROUPS: usize = 2;
/// Kinds of action per group. Which is which does not matter: the id says it.
const ACTIONS: usize = 17;
const ACTORS: usize = 3;
const SCENE_SIZE: usize = 0x4c;

/// Whose move brings the view on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    /// The fighter that the camera follows.
    Subject,
    /// The one they are locked on to.
    Target,
    /// The one who holds them, in a throw.
    Holder,
}

/// What [`SceneView::id`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Actions of the character's own BAC file.
    Chara,
    /// Super attacks.
    Super,
}

/// One view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneView {
    /// Only for this character (`char_model_spec.cms`). `None`: for all.
    pub chara: Option<u32>,
    pub actor: Actor,
    pub group: Group,
    /// The number of the super attack, or of the character's action.
    pub id: i32,
    /// The entry of the skill's BAC file. `None`: any.
    pub entry: Option<i32>,
    /// Which way the view is made (`scene_kind`).
    pub kind: i32,
    /// All in frames: the way there, the way back, the time it stays, and
    /// how long after the start of the action it begins.
    pub blend_in: f32,
    pub blend_out: f32,
    /// `None`: until the action changes.
    pub hold: Option<f32>,
    pub delay: f32,
    /// What they are depends on the kind.
    pub params: [f32; 9],
}

/// Kinds of [`SceneView`].
pub mod scene_kind {
    /// Closer or farther on the side the camera is on.
    pub const DISTANCE: i32 = 1;
    /// A fixed place on the body.
    pub const BODY: i32 = 5;
    /// The same, going there around the body.
    pub const BODY_ORBIT: i32 = 6;
    /// Farther away, to show both fighters.
    pub const BOTH: i32 = 7;
    /// As 5 and 6, on the side the camera is on.
    pub const SHOULDER: i32 = 8;
    pub const SHOULDER_ORBIT: i32 = 9;
    /// 1, 5, 6, 8 and 9 on the one who holds the fighter.
    pub const HOLDER_DISTANCE: i32 = 10;
    pub const HOLDER_BODY: i32 = 11;
    pub const HOLDER_BODY_ORBIT: i32 = 12;
    pub const HOLDER_SHOULDER: i32 = 13;
    pub const HOLDER_SHOULDER_ORBIT: i32 = 14;
    /// Over the shoulder, turning to the target within limits.
    pub const SHOULDER_TO_TARGET: i32 = 16;
}

/// The views of the file, in its order.
#[derive(Debug, Clone, Default)]
pub struct CameraScenes {
    pub views: Vec<SceneView>,
}

impl CameraScenes {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#ACM")?;
        let start = u16_at(d, 0x06)? as usize;
        let lists = GROUPS * ACTIONS * ACTORS;
        let first_list = start + (1 + GROUPS + GROUPS * ACTIONS) * NODE_SIZE;
        let mut views = Vec::new();
        let mut o = first_list + lists * NODE_SIZE;
        for list in 0..lists {
            let count = u32_at(d, first_list + list * NODE_SIZE + NODE_COUNT)? as usize;
            check(d, o, count.saturating_mul(SCENE_SIZE))?;
            for _ in 0..count {
                views.push(read_view(d, o)?);
                o += SCENE_SIZE;
            }
        }
        Ok(Self { views })
    }
}

fn read_view(d: &[u8], o: usize) -> Result<SceneView> {
    let [blend_in, blend_out, hold, delay] = f32s_at::<4>(d, o + 0x18)?;
    Ok(SceneView {
        chara: u32::try_from(i32_at(d, o)?).ok(),
        actor: match i32_at(d, o + 0x04)? {
            0 => Actor::Subject,
            1 => Actor::Target,
            2 => Actor::Holder,
            _ => return Err(FormatError::Unsupported("#ACM actor")),
        },
        group: match i32_at(d, o + 0x10)? {
            0 => Group::Chara,
            1 => Group::Super,
            _ => return Err(FormatError::Unsupported("#ACM group")),
        },
        id: i32_at(d, o + 0x08)?,
        entry: Some(i32_at(d, o + 0x0c)?).filter(|&entry| entry >= 0),
        kind: i32_at(d, o + 0x14)?,
        blend_in: blend_in.max(0.0),
        blend_out: blend_out.max(0.0),
        hold: (hold >= 0.0).then_some(hold),
        delay: delay.max(0.0),
        params: f32s_at::<9>(d, o + 0x28)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(counts: &[(usize, u32)], views: &[[u32; 19]]) -> Vec<u8> {
        let mut d = b"#ACM\xfe\xff\x0c\0\0\0\0\0".to_vec();
        let nodes = 1 + GROUPS + GROUPS * ACTIONS;
        d.resize(12 + (nodes + GROUPS * ACTIONS * ACTORS) * NODE_SIZE, 0);
        for &(list, count) in counts {
            let o = 12 + (nodes + list) * NODE_SIZE + NODE_COUNT;
            d[o..o + 4].copy_from_slice(&count.to_le_bytes());
        }
        for word in views.iter().flatten() {
            d.extend(word.to_le_bytes());
        }
        d
    }

    fn view(chara: i32, actor: u32, id: u32, group: u32) -> [u32; 19] {
        let mut v = [0; 19];
        v[..6].copy_from_slice(&[chara as u32, actor, id, u32::MAX, group, 5]);
        v[6] = 8.0f32.to_bits();
        v[8] = (-1.0f32).to_bits();
        v[18] = 3.0f32.to_bits();
        v
    }

    #[test]
    fn reads_the_views_of_all_lists() {
        let d = file(
            &[(0, 1), (52, 2)],
            &[view(7, 2, 601, 0), view(-1, 0, 123, 1), view(-1, 1, 4, 1)],
        );
        let views = CameraScenes::parse(&d).unwrap().views;
        assert_eq!(views.len(), 3);
        assert_eq!((views[0].chara, views[0].group), (Some(7), Group::Chara));
        assert_eq!(views[0].actor, Actor::Holder);
        assert_eq!((views[1].id, views[1].chara), (123, None));
        assert_eq!((views[1].entry, views[1].hold), (None, None));
        assert_eq!((views[1].blend_in, views[1].params[8]), (8.0, 3.0));
        assert!(CameraScenes::parse(&d[..d.len() - 1]).is_err());
    }
}
