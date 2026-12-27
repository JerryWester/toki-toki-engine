//! `#FMP` stage layout parser (`data/stage/<STAGE>.map`).
//!
//! An `#FMP` file defines every placed object in a stage (environment meshes,
//! destructible props, spawn markers, and gates) along with its exact 3×4 world
//! transform and indexed references into the `.nsk`, `.emb`, `.emm`, and `.ema`
//! file tables.

use std::sync::Arc;

use glam::{Mat4, Vec4};

use crate::Result;
use crate::bin_util::*;
use crate::collision::CollisionMesh;

const OBJECT_STRIDE: usize = 0x54;
const ENTITY_STRIDE: usize = 0x38;

/// Resolved visual asset bindings for one entity state (intact, low-LOD, etc.).
#[derive(Debug, Clone)]
pub struct FmpVisual {
    pub name: String,
    pub flags: u32,
    pub nsk: Option<String>,
    pub emb: Option<String>,
    pub emm: Option<String>,
    pub ema: Option<String>,
}

/// One entity attached to an [`FmpObject`]. Entity `0` is the default/intact state.
#[derive(Debug, Clone)]
pub struct FmpEntity {
    pub visual: FmpVisual,
    pub transform: Mat4,
}

/// A placed object instance inside a stage map.
#[derive(Debug, Clone)]
pub struct FmpObject {
    pub name: String,
    pub flags: u32,
    pub transform: Mat4,
    pub entities: Vec<FmpEntity>,
    /// The preset of its action "Play Massive Particles": the confetti, snow,
    /// embers or grass that fill the stage from this object on.
    pub particle_preset: Option<String>,
}

impl FmpObject {
    pub fn position(&self) -> glam::Vec3 {
        self.transform.w_axis.truncate()
    }

    pub fn forward(&self) -> glam::Vec3 {
        self.transform.z_axis.truncate().normalize_or(glam::Vec3::Z)
    }
}

/// Whether an object belongs to the quest system. Quests switch these on, so a
/// normal battle has none of them:
///
/// - `GATE_to_*` and `GBBGATE_to_*`: warp gates between a quest's areas. The
///   game hides every one the current quest does not open (`DBXV2.exe`
///   `0x140268b93`, `0x14026e7c9`).
/// - `GATE_EXP_*`: the way in and out of an expert mission's inner area.
/// - `QUEST_DB_COLLECT`: where a quest's Dragon Balls are handed in
///   (`QuestDBCollectObject`).
/// - `hRISAN_Worm_Hole_*`: floating rocks that some expert missions use as
///   targets, with an HP bar.
pub(crate) fn is_quest_object(name: &str) -> bool {
    ["GATE_", "GBBGATE_", "hRISAN_Worm_Hole_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || name == "QUEST_DB_COLLECT"
}

/// Whether an object is one of the debris chunks (`FragmentsF00_soil00`, ...)
/// that maps stack at the origin. They are templates, not scenery: the game
/// throws copies of them around, such as when a fighter hits the ground
/// (`DBXV2.exe` `0x1402775e0`, `0x140275b10`). `Scatter Fragments*` objects
/// have places of their own and are not templates.
pub(crate) fn is_debris_template(name: &str) -> bool {
    name.starts_with("FragmentsF")
}

/// Decoded `#FMP` map file.
#[derive(Debug, Clone)]
pub struct Fmp {
    pub objects: Vec<FmpObject>,
    pub nsk_paths: Vec<String>,
    pub emb_paths: Vec<String>,
    pub emm_paths: Vec<String>,
    pub ema_paths: Vec<String>,
    /// Solid surfaces. A collision section that cannot be read leaves this
    /// empty, with a warning.
    pub collision: Arc<CollisionMesh>,
}

pub(crate) fn read_mat3x4(d: &[u8], off: usize) -> Result<Mat4> {
    let m = f32s_at::<12>(d, off)?;
    // XV2 EmMatrix uses row-vector convention: p' = x*r0 + y*r1 + z*r2 + r3.
    // In glam column-vector Mat4, each EmMatrix row becomes a column.
    Ok(Mat4::from_cols(
        Vec4::new(m[0], m[1], m[2], 0.0),
        Vec4::new(m[3], m[4], m[5], 0.0),
        Vec4::new(m[6], m[7], m[8], 0.0),
        Vec4::new(m[9], m[10], m[11], 1.0),
    ))
}

fn read_string_table(d: &[u8], count_off: usize, table_off: usize) -> Result<Vec<String>> {
    let count = u32_at(d, count_off)? as usize;
    let offset = u32_at(d, table_off)? as usize;
    if count == 0 || offset == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let s_off = u32_at(d, offset + i * 4)? as usize;
        let raw = cstr_at(d, s_off)?;
        out.push(format!("data/stage/{}", raw.replace('\\', "/")));
    }
    Ok(out)
}

/// The "Preset Name" of the action "Play Massive Particles" in the action list
/// at `list`, if it has one. An action is its name, two more values, and a
/// count and offset of parameters: name, type and value. Type 6 is a string.
fn particle_preset(d: &[u8], list: usize) -> Result<Option<String>> {
    const ACTION_STRIDE: usize = 0x10;
    const PARAMETER_STRIDE: usize = 0x0C;
    const STRING: u32 = 6;

    let offset_at = |at: usize| u32_at(d, at).map(|v| v as usize);
    for i in 0..offset_at(list + 0x08)? {
        let action = offset_at(list + 0x0C)? + i * ACTION_STRIDE;
        if cstr_at(d, offset_at(action)?)? != "Play Massive Particles" {
            continue;
        }
        for j in 0..offset_at(action + 0x08)? {
            let parameter = offset_at(action + 0x0C)? + j * PARAMETER_STRIDE;
            if u32_at(d, parameter + 0x04)? == STRING
                && cstr_at(d, offset_at(parameter)?)? == "Preset Name"
            {
                return cstr_at(d, offset_at(parameter + 0x08)?).map(Some);
            }
        }
    }
    Ok(None)
}

fn resolve_opt(table: &[String], idx: i32) -> Option<String> {
    usize::try_from(idx).ok().and_then(|i| table.get(i).cloned())
}

impl Fmp {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#FMP")?;

        let obj_count = u32_at(d, 0x30)? as usize;
        let obj_offset = u32_at(d, 0x34)? as usize;

        let nsk_paths = read_string_table(d, 0x40, 0x44)?;
        let emb_paths = read_string_table(d, 0x48, 0x4C)?;
        let emm_paths = read_string_table(d, 0x50, 0x54)?;
        let ema_paths = read_string_table(d, 0x58, 0x5C)?;

        let mut objects = Vec::with_capacity(obj_count);
        for i in 0..obj_count {
            let base = obj_offset + i * OBJECT_STRIDE;
            let name = cstr_at(d, u32_at(d, base)? as usize)?;
            let flags = u32_at(d, base + 0x04)?;
            let actions = u32_at(d, base + 0x10)? as usize;
            let entity_count = u32_at(d, base + 0x14)? as usize;
            let entity_offset = u32_at(d, base + 0x18)? as usize;
            let transform = read_mat3x4(d, base + 0x24)?;

            let mut entities = Vec::with_capacity(entity_count);
            if entity_offset != 0 {
                for e in 0..entity_count {
                    let eb = entity_offset + e * ENTITY_STRIDE;
                    let vis_off = u32_at(d, eb)? as usize;
                    let local_transform = read_mat3x4(d, eb + 0x08)?;
                    if vis_off == 0 || vis_off + 0x28 > d.len() {
                        continue;
                    }
                    let vname_off = u32_at(d, vis_off)? as usize;
                    let vname = if vname_off != 0 && vname_off < d.len() {
                        cstr_at(d, vname_off)?
                    } else {
                        String::new()
                    };
                    let vflags = u32_at(d, vis_off + 0x04)?;
                    let nsk_idx = u32_at(d, vis_off + 0x0C)? as i32;
                    let emb_idx = u32_at(d, vis_off + 0x10)? as i32;
                    let emm_idx = u32_at(d, vis_off + 0x14)? as i32;
                    let ema_idx = u32_at(d, vis_off + 0x18)? as i32;

                    entities.push(FmpEntity {
                        visual: FmpVisual {
                            name: vname,
                            flags: vflags,
                            nsk: resolve_opt(&nsk_paths, nsk_idx),
                            emb: resolve_opt(&emb_paths, emb_idx),
                            emm: resolve_opt(&emm_paths, emm_idx),
                            ema: resolve_opt(&ema_paths, ema_idx),
                        },
                        transform: local_transform,
                    });
                }
            }

            objects.push(FmpObject {
                name,
                flags,
                transform,
                entities,
                // Lists that read otherwise belong to objects without particles.
                particle_preset: match actions {
                    0 => None,
                    list => particle_preset(d, list).ok().flatten(),
                },
            });
        }

        let placed = objects.iter().enumerate();
        let collision = CollisionMesh::from_fmp(
            d,
            placed.map(|(i, o): (usize, &FmpObject)| {
                (o.name.as_str(), obj_offset + i * OBJECT_STRIDE, o.transform)
            }),
        )
        .unwrap_or_else(|e| CollisionMesh {
            triangles: Vec::new(),
            warnings: vec![format!("collision: {e}")],
        });

        Ok(Self {
            objects,
            nsk_paths,
            emb_paths,
            emm_paths,
            ema_paths,
            collision: Arc::new(collision),
        })
    }

    pub fn find_object(&self, name: &str) -> Option<&FmpObject> {
        self.objects.iter().find(|o| o.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An action list with one action, "Play Massive Particles", and its strings.
    fn action_list(preset: &str) -> Vec<u8> {
        let names = ["Play Massive Particles", "Category ID", "Preset Name", preset];
        let mut strings = Vec::new();
        let at = names.map(|name| {
            let offset = 0x38 + strings.len() as u32;
            strings.extend(name.bytes().chain([0]));
            offset
        });
        let words = [
            // The list: one action at 0x10.
            [0, 0x4002, 1, 0x10],
            // The action: two parameters at 0x20.
            [at[0], 0x0075_0004, 2, 0x20],
            // A number, then the preset.
            [at[1], 1, 0, at[2]],
            [6, at[3], 0, 0],
        ];
        let mut d: Vec<u8> = words.into_iter().flatten().flat_map(u32::to_le_bytes).collect();
        d.truncate(0x38);
        d.extend(strings);
        d
    }

    #[test]
    fn finds_the_particle_preset_of_an_object() {
        let d = action_list("Snowfall");
        assert_eq!(particle_preset(&d, 0).unwrap().as_deref(), Some("Snowfall"));
        // A list that points outside the file is an error, not a panic.
        assert!(particle_preset(&d[..0x30], 0).is_err());
    }

    #[test]
    fn other_actions_have_no_preset() {
        let mut d = action_list("Snowfall");
        // "Xlay Massive Particles"
        d[0x38] = b'X';
        assert_eq!(particle_preset(&d, 0).unwrap(), None);
    }
}
