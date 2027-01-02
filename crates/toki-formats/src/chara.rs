//! Assembles a skinned character costume + idle animation directly from a CPK archive.
//!
//! Uses the same two-phase pattern as [`crate::stage`]:
//! 1. The caller reads the character's `.bcs` ([`CharaFiles::bcs`]), and
//!    [`CharaDef::resolve`] lists the archive paths one of its part sets needs:
//!    skeleton (`.esk`), animations (`.ean`), and costume parts (`.emd`,
//!    `.emm`, `.emb`, `.dyt.emb`, optional `*_scd.esk`).
//! 2. The caller reads those entries in memory (native `CpkReader` or browser
//!    `File.slice()`) and passes them to [`build_character`].

use std::collections::HashMap;
use std::sync::Arc;

use glam::Mat4;

use crate::avatar::{AvatarLook, FormLook, mark_own_look};
use crate::bcs::{
    Bcs, BcsPart, BoneScale, ColorSelector, PartSet, PartType, PhysicsPart, part_flags,
    physics_flags,
};
use crate::camera::{CharaFiles, chara_model_spec};
use crate::cpk::CpkToc;
use crate::dds::{self, DdsImage};
use crate::ean::{Ean, EanClip, SharedEans};
use crate::emb::{Emb, Emm};
use crate::emd::{Emd, TextureAddress};
use crate::esk::Esk;
use crate::scd::Scd;
use crate::skill::{
    AWOKEN_SLOT, CustomSkillFile, FormCharaRef, FormSkillSet, OtherSkills, SkillAsset,
    SkillChanges, SkillDef, SkillNames, SkillOwner, is_created, skill_changes,
};
use crate::{FormatError, Result};

/// The shots that every character has, and their damage.
pub const CMN_BSA_PATH: &str = "data/skill/CMN/CMN.bsa";
pub const CMN_SHOT_BDM_PATH: &str = "data/skill/CMN/CMN_PLAYER.shot.bdm";

/// The animations that every character uses, how tails move meanwhile, and the
/// cameras of these moves.
const CMN_EAN: &str = "data/chara/CMN/CMN.ean";
const CMN_TAIL_EAN: &str = "data/chara/CMN/CMN.tal.ean";
const CMN_CAM_EAN: &str = "data/chara/CMN/CMN.cam.ean";
/// Files that whoever loads several characters needs to read only once.
pub const COMMON_EANS: [&str; 3] = [CMN_EAN, CMN_TAIL_EAN, CMN_CAM_EAN];

const CHARA_ROOT: &str = "data/chara";
/// The root every character and part skeleton has.
const ROOT_BONE: &str = "b_C_Base";

/// One body/clothing/hair mesh of a character costume.
#[derive(Debug, Clone, PartialEq)]
pub struct CharaPartDef {
    /// File stem of the mesh.
    pub name: String,
    /// The costume slot the mesh belongs to.
    pub slot: PartType,
    pub emd: String,
    pub emm: Option<String>,
    pub emb: Option<String>,
    pub dyt_emb: Option<String>,
    /// Entry of `dyt_emb` to use as the toon ramp.
    pub dyt_index: usize,
    /// Own skeleton of a physics part.
    pub scd_esk: Option<String>,
    /// How a physics part swings.
    pub scd: Option<String>,
    /// Body bone a physics part hangs from.
    pub bone: Option<String>,
    /// Slots ([`PartType::mask`]) that hide this slot's `hide_` meshes.
    pub hidden_by: u32,
    /// The entry of `dyt_emb` that a transformation picks, if there is one.
    pub form_dyt: Option<usize>,
    /// Colours for materials, by a part of their names. Later ones win.
    pub tints: Vec<(String, Tint)>,
}

/// The four colours (RGBA) that take the place of a toon ramp's.
pub type Tint = [[f32; 4]; 4];

impl CharaPartDef {
    /// Whether another worn part hides the mesh `name`: names with `hide_` go
    /// when any part hides this slot's materials, and those with
    /// `hide_`...`from_<Slot>` only when the part in that slot does
    /// (`DBXV2.exe` 0x140289ae0).
    fn hides_mesh(&self, name: &str) -> bool {
        const FROM: [(&str, PartType); 5] = [
            ("from_Hair", PartType::Hair),
            ("from_Bust", PartType::Bust),
            ("from_Pants", PartType::Pants),
            ("from_Rist", PartType::Rist),
            ("from_Boots", PartType::Boots),
        ];
        if self.hidden_by == 0 || !name.contains("hide_") {
            return false;
        }
        if !name.contains("from_") {
            return true;
        }
        FROM.iter()
            .any(|(tag, slot)| name.contains(tag) && self.hidden_by & slot.mask() != 0)
    }
}

/// Resolved list of archive files needed to load a character costume.
#[derive(Debug, Clone)]
pub struct CharaDef {
    pub code: String,
    pub costume: u32,
    /// Size the battle camera follows the character by, from the `.bcs`.
    pub view_height: f32,
    /// See [`crate::bcs::Bcs::center_height`].
    pub center_height: f32,
    /// See [`crate::bcs::Bcs::reach`].
    pub reach: f32,
    /// [`crate::bcs::Bcs::race`] and [`crate::bcs::Bcs::gender`].
    pub kin: (u8, u8),
    /// Height and radius of the collision capsule from the `.bcs`, in metres;
    /// 0 when unset.
    pub body_height: f32,
    pub body_radius: f32,
    pub esk: String,
    pub ean: Option<String>,
    /// `{code}_PLAYER.bcm`: the character's battle command tree.
    pub bcm: Option<String>,
    /// `{code}_PLAYER.bac`: the character's actions.
    pub bac: Option<String>,
    /// `CMN/CMN.bac`: actions shared by every character.
    pub cmn_bac: Option<String>,
    /// `CMN/CMN.ean`: the animations `CMN.bac` plays (EAN type 0).
    pub cmn_ean: Option<String>,
    /// `CMN/CMN.tal.ean`: how tails move while a clip without a tail plays
    /// (EAN type 9).
    pub tail_ean: Option<String>,
    /// How the face moves (EAN type 10), and the forehead of characters that
    /// have it apart (type 11). Parts of a costume can bring their own, as
    /// those of created characters do.
    pub face_eans: [Option<String>; 2],
    /// [`crate::bcs::BcsPart::eye_scale`] of the eyes.
    pub eye_scale: [f32; 2],
    /// [`Self::face_eans`] where the parts bring none.
    pub usual_face_eans: [Option<String>; 2],
    /// `{code}_PLAYER.bdm`: what the character's hitboxes do (BDM bank 1).
    pub bdm: Option<String>,
    /// `CMN/CMN.bdm`: the same for shared hitboxes (BDM bank 0).
    pub cmn_bdm: Option<String>,
    /// The shots that every character has, ki blasts mostly, and their damage.
    pub cmn_bsa: Option<String>,
    pub cmn_shot_bdm: Option<String>,
    /// `{code}.cam.ean`: the cameras of the character's own moves.
    pub cam_ean: Option<String>,
    /// `CMN/CMN.cam.ean`: cameras every character's moves use.
    pub cmn_cam_ean: Option<String>,
    /// The `.bai`: how a computer plays the character.
    pub bai: Option<String>,
    /// The skills of the costume, by slot. [`Self::resolve`] leaves them empty;
    /// [`crate::skill::CustomSkillFile::resolve`] lists them.
    pub skills: [Option<SkillDef>; crate::skill::SLOT_COUNT],
    pub parts: Vec<CharaPartDef>,
    /// What the parts were made from.
    pub part_set: PartSet,
    /// The look of a created character.
    pub avatar: Option<AvatarLook>,
    /// Bones that this body has larger or smaller.
    pub body: Vec<BoneScale>,
    /// What the character looks like in the transformations of its skills, by
    /// the part set. These only have files that differ from the costume's, and
    /// the skeleton.
    pub forms: Vec<(u32, CharaDef)>,
    /// Part sets that a quest puts on it without a skill, with the kind of that
    /// transformation. [`Self::add_skills`] adds them to `forms`.
    pub quest_forms: Vec<(u32, i16)>,
    /// The other characters that its awoken skill turns it into, by the stage
    /// ([`Self::add_form_chara`]).
    pub form_charas: Vec<(i16, CharaDef)>,
    /// The skills that it has instead of its own while its awoken skill has it
    /// transformed.
    pub form_skills: SkillChanges<SkillDef>,
    /// Which of its skill sets the skills are from.
    pub preset: i16,
}

impl CharaDef {
    /// Lists the files of part set `costume` of the character's `.bcs`.
    ///
    /// Returns `None` when the character or the part set does not exist.
    pub fn resolve(
        toc: &CpkToc,
        code: &str,
        files: CharaFiles,
        costume: u32,
        bcs: &Bcs,
    ) -> Option<Self> {
        let set = bcs.part_set(costume)?.clone();
        Self::resolve_set(toc, code, files, costume, set, bcs)
    }

    /// Lists the files of a created character. Its body counts as the costume,
    /// by which the game has its stats.
    pub fn resolve_avatar(
        toc: &CpkToc,
        code: &str,
        files: CharaFiles,
        look: &AvatarLook,
        bcs: &Bcs,
    ) -> Option<Self> {
        let set = look.part_set(bcs);
        let def = Self::resolve_set(toc, code, files, look.body, set, bcs)?;
        Some(Self {
            avatar: Some(look.clone()),
            body: body(bcs, look.body),
            ..def
        })
    }

    fn resolve_set(
        toc: &CpkToc,
        code: &str,
        files: CharaFiles,
        costume: u32,
        set: PartSet,
        bcs: &Bcs,
    ) -> Option<Self> {
        let exists = |p: &str| toc.find(p).is_some();

        // Every costume shares the skeleton numbered 000.
        let CharaFiles {
            esk,
            ean,
            face_ean,
            forehead_ean,
            cam_ean,
            bac,
            bcm,
            bdm,
            bai,
            ..
        } = files;
        if !exists(&esk) {
            return None;
        }
        let cmn_bac = format!("{CHARA_ROOT}/CMN/CMN.bac");
        let cmn_ean = CMN_EAN.to_owned();
        let tail_ean = CMN_TAIL_EAN.to_owned();
        let cmn_bdm = format!("{CHARA_ROOT}/CMN/CMN.bdm");
        let cmn_cam_ean = CMN_CAM_EAN.to_owned();

        let parts = resolve_part_set(&set, bcs, &exists);
        let usual_face_eans = [Some(face_ean), forehead_ean].map(|p| p.filter(|p| exists(p)));

        (!parts.is_empty()).then(|| Self {
            code: code.to_owned(),
            costume,
            view_height: bcs.view_height,
            center_height: bcs.center_height,
            reach: bcs.reach,
            kin: (bcs.race, bcs.gender),
            body_height: bcs.body_height,
            body_radius: bcs.body_radius,
            esk,
            ean: exists(&ean).then_some(ean),
            bcm: exists(&bcm).then_some(bcm),
            bac: exists(&bac).then_some(bac),
            cmn_bac: exists(&cmn_bac).then_some(cmn_bac),
            cmn_ean: exists(&cmn_ean).then_some(cmn_ean),
            tail_ean: exists(&tail_ean).then_some(tail_ean),
            face_eans: face_eans(&set, &usual_face_eans, &exists),
            eye_scale: eye_scale(&set),
            usual_face_eans,
            bdm: exists(&bdm).then_some(bdm),
            cmn_bdm: exists(&cmn_bdm).then_some(cmn_bdm),
            cmn_bsa: exists(CMN_BSA_PATH).then(|| CMN_BSA_PATH.to_owned()),
            cmn_shot_bdm: exists(CMN_SHOT_BDM_PATH).then(|| CMN_SHOT_BDM_PATH.to_owned()),
            cam_ean: exists(&cam_ean).then_some(cam_ean),
            cmn_cam_ean: exists(&cmn_cam_ean).then_some(cmn_cam_ean),
            bai: exists(&bai).then_some(bai),
            skills: Default::default(),
            parts,
            part_set: set,
            avatar: None,
            body: Vec::new(),
            forms: Vec::new(),
            quest_forms: Vec::new(),
            form_charas: Vec::new(),
            form_skills: Vec::new(),
            preset: 0,
        })
    }

    /// The character in a transformation that puts on the part set `id`. It
    /// goes over the costume: most only have a new head. `kind` is that of the
    /// transformation, which also changes the colours of created characters.
    fn form(
        &self,
        bcs: &Bcs,
        (id, kind): (u32, i16),
        exists: &dyn Fn(&str) -> bool,
    ) -> Option<Self> {
        let over = bcs.part_set(id);
        let (look, set) = if self.avatar.is_some() {
            let look = FormLook::new(kind, &self.code);
            let set = look.part_set(bcs, &self.part_set, over);
            (look, set)
        } else {
            (FormLook::default(), self.part_set.with(over?))
        };
        let mut parts = resolve_part_set(&set, bcs, exists);
        for part in &mut parts {
            part.form_dyt = look.toon_table;
        }
        (!parts.is_empty()).then(|| Self {
            code: self.code.clone(),
            costume: id,
            view_height: self.view_height,
            center_height: self.center_height,
            reach: self.reach,
            kin: self.kin,
            body_height: self.body_height,
            body_radius: self.body_radius,
            esk: self.esk.clone(),
            face_eans: face_eans(&set, &self.usual_face_eans, exists),
            eye_scale: eye_scale(&set),
            usual_face_eans: self.usual_face_eans.clone(),
            parts,
            part_set: set,
            avatar: self.avatar.clone(),
            body: look
                .body
                .map_or_else(|| self.body.clone(), |id| body(bcs, id)),
            ean: None,
            bcm: None,
            bac: None,
            cmn_bac: None,
            cmn_ean: None,
            tail_ean: None,
            bdm: None,
            cmn_bdm: None,
            cmn_bsa: None,
            cmn_shot_bdm: None,
            cam_ean: None,
            cmn_cam_ean: None,
            bai: None,
            skills: Default::default(),
            forms: Vec::new(),
            quest_forms: Vec::new(),
            form_charas: Vec::new(),
            form_skills: Vec::new(),
            preset: 0,
        })
    }

    /// Adds the files of the costume's skills, but for the `others` that take
    /// the places of its own ([`SkillOwner::others`]), and of the looks that
    /// they can give it. `cms` is
    /// [`crate::camera::CHARA_MODEL_PATH`].
    pub fn add_skills(
        &mut self,
        toc: &CpkToc,
        list: &CustomSkillFile,
        cms: &[u8],
        bcs: &Bcs,
        preset: i16,
        others: &OtherSkills,
    ) -> Result<()> {
        self.preset = preset;
        if let Some(model) = chara_model_spec(cms, &self.code)? {
            let owner = SkillOwner {
                preset,
                others,
                ..SkillOwner::new(model.id, &self.code, self.costume, bcs)
            };
            let exists = |p: &str| toc.find(p).is_some();
            self.skills = list.resolve(cms, &owner, &exists)?;
            let awoken = self.skills[AWOKEN_SLOT].as_ref();
            let set = awoken.and_then(|s| s.spec.transformation?.own_skill_set());
            if let Some(preset) = set {
                let owner = self.form_skill_owner(model.id, preset, bcs);
                let form = list.resolve_form(cms, &owner, &self.skills, &exists)?;
                self.form_skills = skill_changes(&self.skills, form);
            }
            if self.avatar.is_some() {
                for skill in self.skills.iter_mut().flatten() {
                    if let Some(transformation) = &mut skill.spec.transformation {
                        mark_own_look(transformation, &self.code);
                    }
                }
            }
            let skills = self.skills.iter().flatten();
            let transformations = skills.filter_map(|s| s.spec.transformation.as_ref());
            let mut sets: Vec<_> = transformations.flat_map(|t| t.all_part_sets()).collect();
            sets.extend(&self.quest_forms);
            sets.sort_unstable();
            sets.dedup_by_key(|(id, _)| *id);
            let form = |set: (u32, i16)| Some((set.0, self.form(bcs, set, &exists)?));
            self.forms = sets.into_iter().filter_map(form).collect();
        }
        Ok(())
    }

    /// Who the skills of another of its own sets are for: the files are those
    /// made for its body (0x14016dbf0).
    fn form_skill_owner<'a>(&'a self, id: i32, preset: i16, bcs: &Bcs) -> SkillOwner<'a> {
        SkillOwner {
            preset,
            race: self.kin.0,
            gender: self.kin.1,
            // The sets of created characters know no bodies.
            costume: if self.avatar.is_some() {
                0
            } else {
                self.costume
            },
            ..SkillOwner::new(id, &self.code, self.costume, bcs)
        }
    }

    /// The other characters that the awoken skill turns it into, by the stage.
    /// Each has to be added with [`Self::add_form_chara`].
    pub fn form_chara_refs(&self) -> Vec<(i16, FormCharaRef)> {
        let awoken = self.skills[AWOKEN_SLOT].as_ref();
        let transformation = awoken.and_then(|s| s.spec.transformation);
        transformation.map_or_else(Vec::new, |t| t.charas().collect())
    }

    /// Adds what `stage` of the awoken skill turns the character into: `code`
    /// with its own files, `bcs` among them, and the skills that `form` says.
    /// Returns false if the archive lacks it.
    #[allow(clippy::too_many_arguments)]
    pub fn add_form_chara(
        &mut self,
        toc: &CpkToc,
        list: &CustomSkillFile,
        cms: &[u8],
        (stage, form): (i16, FormCharaRef),
        code: &str,
        bcs: &Bcs,
    ) -> Result<bool> {
        let files = CharaFiles::find(cms, code);
        let def = match &self.avatar {
            // It keeps its colours, and has the only body there is.
            Some(look) if is_created(form.chara) => {
                let look = AvatarLook {
                    body: 0,
                    parts: [form.part_set as i32; 10],
                    ..look.clone()
                };
                Self::resolve_avatar(toc, code, files, &look, bcs)
            }
            _ => Self::resolve(toc, code, files, form.part_set, bcs),
        };
        let Some(mut def) = def else {
            return Ok(false);
        };
        let owner = match form.skill_set {
            Some(FormSkillSet::Other(preset)) => Some(SkillOwner {
                preset,
                ..SkillOwner::new(form.chara, code, form.part_set, bcs)
            }),
            Some(FormSkillSet::User(preset)) => chara_model_spec(cms, &self.code)?
                .map(|model| self.form_skill_owner(model.id, preset, bcs)),
            None => None,
        };
        let exists = |p: &str| toc.find(p).is_some();
        def.skills = match owner {
            Some(owner) => list.resolve_form(cms, &owner, &self.skills, &exists)?,
            None => self.skills.clone(),
        };
        self.form_charas.push((stage, def));
        Ok(true)
    }

    /// Unique archive paths to read from the CPK.
    pub fn required_paths(&self) -> Vec<String> {
        let mut out = vec![self.esk.clone()];
        if let Some(ean) = &self.ean {
            out.push(ean.clone());
        }
        for p in [
            &self.bcm,
            &self.bac,
            &self.cmn_bac,
            &self.cmn_ean,
            &self.tail_ean,
            &self.face_eans[0],
            &self.face_eans[1],
            &self.bdm,
            &self.cmn_bdm,
            &self.cmn_bsa,
            &self.cmn_shot_bdm,
            &self.cam_ean,
            &self.cmn_cam_ean,
            &self.bai,
        ]
        .into_iter()
        .flatten()
        {
            out.push(p.clone());
        }
        for p in &self.parts {
            for path in [
                Some(&p.emd),
                p.emm.as_ref(),
                p.emb.as_ref(),
                p.dyt_emb.as_ref(),
                p.scd_esk.as_ref(),
                p.scd.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                if !out.contains(path) {
                    out.push(path.clone());
                }
            }
        }
        for path in self.skill_paths() {
            if !out.contains(&path) {
                out.push(path);
            }
        }
        out
    }

    /// Those of [`Self::required_paths`] that only its skills need, with what
    /// they turn it into.
    pub fn skill_paths(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let form_skills = self.form_skills.iter().filter_map(|(_, s)| s.as_ref());
        let skills = self.skills.iter().flatten().chain(form_skills);
        for p in skills.flat_map(SkillDef::paths) {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
        let forms = self.forms.iter().map(|(_, form)| form);
        let forms = forms.chain(self.form_charas.iter().map(|(_, chara)| chara));
        for path in forms.flat_map(|f| f.required_paths()) {
            if !out.contains(&path) {
                out.push(path);
            }
        }
        out
    }
}

/// `Chara::SyncAnimation`: the animations of a part win over the usual ones.
fn face_eans(
    set: &PartSet,
    usual: &[Option<String>; 2],
    exists: &dyn Fn(&str) -> bool,
) -> [Option<String>; 2] {
    let of = |slot: PartType, usual: &Option<String>| {
        let part = set.part(slot);
        let own = part.and_then(|p| Some(chara_file(&p.code, p.files.ean.as_ref()?) + ".ean"));
        own.filter(|p| exists(p)).or_else(|| usual.clone())
    };
    [
        of(PartType::FaceBase, &usual[0]),
        of(PartType::FaceForehead, &usual[1]),
    ]
}

fn body(bcs: &Bcs, id: u32) -> Vec<BoneScale> {
    bcs.bodies.get(id as usize).cloned().unwrap_or_default()
}

fn eye_scale(set: &PartSet) -> [f32; 2] {
    set.part(PartType::FaceEye)
        .map_or([0.0; 2], |p| p.eye_scale)
}

/// Lists the meshes of a part set and the files each one uses.
///
/// Follows the part loaders in `DBXV2.exe` (body parts 0x14029c130, physics
/// parts 0x14029aef0) and its rules for hidden parts (0x140288930).
fn resolve_part_set(set: &PartSet, bcs: &Bcs, exists: &dyn Fn(&str) -> bool) -> Vec<CharaPartDef> {
    // `CharaResourceBase::vf130` and `vf131`.
    let tint = |s: &ColorSelector| {
        let group = bcs.part_colors.get(usize::from(s.group))?.as_ref()?;
        let mixed = set.mixed.iter().find(|m| m.group == s.group);
        let colors = match mixed {
            Some(mixed) => group.mixed(mixed.rgb),
            None => *group.colors.get(usize::from(s.color))?,
        };
        Some((group.name.clone(), colors))
    };
    // Parts for the accessory slot wait for an accessory; a costume skips them.
    let worn = |p: &&PhysicsPart| p.flags & physics_flags::ACCESSORY == 0;

    let mut out = Vec::new();
    for (slot, part) in set.iter() {
        let hidden_by = set
            .iter()
            .filter(|(other, p)| {
                (*other != slot && p.hide_mats & slot.mask() != 0)
                    || p.physics
                        .iter()
                        .filter(worn)
                        .any(|x| x.hide_mats & slot.mask() != 0)
            })
            .fold(0, |mask, (other, _)| mask | other.mask());
        let hidden = set.iter().any(|(other, p)| {
            (other != slot && p.hide_parts & slot.mask() != 0)
                || p.physics
                    .iter()
                    .filter(worn)
                    .any(|x| x.hide_parts & slot.mask() != 0)
        });

        let colors = part.colors.iter().chain(&set.colors);
        let tints: Vec<_> = colors.filter_map(tint).collect();
        let stems = PartStems::of_part(slot, part);
        if !hidden && let Some(mut def) = stems.mesh_def(slot, part.texture, hidden_by, exists) {
            def.tints = tints.clone();
            out.push(def);
        }
        for x in part.physics.iter().filter(worn) {
            let mut own = PartStems::of_physics(x);
            if x.flags & physics_flags::DYT_FROM_PARENT != 0 && stems.emd.is_some() {
                own.dyt = stems.dyt.clone();
            }
            if let Some(mut def) = own.mesh_def(slot, x.texture, hidden_by, exists) {
                def.scd_esk = Some(format!("{}.esk", own.emd.as_deref().unwrap_or_default()))
                    .filter(|p| exists(p));
                let scd = x.scd.as_deref();
                def.scd = scd
                    .map(|f| format!("{}.scd", chara_file(&x.code, f)))
                    .filter(|p| exists(p));
                def.bone = x.bone.clone();
                def.tints = tints.clone();
                out.push(def);
            }
        }
    }
    out
}

/// Archive paths, without extension, of the files one mesh uses.
struct PartStems {
    emd: Option<String>,
    emm: Option<String>,
    emb: Option<String>,
    dyt: Option<String>,
}

impl PartStems {
    /// An explicit file name wins over the model number.
    fn of_part(slot: PartType, part: &BcsPart) -> Self {
        let code = &part.code;
        let numbered = |n: i16| {
            (n >= 0).then(|| format!("{CHARA_ROOT}/{code}/{code}_{n:03}_{}", slot.file_suffix()))
        };
        let named = |f: &Option<String>| f.as_deref().map(|f| chara_file(code, f));
        let emd = named(&part.files.emd).or_else(|| numbered(part.model));
        let emb = named(&part.files.emb).or_else(|| numbered(part.model2));
        Self {
            emm: named(&part.files.emm).or_else(|| emd.clone()),
            dyt: if part.flags & part_flags::DYT_FROM_TEXTURE != 0 {
                emb.clone()
            } else {
                emd.clone()
            },
            emd,
            emb,
        }
    }

    /// Physics parts are always named; unnamed files share the mesh's name.
    fn of_physics(part: &PhysicsPart) -> Self {
        let named = |f: &Option<String>| f.as_deref().map(|f| chara_file(&part.code, f));
        let emd = named(&part.files.emd);
        let emb = named(&part.files.emb).or_else(|| emd.clone());
        Self {
            emm: named(&part.files.emm).or_else(|| emd.clone()),
            dyt: if part.flags & part_flags::DYT_FROM_TEXTURE != 0 {
                emb.clone()
            } else {
                emd.clone()
            },
            emd,
            emb,
        }
    }

    /// The mesh with whichever of its files exist, or `None` without a mesh.
    fn mesh_def(
        &self,
        slot: PartType,
        texture: i16,
        hidden_by: u32,
        exists: &dyn Fn(&str) -> bool,
    ) -> Option<CharaPartDef> {
        let file = |stem: &Option<String>, ext: &str| {
            stem.as_ref()
                .map(|s| format!("{s}.{ext}"))
                .filter(|p| exists(p))
        };
        let emd = file(&self.emd, "emd")?;
        let name = emd.rsplit('/').next()?.trim_end_matches(".emd").to_owned();
        Some(CharaPartDef {
            name,
            slot,
            emd,
            emm: file(&self.emm, "emm"),
            emb: file(&self.emb, "emb"),
            dyt_emb: file(&self.dyt, "dyt.emb"),
            dyt_index: usize::try_from(texture).unwrap_or(0),
            scd_esk: None,
            scd: None,
            bone: None,
            hidden_by,
            form_dyt: None,
            tints: Vec::new(),
        })
    }
}

/// Resolves a `.bcs` file name against the character's folder. Names may step
/// into another character's folder (`../HUM/HUM_000_Bust`).
fn chara_file(code: &str, name: &str) -> String {
    let mut path = vec!["data", "chara", code];
    for piece in name.split(['/', '\\']) {
        match piece {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            _ => path.push(piece),
        }
    }
    path.join("/")
}

/// Skinned vertex ready for GPU upload (bone indices reference the unified [`CharaAsset::skeleton`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinnedVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub bone_indices: [u32; 4],
    pub bone_weights: [f32; 4],
}

/// A texture the submesh binds to one of the shader's `ImageSampler` slots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaTextureSlot {
    /// Index into [`CharaAsset::textures`].
    pub texture: usize,
    pub address_u: TextureAddress,
    pub address_v: TextureAddress,
}

/// How many `ImageSampler` slots a submesh can fill (`EmMeshGroup::SetTexture`).
pub const TEXTURE_SLOTS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaMaterial {
    /// The submesh's nth texture goes to the shader's `ImageSampler<n>`
    /// (`EmMeshGroup::SetTexture`). Slot 1 is the paint / line map of the toon
    /// shaders, slot 2 the light mask of the hair shaders, slot 0 the colour
    /// of the shaders without a toon ramp.
    pub slots: [Option<CharaTextureSlot>; TEXTURE_SLOTS],
    /// UV repeat of each slot.
    pub tiles: [[f32; 2]; TEXTURE_SLOTS],
    /// Index into [`CharaAsset::textures`] for the `DATA000` paint/line/eye
    /// map, for the engine's own shader.
    pub data_tex: Option<usize>,
    /// Index into [`CharaAsset::textures`] for the 128×128 `.dyt.emb` toon ramp.
    pub dyt_tex: Option<usize>,
    /// Palette band (`MatScale1X`, 0..7) selecting the 16px band inside the DYT ramp.
    pub dyt_band: f32,
    /// True for eye shaders (`TOON_UNIF_EYE_*`), which use `DATA000` directly as sclera/iris color.
    pub is_eye: bool,
    pub alpha_blend: bool,
    /// Lighting parameters the `.emm` sets, defaulted like the game's shader drivers.
    pub lighting: CharaLightingParams,
}

/// Per-material lighting parameters, named and defaulted as the game's
/// `Eva::EmShaderDriverParam*` drivers initialize them
/// (`dbxv2_slop_decomp` `src/xgcore/Eva/EmShaderDriverParam.cpp`).
///
/// An `.emm` parameter only overrides the default when the material lists it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaLightingParams {
    /// `MatDifR/G/B`: multiplies the key light's diffuse colour (default 1).
    pub mat_dif: [f32; 3],
    /// `MatSpcR/G/B`: multiplies the key light's specular colour (default 1).
    pub mat_spc: [f32; 3],
    /// `SpcCoeff` (default 1).
    pub spc_coeff: f32,
    /// `SpcPower` (default 8).
    pub spc_power: f32,
    /// `RimCoeff` (default 0: no material rim unless the `.emm` asks for one).
    pub rim_coeff: f32,
    /// `RimPower` (default 8).
    pub rim_power: f32,
}

impl Default for CharaLightingParams {
    fn default() -> Self {
        Self {
            mat_dif: [1.0; 3],
            mat_spc: [1.0; 3],
            spc_coeff: 1.0,
            spc_power: 8.0,
            rim_coeff: 0.0,
            rim_power: 8.0,
        }
    }
}

impl CharaLightingParams {
    /// Reads the parameters a material sets over the driver defaults.
    pub fn from_material(mat: Option<&crate::emb::EmmMaterial>) -> Self {
        let mut out = Self::default();
        let Some(mat) = mat else {
            return out;
        };
        let read = |name: &str, dst: &mut f32| {
            if let Some(p) = mat.param(name) {
                *dst = p.as_f32();
            }
        };
        for (i, c) in ["R", "G", "B"].iter().enumerate() {
            read(&format!("MatDif{c}"), &mut out.mat_dif[i]);
            read(&format!("MatSpc{c}"), &mut out.mat_spc[i]);
        }
        read("SpcCoeff", &mut out.spc_coeff);
        read("SpcPower", &mut out.spc_power);
        read("RimCoeff", &mut out.rim_coeff);
        read("RimPower", &mut out.rim_power);
        out
    }
}

#[derive(Debug, Clone)]
pub struct CharaDraw {
    pub name: String,
    pub vertices: Vec<SkinnedVertex>,
    pub indices: Vec<u32>,
    pub material: CharaMaterial,
    /// The `.emm` material as stored: its shader (technique) name and every
    /// parameter, for renderers that run the game's own shaders.
    pub emm: Option<crate::emb::EmmMaterial>,
    /// Colours to have instead of those of the toon ramp.
    pub tint: Option<Tint>,
}

#[derive(Debug, Clone)]
pub struct CharaTexture {
    pub image: DdsImage,
    pub srgb: bool,
    /// For a toon ramp, every table of its `.dyt.emb`: actions can switch to
    /// another ([`crate::bac::BacToonColors`]).
    pub tables: Vec<Option<DdsImage>>,
}

/// A part with bodies that move its bones.
#[derive(Debug, Clone)]
pub struct SwingingPart {
    /// [`CharaPartDef::name`].
    pub name: String,
    /// The bone that it hangs from.
    pub bone: String,
    pub scd: Scd,
}

/// A fully assembled skinned character ready for GPU upload and pose evaluation.
#[derive(Debug, Clone)]
pub struct CharaAsset {
    pub code: String,
    pub costume: u32,
    /// Size the battle camera follows the character by, from the `.bcs`.
    pub view_height: f32,
    /// See [`crate::bcs::Bcs::center_height`].
    pub center_height: f32,
    /// See [`crate::bcs::Bcs::reach`].
    pub reach: f32,
    /// [`crate::bcs::Bcs::race`] and [`crate::bcs::Bcs::gender`].
    pub kin: (u8, u8),
    /// Height and radius of the collision capsule from the `.bcs`, in metres;
    /// 0 when unset.
    pub body_height: f32,
    pub body_radius: f32,
    pub skeleton: Esk,
    pub inv_bind: Vec<Mat4>,
    /// How much larger or smaller than usual its bones are, by their index.
    pub bone_scales: Vec<(usize, [f32; 3])>,
    /// The parts that swing, such as hair and belts.
    pub swinging: Vec<SwingingPart>,
    /// Full character `#EAN` animation bank (all clips indexed by BAC `ean_index`).
    pub ean: Option<Arc<Ean>>,
    /// Parsed `{code}_PLAYER.bcm` command tree.
    pub bcm: Option<crate::bcm::BcmFile>,
    /// Parsed `{code}_PLAYER.bac`.
    pub bac: Option<crate::bac::BacFile>,
    /// Parsed `CMN.bac`.
    pub cmn_bac: Option<crate::bac::BacFile>,
    /// Parsed `CMN.ean`.
    pub cmn_ean: Option<Arc<Ean>>,
    /// Parsed `CMN.tal.ean`.
    pub tail_ean: Option<Arc<Ean>>,
    /// Parsed [`CharaDef::face_eans`].
    pub face_eans: [Option<Arc<Ean>>; 2],
    /// [`CharaDef::eye_scale`].
    pub eye_scale: [f32; 2],
    /// Parsed `{code}_PLAYER.bdm`.
    pub bdm: Option<crate::bdm::BdmFile>,
    /// Parsed `CMN.bdm`.
    pub cmn_bdm: Option<crate::bdm::BdmFile>,
    /// The parsed shots that every character has, and their damage.
    pub cmn_bsa: Option<crate::bsa::BsaFile>,
    pub cmn_shot_bdm: Option<crate::bdm::BdmFile>,
    /// Parsed `{code}.cam.ean` and `CMN.cam.ean` (cameras of moves).
    pub cam_ean: Option<Arc<Ean>>,
    pub cmn_cam_ean: Option<Arc<Ean>>,
    /// What it does in the scenes of a quest.
    pub event_motions: Option<Arc<crate::event_motions::EventMotions>>,
    /// The parsed `.bai`.
    pub bai: Option<crate::ai::AiRules>,
    /// The skills of the costume, by slot.
    pub skills: [Option<SkillAsset>; crate::skill::SLOT_COUNT],
    /// [`CharaDef::forms`].
    pub forms: Vec<(u32, CharaAsset)>,
    /// [`CharaDef::quest_forms`].
    pub quest_forms: Vec<(u32, i16)>,
    /// [`CharaDef::form_charas`].
    pub form_charas: Vec<(i16, CharaAsset)>,
    /// [`CharaDef::form_skills`].
    pub form_skills: SkillChanges<SkillAsset>,
    /// [`CharaDef::preset`].
    pub preset: i16,
    pub draws: Vec<CharaDraw>,
    pub textures: Vec<CharaTexture>,
    pub warnings: Vec<String>,
}

impl CharaAsset {
    /// Gives the skills the names that the game shows.
    pub fn name_skills(&mut self, names: &SkillNames) {
        let form = self.form_skills.iter_mut().filter_map(|(_, s)| s.as_mut());
        for skill in self.skills.iter_mut().flatten().chain(form) {
            skill.title = names.get(&skill.def).map(str::to_owned);
            skill.awoken_names = names.awoken(&skill.def);
        }
        for (_, chara) in &mut self.form_charas {
            chara.name_skills(names);
        }
    }

    pub fn triangle_count(&self) -> usize {
        self.draws.iter().map(|d| d.indices.len() / 3).sum()
    }

    /// Every skill that it can have in a battle as this character.
    pub fn all_skills(&self) -> impl Iterator<Item = &SkillAsset> {
        let form = self.form_skills.iter().filter_map(|(_, s)| s.as_ref());
        self.skills.iter().flatten().chain(form)
    }

    /// The kinds of transformations that its skills have.
    pub fn form_kinds(&self) -> impl Iterator<Item = i16> {
        let skills = self.skills.iter().flatten();
        let transformations = skills.filter_map(|s| s.def.spec.transformation.as_ref());
        let kinds =
            transformations.flat_map(|t| (0..t.stages.max(1)).map(|stage| t.first_kind + stage));
        kinds.chain(self.quest_forms.iter().map(|(_, kind)| *kind))
    }

    /// The part sets that its skills put on, with the kinds of these
    /// transformations.
    pub fn form_part_sets(&self) -> impl Iterator<Item = (u32, i16)> {
        let skills = self.skills.iter().flatten();
        let transformations = skills.filter_map(|s| s.def.spec.transformation.as_ref());
        let sets = transformations.flat_map(|t| t.all_part_sets());
        sets.chain(self.quest_forms.iter().copied())
    }

    /// The character in its costume and in every form.
    pub fn looks(&self) -> impl Iterator<Item = &CharaAsset> {
        let forms = self.forms.iter().map(|(_, form)| form);
        self.characters().chain(forms)
    }

    /// The character and the others that its awoken skill turns it into.
    pub fn characters(&self) -> impl Iterator<Item = &CharaAsset> {
        std::iter::once(self).chain(self.form_charas.iter().map(|(_, chara)| chara))
    }

    /// Puts the skills of `def` in the place of those it has, with what they
    /// turn it into. `files` has those of [`CharaDef::skill_paths`].
    pub fn set_skills<'a>(
        &mut self,
        def: &CharaDef,
        files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    ) -> Result<()> {
        self.set_skills_sharing(def, files, &SharedEans::default())
    }

    /// [`Self::set_skills`] with the animations of [`build_character_sharing`].
    fn set_skills_sharing<'a>(
        &mut self,
        def: &CharaDef,
        files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
        eans: &SharedEans,
    ) -> Result<()> {
        self.skills = std::array::from_fn(|slot| {
            let skill = def.skills[slot].as_ref()?;
            Some(skill.load(files, &mut self.warnings))
        });
        let form_skills = def.form_skills.iter();
        self.form_skills = form_skills
            .map(|(slot, skill)| {
                let skill = skill.as_ref();
                (*slot, skill.map(|s| s.load(files, &mut self.warnings)))
            })
            .collect();
        let forms = def.forms.iter();
        self.forms = forms
            .map(|(set, form)| Ok((*set, build_character_sharing(form, files, eans)?)))
            .collect::<Result<_>>()?;
        let form_charas = def.form_charas.iter();
        self.form_charas = form_charas
            .map(|(stage, chara)| Ok((*stage, build_character_sharing(chara, files, eans)?)))
            .collect::<Result<_>>()?;
        Ok(())
    }

    /// A copy without the model and the character's own animations, for when
    /// only its skills still change.
    pub fn without_model(&mut self) -> Self {
        use std::mem::take;
        let (draws, textures) = (take(&mut self.draws), take(&mut self.textures));
        let eans = [
            &mut self.ean,
            &mut self.cmn_ean,
            &mut self.tail_ean,
            &mut self.cam_ean,
            &mut self.cmn_cam_ean,
        ]
        .map(take);
        let copy = self.clone();
        (self.draws, self.textures) = (draws, textures);
        [
            self.ean,
            self.cmn_ean,
            self.tail_ean,
            self.cam_ean,
            self.cmn_cam_ean,
        ] = eans;
        copy
    }

    /// Convenience accessor for clip `[0]` (`*_BAS_STAND` idle).
    pub fn idle_clip(&self) -> Option<&EanClip> {
        self.ean.as_ref().and_then(|e| e.clip(0))
    }
}

/// Assembles a [`CharaAsset`] from the archive entries listed by [`CharaDef::required_paths`].
pub fn build_character<'a>(
    def: &CharaDef,
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
) -> Result<CharaAsset> {
    build_character_sharing(def, files, &SharedEans::default())
}

/// [`build_character`] for one of several characters, which have the
/// animations in common that `eans` already holds.
pub fn build_character_sharing<'a>(
    def: &CharaDef,
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    eans: &SharedEans,
) -> Result<CharaAsset> {
    let mut warnings = Vec::new();
    let esk_bytes = files(&def.esk).ok_or(FormatError::Unsupported("missing character .esk"))?;
    let mut skeleton = Esk::parse(esk_bytes)?;
    let main_bind_world = skeleton.bind_world_matrices();
    let main_bone_by_name: HashMap<String, usize> = skeleton
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.clone(), i))
        .collect();

    // Merge companion SCD physics skeletons (hair, obi, armor skirts) into the unified
    // skeleton, and record each SCD part's bind-space offset from its local attachment
    // root (e.g. `b_C_Head` at origin in `hair_scd.esk`) into character bind space.
    let mut part_offsets: HashMap<String, Mat4> = HashMap::new();
    // Where the root of each attached part goes: the body bone it hangs from, and the
    // offset for vertices that follow it.
    let mut part_roots: HashMap<String, (u32, Mat4)> = HashMap::new();
    let mut swinging = Vec::new();
    for part in &def.parts {
        if let Some(scd_path) = &part.scd_esk
            && let Some(bytes) = files(scd_path)
        {
            match Esk::parse(bytes) {
                Ok(scd_esk) => {
                    if let Some(&i) = part.bone.as_ref().and_then(|b| main_bone_by_name.get(b)) {
                        let root = scd_esk
                            .bones
                            .iter()
                            .position(|b| b.name == ROOT_BONE)
                            .map_or(Mat4::IDENTITY, |r| scd_esk.bind_world_matrices()[r]);
                        let offset = main_bind_world[i] * root.inverse();
                        part_roots.insert(part.name.clone(), (i as u32, offset));
                        // Scouters and caps share no bone with the body.
                        if !shares_body_bone(&scd_esk, &main_bone_by_name) {
                            continue;
                        }
                    }
                    let offset = compute_scd_bind_offset(
                        &scd_esk,
                        &main_bone_by_name,
                        &main_bind_world,
                        part.bone.as_deref(),
                    );
                    part_offsets.insert(part.name.clone(), offset);
                    skeleton.merge(&scd_esk);
                    if let (Some(path), Some(bone)) = (&part.scd, &part.bone)
                        && let Some(bytes) = files(path)
                    {
                        match Scd::parse(bytes) {
                            Ok(scd) => swinging.push(SwingingPart {
                                name: part.name.clone(),
                                bone: bone.clone(),
                                scd,
                            }),
                            Err(err) => warnings.push(format!("{path}: {err}")),
                        }
                    }
                }
                Err(err) => warnings.push(format!("{scd_path}: {err}")),
            }
        }
    }

    let inv_bind = skeleton.inverse_bind_matrices();
    let bone_by_name: HashMap<String, u32> = skeleton
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.clone(), i as u32))
        .collect();

    // Parse full `{code}.ean` animation bank (all clips + mirror table + embedded skeleton).
    let ean = def.ean.as_deref().and_then(|ean_path| {
        let bytes = files(ean_path)?;
        match eans.parse(ean_path, bytes) {
            Ok(bank) => Some(bank),
            Err(err) => {
                warnings.push(format!("{ean_path}: {err}"));
                None
            }
        }
    });

    let mut textures: Vec<CharaTexture> = Vec::new();
    let mut draws: Vec<CharaDraw> = Vec::new();
    // Physics parts often share their parent's texture files: read each once.
    let mut dyt_cache: HashMap<(&str, usize, Option<usize>), Option<usize>> = HashMap::new();
    let mut emb_cache: HashMap<(&str, u8, bool), Option<usize>> = HashMap::new();

    for part in &def.parts {
        let Some(emd_bytes) = files(&part.emd) else {
            warnings.push(format!("missing {}", part.emd));
            continue;
        };
        let emd = match Emd::parse(emd_bytes) {
            Ok(e) => e,
            Err(err) => {
                warnings.push(format!("{}: {err}", part.emd));
                continue;
            }
        };
        let emm = part
            .emm
            .as_deref()
            .and_then(files)
            .and_then(|b| Emm::parse(b).ok());
        let emb = part
            .emb
            .as_deref()
            .and_then(files)
            .and_then(|b| Emb::parse(b).ok());
        let dyt_emb = part
            .dyt_emb
            .as_deref()
            .and_then(files)
            .and_then(|b| Emb::parse(b).ok());

        // The DYT entry the costume picks (toon color ramp, sRGB).
        let dyt_tex = part.dyt_emb.as_deref().and_then(|path| {
            let key = (path, part.dyt_index, part.form_dyt);
            *dyt_cache.entry(key).or_insert_with(|| {
                let entries = &dyt_emb.as_ref()?.entries;
                let of_form = part.form_dyt.and_then(|i| entries.get(i));
                let entry = of_form
                    .or_else(|| entries.get(part.dyt_index))
                    .or_else(|| {
                        warnings.push(format!("{path}: no entry {}", part.dyt_index));
                        entries.first()
                    })?;
                let image = dds::read_dds(&entry.data).ok()?;
                let tables = entries.iter().map(|e| dds::read_dds(&e.data).ok());
                textures.push(CharaTexture {
                    image,
                    srgb: true,
                    tables: tables.collect(),
                });
                Some(textures.len() - 1)
            })
        });
        if dyt_tex.is_none() {
            warnings.push(format!("{}: no toon ramp", part.name));
        }

        // A part follows its body bone as a whole when it shares no bone with the body,
        // or shares some but none of its vertices use them (Android 15's shades).
        let part_root = part_roots.get(&part.name).copied();
        let lists = emd.submeshes().flat_map(|(_, _, sub)| &sub.triangle_lists);
        let used_bones = lists.flat_map(|list| &list.bone_names);
        let whole = !part_offsets.contains_key(&part.name) || only_root_bone(used_bones);
        let rigid_root = part_root.filter(|_| whole);
        let rigid_bone = rigid_root.map(|(bone, _)| bone);
        let part_offset = rigid_root
            .map(|(_, offset)| offset)
            .or_else(|| part_offsets.get(&part.name).copied())
            .unwrap_or(Mat4::IDENTITY);
        let part_normal_mat = glam::Mat3::from_mat4(part_offset).inverse().transpose();

        // `CharaResourceBase::vf57`: a colour goes to a band of the toon ramp,
        // and so to all materials of the part that use the same band.
        let find = |name: &str| emm.as_ref().and_then(|e| e.find(name));
        let bands = emd.submeshes();
        let bands = bands.filter_map(|(_, _, sub)| find(&sub.name));
        let mut tints: Vec<(f32, Tint)> = Vec::new();
        for mat in bands {
            let named = |(name, _): &&(String, Tint)| mat.name.contains(name.as_str());
            if let Some((_, tint)) = part.tints.iter().rfind(named) {
                tints.push((dyt_band_of(Some(mat)), *tint));
            }
        }

        for (model, mesh, sub) in emd.submeshes() {
            if [&model.name, &mesh.name, &sub.name]
                .into_iter()
                .any(|n| part.hides_mesh(n))
            {
                continue;
            }
            let mat = emm.as_ref().and_then(|e| e.find(&sub.name));
            let shader = mat.map(|m| m.shader.as_str()).unwrap_or("");
            let is_eye = shader.to_ascii_uppercase().contains("EYE");
            let dyt_band = dyt_band_of(mat);
            let lighting = CharaLightingParams::from_material(mat);
            let alpha_blend = mat
                .and_then(|m| m.param("AlphaBlend"))
                .map(|p| p.as_f32() >= 0.5)
                .unwrap_or(false);

            // Eye textures hold direct sRGB sclera/iris colors; body DATA maps hold linear masks.
            let emb_path = part.emb.as_deref().unwrap_or_default();
            let mut texture = |index: u8| {
                *emb_cache
                    .entry((emb_path, index, is_eye))
                    .or_insert_with(|| {
                        emb.as_ref()
                            .and_then(|b| b.entries.get(index as usize))
                            .and_then(|e| dds::read_dds(&e.data).ok())
                            .map(|image| {
                                textures.push(CharaTexture {
                                    image,
                                    srgb: is_eye,
                                    tables: Vec::new(),
                                });
                                textures.len() - 1
                            })
                    })
            };
            let slots = std::array::from_fn(|i| {
                let def = sub.texture_defs.get(i)?;
                Some(CharaTextureSlot {
                    texture: texture(def.texture_index)?,
                    address_u: def.address_u(),
                    address_v: def.address_v(),
                })
            });
            let tiles = std::array::from_fn(|i| {
                sub.texture_defs
                    .get(i)
                    .map_or([1.0; 2], |def| [def.tile_u, def.tile_v])
            });
            let data_def = sub.texture_defs.get(1).or(sub.texture_defs.first());
            let data_tex = texture(data_def.map_or(0, |t| t.texture_index));

            let fallback_bone = rigid_bone
                .or_else(|| bone_by_name.get(&mesh.name).copied())
                .or_else(|| bone_by_name.get(&model.name).copied())
                .unwrap_or(0);

            // Each triangle list carries its own local bone palette; duplicate vertices per
            // triangle list so every vertex directly stores unified skeleton bone indices.
            for tl in &sub.triangle_lists {
                let bone_map: Vec<u32> = tl
                    .bone_names
                    .iter()
                    .map(|name| {
                        // The root of an attached part is never the body's own
                        // (`CharaAttach::Create`).
                        let root = part_root.filter(|_| name == ROOT_BONE);
                        rigid_bone
                            .or(root.map(|(bone, _)| bone))
                            .or_else(|| bone_by_name.get(name).copied())
                            .unwrap_or(fallback_bone)
                    })
                    .collect();

                let mut verts = Vec::new();
                let mut indices = Vec::new();
                let mut remap: HashMap<u32, u32> = HashMap::new();

                for &src_idx in &tl.indices {
                    if (src_idx as usize) >= sub.vertices.len() {
                        continue;
                    }
                    let dst_idx = *remap.entry(src_idx).or_insert_with(|| {
                        let v = &sub.vertices[src_idx as usize];
                        let (bi, bw) = if bone_map.is_empty() {
                            ([fallback_bone, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
                        } else {
                            let mut idx = [0u32; 4];
                            let mut w = v.blend_weights;
                            for k in 0..4 {
                                if w[k] > 0.0 {
                                    idx[k] = bone_map
                                        .get(v.blend_indices[k] as usize)
                                        .copied()
                                        .unwrap_or(fallback_bone);
                                }
                            }
                            let sum: f32 = w.iter().sum();
                            if sum > 1e-4 {
                                for wk in &mut w {
                                    *wk /= sum;
                                }
                            } else {
                                idx[0] = fallback_bone;
                                w = [1.0, 0.0, 0.0, 0.0];
                            }
                            (idx, w)
                        };
                        let id = verts.len() as u32;
                        let pos = part_offset.transform_point3(glam::Vec3::from(v.position));
                        let norm = (part_normal_mat * glam::Vec3::from(v.normal))
                            .normalize_or(glam::Vec3::Y);
                        verts.push(SkinnedVertex {
                            position: pos.into(),
                            normal: norm.into(),
                            uv: v.uv,
                            bone_indices: bi,
                            bone_weights: bw,
                        });
                        id
                    });
                    indices.push(dst_idx);
                }

                let tri_len = indices.len() / 3 * 3;
                if tri_len >= 3 {
                    indices.truncate(tri_len);
                    draws.push(CharaDraw {
                        name: format!("{}/{}", part.name, sub.name),
                        vertices: verts,
                        indices,
                        material: CharaMaterial {
                            slots,
                            tiles,
                            data_tex,
                            dyt_tex,
                            dyt_band,
                            is_eye,
                            alpha_blend,
                            lighting,
                        },
                        emm: mat.cloned(),
                        tint: tints
                            .iter()
                            .rfind(|(band, _)| *band == dyt_band)
                            .map(|(_, tint)| *tint),
                    });
                }
            }
        }
    }

    let bcm = def.bcm.as_deref().and_then(|path| {
        let bytes = files(path)?;
        match crate::bcm::BcmFile::parse(bytes) {
            Ok(bcm) => Some(bcm),
            Err(err) => {
                warnings.push(format!("{path}: {err}"));
                None
            }
        }
    });

    let mut parse_bac = |path: Option<&str>| {
        let path = path?;
        let bytes = files(path)?;
        match crate::bac::BacFile::parse(bytes) {
            Ok(bac) => Some(bac),
            Err(err) => {
                warnings.push(format!("{path}: {err}"));
                None
            }
        }
    };
    let bac = parse_bac(def.bac.as_deref());
    let cmn_bac = parse_bac(def.cmn_bac.as_deref());
    let mut parse_bdm = |path: Option<&str>| {
        let path = path?;
        let bytes = files(path)?;
        match crate::bdm::BdmFile::parse(bytes) {
            Ok(bdm) => Some(bdm),
            Err(err) => {
                warnings.push(format!("{path}: {err}"));
                None
            }
        }
    };
    let bdm = parse_bdm(def.bdm.as_deref());
    let cmn_bdm = parse_bdm(def.cmn_bdm.as_deref());
    let cmn_shot_bdm = parse_bdm(def.cmn_shot_bdm.as_deref());
    let cmn_bsa = def.cmn_bsa.as_deref().and_then(|path| {
        crate::bsa::BsaFile::parse(files(path)?)
            .inspect_err(|err| warnings.push(format!("{path}: {err}")))
            .ok()
    });
    let mut parse_ean = |path: Option<&str>| {
        let path = path?;
        let bytes = files(path)?;
        match eans.parse(path, bytes) {
            Ok(bank) => Some(bank),
            Err(err) => {
                warnings.push(format!("{path}: {err}"));
                None
            }
        }
    };
    let cmn_ean = parse_ean(def.cmn_ean.as_deref());
    let tail_ean = parse_ean(def.tail_ean.as_deref());
    let face_eans = [0, 1].map(|i| parse_ean(def.face_eans[i].as_deref()));
    let cam_ean = parse_ean(def.cam_ean.as_deref());
    let cmn_cam_ean = parse_ean(def.cmn_cam_ean.as_deref());
    let bai = def.bai.as_deref().and_then(|path| {
        crate::ai::AiRules::parse(files(path)?)
            .inspect_err(|err| warnings.push(format!("{path}: {err}")))
            .ok()
    });
    let bone = |name: &String| bone_by_name.get(name).map(|i| *i as usize);
    let bone_scales = def
        .body
        .iter()
        .filter_map(|b| Some((bone(&b.bone)?, b.scale)));
    let bone_scales = bone_scales.collect();

    let mut asset = CharaAsset {
        bone_scales,
        swinging,
        forms: Vec::new(),
        quest_forms: def.quest_forms.clone(),
        form_charas: Vec::new(),
        form_skills: Vec::new(),
        preset: def.preset,
        code: def.code.clone(),
        costume: def.costume,
        view_height: def.view_height,
        center_height: def.center_height,
        reach: def.reach,
        kin: def.kin,
        body_height: def.body_height,
        body_radius: def.body_radius,
        skeleton,
        inv_bind,
        ean,
        bcm,
        bac,
        cmn_bac,
        cmn_ean,
        tail_ean,
        face_eans,
        eye_scale: def.eye_scale,
        bdm,
        cmn_bdm,
        cmn_bsa,
        cmn_shot_bdm,
        cam_ean,
        cmn_cam_ean,
        event_motions: None,
        bai,
        skills: Default::default(),
        draws,
        textures,
        warnings,
    };
    asset.set_skills_sharing(def, files, eans)?;
    Ok(asset)
}

/// Palette band (`MatScale1X`, 0..7) of a material.
fn dyt_band_of(mat: Option<&crate::emb::EmmMaterial>) -> f32 {
    let band = mat.and_then(|m| m.param("MatScale1X"));
    band.map_or(0.0, |p| p.as_f32())
}

/// Whether a part's own skeleton has bones of the body other than the root.
fn shares_body_bone(part_esk: &Esk, main_by_name: &HashMap<String, usize>) -> bool {
    part_esk.bones.iter().any(|b| {
        b.name.starts_with("b_") && b.name != ROOT_BONE && main_by_name.contains_key(&b.name)
    })
}

/// Whether a mesh whose vertices use these bones only follows the root of its skeleton.
fn only_root_bone<'a>(bones: impl IntoIterator<Item = &'a String>) -> bool {
    let mut bones = bones.into_iter().peekable();
    bones.peek().is_some() && bones.all(|name| name == ROOT_BONE)
}

/// Computes the rigid transform mapping an SCD part's local bind space (where e.g.
/// `b_C_Head` sits at the origin in `hair_scd.esk`) into the main skeleton's bind space.
fn compute_scd_bind_offset(
    scd_esk: &Esk,
    main_by_name: &HashMap<String, usize>,
    main_bind_world: &[Mat4],
    bone: Option<&str>,
) -> Mat4 {
    let scd_bind_world = scd_esk.bind_world_matrices();

    // The bone the `.bcs` attaches the part to, when both skeletons have it.
    if let Some(name) = bone
        && let Some(&main_idx) = main_by_name.get(name)
        && let Some(i) = scd_esk.bones.iter().position(|b| b.name == name)
    {
        return main_bind_world[main_idx] * scd_bind_world[i].inverse();
    }

    // Prefer the shared parent bone directly hosting the new `SCD_*` physics bones.
    for bone in &scd_esk.bones {
        if main_by_name.contains_key(&bone.name) {
            continue;
        }
        if let Some(parent_idx) = bone.parent {
            let parent = &scd_esk.bones[parent_idx];
            if let Some(&main_idx) = main_by_name.get(&parent.name) {
                return main_bind_world[main_idx] * scd_bind_world[parent_idx].inverse();
            }
        }
    }

    // Fallback: last shared non-root bone in the SCD skeleton.
    for (i, bone) in scd_esk.bones.iter().enumerate().rev() {
        if bone.name != ROOT_BONE
            && let Some(&main_idx) = main_by_name.get(&bone.name)
        {
            return main_bind_world[main_idx] * scd_bind_world[i].inverse();
        }
    }

    Mat4::IDENTITY
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emb::{EmmMaterial, EmmParam};

    #[test]
    fn lighting_params_default_like_eva_drivers() {
        let d = CharaLightingParams::from_material(None);
        assert_eq!(d.spc_coeff, 1.0);
        assert_eq!(d.spc_power, 8.0);
        assert_eq!(d.rim_coeff, 0.0);
        assert_eq!(d.rim_power, 8.0);
        assert_eq!(d.mat_dif, [1.0; 3]);
        assert_eq!(d.mat_spc, [1.0; 3]);
    }

    #[test]
    fn lighting_params_read_emm_overrides() {
        let f = |name: &str, v: f32| EmmParam {
            name: name.into(),
            ty: 0,
            raw: v.to_bits(),
        };
        let m = EmmMaterial {
            name: "skin".into(),
            shader: "TOON_UNIF_STAIN3_DFD".into(),
            params: vec![
                f("SpcPower", 20.0),
                f("RimCoeff", 0.5),
                f("MatDifG", 0.25),
                f("matspcb", 0.75),
            ],
        };
        let p = CharaLightingParams::from_material(Some(&m));
        assert_eq!(p.spc_power, 20.0);
        assert_eq!(p.spc_coeff, 1.0);
        assert_eq!(p.rim_coeff, 0.5);
        assert_eq!(p.mat_dif, [1.0, 0.25, 1.0]);
        assert_eq!(p.mat_spc, [1.0, 1.0, 0.75]);
    }

    fn part(model: i16) -> BcsPart {
        BcsPart {
            model,
            model2: model,
            texture: 0,
            shader: 0,
            flags: 0,
            hide_parts: 0,
            hide_mats: 0,
            eye_scale: [0.0; 2],
            code: "ABC".into(),
            files: Default::default(),
            colors: Vec::new(),
            physics: Vec::new(),
        }
    }

    fn physics(emd: &str, flags: u32) -> PhysicsPart {
        PhysicsPart {
            model: -1,
            model2: -1,
            texture: 0,
            flags,
            hide_parts: 0,
            hide_mats: 0,
            code: "ABC".into(),
            files: crate::bcs::PartFiles {
                emd: Some(emd.into()),
                ..Default::default()
            },
            bone: Some("b_C_Pelvis".into()),
            scd: None,
        }
    }

    fn set(parts: Vec<(PartType, BcsPart)>) -> PartSet {
        let mut out = PartSet::default();
        for (ty, p) in parts {
            out.parts[ty as usize] = Some(p);
        }
        out
    }

    #[test]
    fn belt_borrows_the_pants_textures_and_ramp() {
        let mut pants = part(1);
        let mut belt = physics("ABC_001_obi_scd", physics_flags::DYT_FROM_PARENT);
        belt.files.emb = Some("ABC_001_Pants".into());
        pants.physics.push(belt);
        let defs = resolve_part_set(
            &set(vec![(PartType::Pants, pants)]),
            &Bcs::default(),
            &|_| true,
        );
        assert_eq!(defs.len(), 2);
        let belt = &defs[1];
        assert_eq!(belt.name, "ABC_001_obi_scd");
        assert_eq!(
            belt.emm.as_deref(),
            Some("data/chara/ABC/ABC_001_obi_scd.emm")
        );
        assert_eq!(
            belt.emb.as_deref(),
            Some("data/chara/ABC/ABC_001_Pants.emb")
        );
        assert_eq!(
            belt.dyt_emb.as_deref(),
            Some("data/chara/ABC/ABC_001_Pants.dyt.emb")
        );
        assert_eq!(
            belt.scd_esk.as_deref(),
            Some("data/chara/ABC/ABC_001_obi_scd.esk")
        );
    }

    #[test]
    fn dyt_can_follow_the_texture_bank() {
        let mut bust = part(2);
        bust.model2 = 5;
        let dyt = |bust: &BcsPart| {
            let defs = resolve_part_set(
                &set(vec![(PartType::Bust, bust.clone())]),
                &Bcs::default(),
                &|_| true,
            );
            defs[0].dyt_emb.clone().unwrap()
        };
        assert_eq!(dyt(&bust), "data/chara/ABC/ABC_002_Bust.dyt.emb");
        bust.flags = part_flags::DYT_FROM_TEXTURE;
        assert_eq!(dyt(&bust), "data/chara/ABC/ABC_005_Bust.dyt.emb");
    }

    #[test]
    fn hidden_slots_and_accessories_are_left_out() {
        let mut bust = part(0);
        bust.hide_parts = PartType::FaceEar.mask();
        bust.hide_mats = PartType::Pants.mask();
        bust.physics
            .push(physics("ABC_900", physics_flags::ACCESSORY));
        let defs = resolve_part_set(
            &set(vec![
                (PartType::FaceEar, part(0)),
                (PartType::Bust, bust),
                (PartType::Pants, part(0)),
            ]),
            &Bcs::default(),
            &|_| true,
        );
        let slots: Vec<_> = defs.iter().map(|d| d.slot).collect();
        assert_eq!(slots, [PartType::Bust, PartType::Pants]);
        let pants = &defs[1];
        assert!(pants.hides_mesh("hide_skirt"));
        assert!(pants.hides_mesh("hide_from_Bust_tail"));
        assert!(!pants.hides_mesh("hide_from_Rist_tail"));
        assert!(!pants.hides_mesh("ABC_pants"));
        assert!(!defs[0].hides_mesh("hide_from_Pants_belt"));
    }

    #[test]
    fn only_parts_without_shared_bones_attach_whole() {
        let esk = |names: &[&str]| Esk {
            bones: names
                .iter()
                .map(|n| crate::esk::Bone {
                    name: (*n).into(),
                    parent: None,
                    child: None,
                    sibling: None,
                    relative: Default::default(),
                    inv_bind: None,
                })
                .collect(),
            ..Default::default()
        };
        let body: HashMap<String, usize> = ["EXP", "b_C_Base", "b_C_Chest", "b_C_Head"]
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_string(), i))
            .collect();
        let scouter = esk(&["EXP", "b_C_Base", "scouter"]);
        assert!(!shares_body_bone(&scouter, &body));
        let cape = esk(&["EXP", "b_C_Base", "b_C_Chest", "SCD_mant_0_0"]);
        assert!(shares_body_bone(&cape, &body));
    }

    #[test]
    fn parts_on_their_root_bone_attach_whole() {
        let only_root = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| (*n).into()).collect();
            only_root_bone(&names)
        };
        assert!(only_root(&["b_C_Base", "b_C_Base"]));
        assert!(!only_root(&["b_C_Base", "b_C_Chest"]));
        assert!(!only_root(&[]));
    }

    #[test]
    fn file_names_may_leave_the_folder() {
        assert_eq!(
            chara_file("NP1", "../HUM/HUM_000_Bust"),
            "data/chara/HUM/HUM_000_Bust"
        );
        assert_eq!(
            chara_file("NP1", "NP1_000_Bust"),
            "data/chara/NP1/NP1_000_Bust"
        );
    }
}
