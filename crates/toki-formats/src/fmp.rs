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
use crate::collision::{CollisionMesh, LooseBody};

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
    /// Its actions "PLAY EFFECT".
    pub effects: Vec<FmpEffect>,
}

/// An effect that a map object shows for as long as the stage is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FmpEffect {
    pub effect_id: u32,
    /// The stage whose package has the effect, as its id in group 11 of
    /// `vfx_spec.ers`; `None` is the stage of the map.
    pub package: Option<u16>,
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

/// A rock that the game throws copies of around ([`is_debris_template`]).
#[derive(Debug, Clone)]
pub struct FmpRock {
    /// The ground that it lies on ([`crate::collision::CollisionTriangle::material`]).
    pub ground: u32,
    /// Its size, from 0. Those of 3 and more are only for blows against the ground.
    pub number: usize,
    /// In [`Fmp::objects`].
    pub object: usize,
    pub body: LooseBody,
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
    /// The rocks of each ground. One can be there for more than one ground.
    pub rocks: Vec<FmpRock>,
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

/// The members of the object groups `Fragments_<ground>`. A group that reads otherwise has none.
fn read_rocks(d: &[u8], object_offset: usize) -> Result<Vec<FmpRock>> {
    const GROUP_STRIDE: usize = 0x0C;
    let mut rocks = Vec::new();
    for i in 0..u32_at(d, 0x28)? as usize {
        let group = u32_at(d, 0x2C)? as usize + i * GROUP_STRIDE;
        let name = cstr_at(d, u32_at(d, group)? as usize)?;
        let ground = name.strip_prefix("Fragments_").map(str::parse);
        let Some(Ok(ground)) = ground else {
            continue;
        };
        let members = u32_at(d, group + 8)? as usize;
        for number in 0..u32_at(d, group + 4)? as usize {
            let object = u16_at(d, members + number * 2)? as usize;
            let record = object_offset + object * OBJECT_STRIDE;
            if let Some(body) = LooseBody::of_object(d, record)? {
                rocks.push(FmpRock {
                    ground,
                    number,
                    object,
                    body,
                });
            }
        }
    }
    Ok(rocks)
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

/// What the actions of an object start.
#[derive(Debug, Default, PartialEq)]
struct Actions {
    particle_preset: Option<String>,
    effects: Vec<FmpEffect>,
}

/// Reads the action list at `list`. An action is its name, two more values, and
/// a count and offset of parameters: name, type and value. The value of type 6 is
/// a string, that of type 1 is the offset of a whole number.
fn read_actions(d: &[u8], list: usize) -> Result<Actions> {
    const ACTION_STRIDE: usize = 0x10;
    const PARAMETER_STRIDE: usize = 0x0C;
    const NUMBER: u32 = 1;
    const STRING: u32 = 6;

    let offset_at = |at: usize| u32_at(d, at).map(|v| v as usize);
    let parameter = |action: usize, name: &str, kind: u32| -> Result<Option<usize>> {
        for j in 0..offset_at(action + 0x08)? {
            let parameter = offset_at(action + 0x0C)? + j * PARAMETER_STRIDE;
            if u32_at(d, parameter + 0x04)? == kind && cstr_at(d, offset_at(parameter)?)? == name {
                return offset_at(parameter + 0x08).map(Some);
            }
        }
        Ok(None)
    };
    let mut actions = Actions::default();
    for i in 0..offset_at(list + 0x08)? {
        let action = offset_at(list + 0x0C)? + i * ACTION_STRIDE;
        match cstr_at(d, offset_at(action)?)?.as_str() {
            "Play Massive Particles" if actions.particle_preset.is_none() => {
                if let Some(preset) = parameter(action, "Preset Name", STRING)? {
                    actions.particle_preset = Some(cstr_at(d, preset)?);
                }
            }
            "PLAY EFFECT" => {
                if let Some(id) = parameter(action, "Effect ID", NUMBER)? {
                    let package = match parameter(action, "Group ID", NUMBER)? {
                        // -1 is the stage's own.
                        Some(group) => u16::try_from(u32_at(d, group)?).ok(),
                        None => None,
                    };
                    actions.effects.push(FmpEffect {
                        effect_id: u32_at(d, id)?,
                        package,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(actions)
}

fn resolve_opt(table: &[String], idx: i32) -> Option<String> {
    usize::try_from(idx)
        .ok()
        .and_then(|i| table.get(i).cloned())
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

            // Lists that read otherwise belong to objects without particles or effects.
            let actions = match actions {
                0 => Actions::default(),
                list => read_actions(d, list).unwrap_or_default(),
            };
            objects.push(FmpObject {
                name,
                flags,
                transform,
                entities,
                particle_preset: actions.particle_preset,
                effects: actions.effects,
            });
        }

        let placed = objects.iter().enumerate();
        let mut collision = CollisionMesh::from_fmp(
            d,
            placed.map(|(i, o): (usize, &FmpObject)| {
                (o.name.as_str(), obj_offset + i * OBJECT_STRIDE, o.transform)
            }),
        )
        .unwrap_or_else(|e| CollisionMesh {
            triangles: Vec::new(),
            warnings: vec![format!("collision: {e}")],
        });

        let rocks = read_rocks(d, obj_offset).unwrap_or_else(|e| {
            collision.warnings.push(format!("no loose rocks: {e}"));
            Vec::new()
        });

        Ok(Self {
            objects,
            nsk_paths,
            emb_paths,
            emm_paths,
            ema_paths,
            collision: Arc::new(collision),
            rocks,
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
        let names = [
            "Play Massive Particles",
            "Category ID",
            "Preset Name",
            preset,
        ];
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
        let mut d: Vec<u8> = words
            .into_iter()
            .flatten()
            .flat_map(u32::to_le_bytes)
            .collect();
        d.truncate(0x38);
        d.extend(strings);
        d
    }

    #[test]
    fn finds_the_particle_preset_of_an_object() {
        let d = action_list("Snowfall");
        let actions = read_actions(&d, 0).unwrap();
        assert_eq!(actions.particle_preset.as_deref(), Some("Snowfall"));
        assert_eq!(actions.effects, []);
        // A list that points outside the file is an error, not a panic.
        assert!(read_actions(&d[..0x30], 0).is_err());
    }

    #[test]
    fn other_actions_have_no_preset() {
        let mut d = action_list("Snowfall");
        // "Xlay Massive Particles"
        d[0x38] = b'X';
        assert_eq!(read_actions(&d, 0).unwrap(), Actions::default());
    }

    #[test]
    fn finds_the_effect_of_an_object() {
        let list = |group: u32| {
            let names = b"PLAY EFFECT\0Effect ID\0Group ID\0";
            // The list, its action, two parameters, their two values and the strings.
            let words = [
                [0, 0x4002, 1, 0x10],
                [0x40, 0, 2, 0x20],
                [0x4C, 1, 0x38, 0x56],
                [1, 0x3C, 20, group],
            ];
            let mut d: Vec<u8> = words
                .into_iter()
                .flatten()
                .flat_map(u32::to_le_bytes)
                .collect();
            d.extend(names);
            d
        };
        let effect = |package| FmpEffect {
            effect_id: 20,
            package,
        };
        assert_eq!(
            read_actions(&list(u32::MAX), 0).unwrap().effects,
            [effect(None)]
        );
        assert_eq!(
            read_actions(&list(0), 0).unwrap().effects,
            [effect(Some(0))]
        );
    }
}
