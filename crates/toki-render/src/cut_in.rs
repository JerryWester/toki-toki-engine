//! The cut-ins: while an enemy uses an ultimate attack on the player, its
//! picture slides in from the side of the screen that the enemy is on, drawn
//! with the game's own movie (`CUTIN_ENM.iggy`).
//!
//! From the decomp: `HudCockpit::UpdateEnemyMarks` (0x1401bca40) and
//! `HudCutinSspEnemyManager` (which side, how many at once, how long). Read from
//! `DBXV2.exe`, because the decomp lacks it: which actions call for one
//! (`MainSystem::JobFrame`, 0x140162a62 to 0x140163139). The script of the movie
//! is not run; [`start`] and [`end`] do the same.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_4, FRAC_PI_8};
use std::sync::Arc;

use glam::{Mat4, Vec2, Vec3};
use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::iggy::{Movie, Tint};
use toki_formats::iggytex::iggytex_textures;
use toki_sim::mob_action::{SLOT_BASE_IDS, slot};
use toki_sim::mob_state::MobStateId;
use toki_sim::{BattleWorld, Fighter};

use crate::hud::{LAYOUT_HEIGHT, LAYOUT_WIDTH, layout_scale};
use crate::lock_cursor::project;
use crate::menu::with_straight_alpha;
use crate::movie::{Drawing, MovieArt, Player, ShownPicture, UNMOVED};

/// The skill slots of ultimate attacks.
const ULTIMATE_SLOTS: std::ops::Range<usize> = 4..6;
/// Ticks until a cut-in leaves by itself: a second.
const SHOWN_TICKS: u64 = 60;
/// Ticks until it has left. The burst of its end starts with frame 6 of that
/// part and plays once, for 15 frames, as a script in the movie stops it. The
/// player runs no scripts and would repeat it.
const GONE_TICKS: u64 = SHOWN_TICKS + 6 + 14;
/// Of the picture in the movie.
const PICTURE_SIZE: [f32; 2] = [640.0, 360.0];
/// More ticks than this since the last picture, and there is another battle.
const LONGEST_GAP: u64 = 120;

/// Cut-ins on the same side lie over each other, up to this many.
const PAGES: usize = 3;
/// A side of the screen, in the order of the movie's clips.
struct Side {
    /// From the middle of the screen, 1 being right and down.
    way: [f32; 2],
    /// How the background and the picture are mirrored.
    mirrored: [f32; 2],
    /// The part of the picture's movement.
    label: &'static str,
    background: &'static str,
    /// What moves the second cut-in there. The third moves twice as far.
    step: [f32; 2],
}

const SIDES: [Side; 8] = {
    const fn side(
        way: [f32; 2],
        mirrored: [f32; 2],
        label: &'static str,
        background: &'static str,
        step: [f32; 2],
    ) -> Side {
        Side {
            way,
            mirrored,
            label,
            background,
            step,
        }
    }
    [
        side([-1.0, -1.0], [1.0, 1.0], "lefttop", "bg", [0.0, -10.0]),
        side([-1.0, 0.0], [1.0, 1.0], "left", "bg_2P", [0.0, -30.0]),
        side([-1.0, 1.0], [1.0, -1.0], "leftbottom", "bg", [0.0, 10.0]),
        side([0.0, 1.0], [-1.0, -1.0], "bottom", "bg", [-30.0, 0.0]),
        side([1.0, 1.0], [-1.0, -1.0], "rightbottom", "bg", [0.0, 10.0]),
        side([1.0, 0.0], [-1.0, 1.0], "right", "bg_2P", [0.0, -30.0]),
        side([1.0, -1.0], [-1.0, 1.0], "righttop", "bg", [0.0, -10.0]),
        side([0.0, -1.0], [1.0, 1.0], "top", "bg", [-30.0, 0.0]),
    ]
};

/// The movie and its textures, then the pictures of the fighters.
#[derive(Clone)]
pub struct CutInArt {
    movie: Arc<MovieArt>,
    pub textures: Vec<RgbaImage>,
    /// By fighter and the kind of transformation it is in.
    pictures: HashMap<(u32, Option<i16>), usize>,
}

impl CutInArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 2] = [
        "data/ui/iggy/CUTIN_ENM.iggy",
        "data/ui/iggy/CUTIN_ENM.iggytex",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(iggy: &[u8], iggytex: &[u8]) -> Result<Self, String> {
        let movie = Movie::parse(iggy).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = iggytex_textures(iggytex).map_err(failed)?.into_iter();
        let textures = textures.map(|t| Ok(with_straight_alpha(decode_dds(t).map_err(failed)?)));
        Ok(Self {
            movie: Arc::new(MovieArt::new(movie, 0)),
            textures: textures.collect::<Result<_, String>>()?,
            pictures: HashMap::new(),
        })
    }

    /// Adds the picture of a fighter, in its costume or in a form.
    pub fn set_picture(&mut self, fighter: u32, form: Option<i16>, picture: RgbaImage) {
        self.pictures.insert((fighter, form), self.textures.len());
        self.textures.push(picture);
    }

    fn picture(&self, fighter: &Fighter) -> Option<ShownPicture> {
        let of = |form| self.pictures.get(&(fighter.id, form)).copied();
        let form = fighter.form().map(|form| form.kind());
        Some(ShownPicture {
            texture: of(form).or_else(|| of(None))?,
            size: PICTURE_SIZE,
            corner: PICTURE_SIZE.map(|size| -size / 2.0),
        })
    }
}

/// Whether what the fighter does now calls for a cut-in: an ultimate attack,
/// and not every action of some.
fn wants_cut_in(fighter: &Fighter) -> bool {
    use MobStateId::{DualTarget, DualTargetFlight, LockSkillDamage, StopDamage, TimeStopDamage};
    if matches!(
        fighter.state.id,
        LockSkillDamage | StopDamage | TimeStopDamage | DualTarget | DualTargetFlight
    ) {
        return false;
    }
    let action = &fighter.mob_action;
    let Ok(index) = usize::try_from(action.active_skill_slot()) else {
        return false;
    };
    if !ULTIMATE_SLOTS.contains(&index) || action.action_id() < 0 {
        return false;
    }
    let entry = action.action_id() - SLOT_BASE_IDS[slot::SKILL0 + index];
    let info = action.active_bac().skill_info[index].as_ref();
    match info.map_or("", |info| &info.code) {
        "CKD" | "ORD" => false,
        "DDS" | "HZE" | "CFL" => entry == 0,
        "BDKK" => entry <= 1,
        "GCC" | "CXT" | "CXK" => entry <= 2,
        _ => true,
    }
}

/// The side of the screen for a place on it, counted from its middle in screen
/// widths and heights, and down.
fn side_of(place: Vec2) -> usize {
    const SIDE_OF_STEP: [usize; 8] = [5, 4, 3, 2, 1, 0, 7, 6];
    let angle = place.y.atan2(place.x);
    let step = ((angle + FRAC_PI_8) / FRAC_PI_4 + 8.0) as usize % 8;
    SIDE_OF_STEP[step]
}

/// The cut-in of one fighter.
struct CutIn {
    side: usize,
    page: usize,
    ticks: u64,
    player: Player,
}

fn clip(side: usize) -> String {
    format!("koma{}", side + 1)
}

/// What the script does when a cut-in starts.
fn start(art: &CutInArt, side: usize, page: usize, picture: Option<ShownPicture>) -> Player {
    let mut player = Player::new(art.movie.clone());
    for other in 0..SIDES.len() {
        player.show(&clip(other), other == side);
    }
    let clip = clip(side);
    let part = |name: &str| format!("{clip}.{name}");
    let Side {
        mirrored,
        label,
        background,
        step,
        ..
    } = SIDES[side];
    // Only a split screen has the other one.
    player.show(&part("bg_1P"), false);
    player.scale(&part(background), mirrored);
    player.scale(&part("moveact"), mirrored);
    player.play(&clip, "wait");
    player.play(&part("shapemask"), "wait");
    player.play(&part("moveact"), label);
    player.set_picture(&part("moveact.chara"), picture);
    if let Some((matrix, _)) = player.place(&clip) {
        let page = page as f32;
        let size = 1.0 - page * 0.1;
        player.put(&clip, [0, 1].map(|i| matrix[4 + i] + step[i] * page));
        player.scale(&clip, [matrix[0] * size, matrix[3] * size]);
    }
    player
}

/// What the script does when it leaves.
fn end(player: &mut Player, side: usize) {
    let clip = clip(side);
    player.play(&clip, "end");
    player.play(&format!("{clip}.shapemask"), "end");
    // For attacks of two fighters.
    player.show(&format!("{clip}.join_ef"), false);
}

/// The cut-ins on the screen of one player.
pub struct CutIns {
    art: CutInArt,
    tick: u64,
    /// By the index of the fighter. One stays, though it can't be seen any
    /// more, until the attack is over.
    shown: HashMap<usize, CutIn>,
}

impl CutIns {
    pub fn new(art: CutInArt) -> Self {
        Self {
            art,
            tick: 0,
            shown: HashMap::new(),
        }
    }

    /// The battle starts over: the next update shows nothing of the last one.
    pub fn restart(&mut self) {
        self.shown.clear();
    }

    /// Brings them to the battle as it is now, for the screen of the fighter
    /// `player`.
    pub fn update(&mut self, world: &BattleWorld, player: usize, view_proj: Mat4) {
        let mut ticks = world.tick.saturating_sub(self.tick);
        // A rollback can step back a little.
        if world.tick.abs_diff(self.tick) > LONGEST_GAP {
            self.shown.clear();
            ticks = 0;
        }
        self.tick = world.tick;
        for _ in 0..ticks {
            for cut_in in self.shown.values_mut() {
                cut_in.step();
            }
        }

        let team = world.fighters.get(player).map(|f| f.team);
        for (i, fighter) in world.fighters.iter().enumerate() {
            let is_meant = world.lock_target_of(i) == Some(player) && Some(fighter.team) != team;
            if !is_meant || !wants_cut_in(fighter) {
                self.shown.remove(&i);
                continue;
            }
            if self.shown.contains_key(&i) {
                continue;
            }
            let side = side_of(place_of(fighter.center(), view_proj));
            let others = self.shown.values().filter(|other| other.side == side);
            let page = others.count() % PAGES;
            let cut_in = CutIn {
                side,
                page,
                ticks: 0,
                player: start(&self.art, side, page, self.art.picture(fighter)),
            };
            self.shown.insert(i, cut_in);
        }
    }

    pub(crate) fn draw(&self, size: (u32, u32)) -> Drawing {
        let mut drawing = Drawing::default();
        let mut shown: Vec<_> = (self.shown.iter())
            .filter(|(_, cut_in)| !cut_in.is_gone())
            .collect();
        shown.sort_by_key(|(i, cut_in)| (cut_in.page, **i));
        for (_, cut_in) in shown {
            let mut matrix = UNMOVED;
            [matrix[4], matrix[5]] = to_edge(SIDES[cut_in.side].way, size);
            cut_in.player.draw(matrix, Tint::NONE, size, &mut drawing);
        }
        drawing
    }
}

impl CutIn {
    fn is_gone(&self) -> bool {
        self.ticks >= GONE_TICKS
    }

    fn step(&mut self) {
        self.ticks += 1;
        if self.ticks == SHOWN_TICKS {
            end(&mut self.player, self.side);
        } else {
            self.player.step();
        }
    }
}

/// Counted from the middle of the screen, as [`side_of`] wants it.
fn place_of(point: Vec3, view_proj: Mat4) -> Vec2 {
    let (place, _) = project(point, view_proj, (1, 1));
    place - 0.5
}

/// Movies are in the middle of screens that are wider or higher than the
/// layout. This moves a cut-in on to the edge that it comes from. How the game
/// looks on such screens is not known.
fn to_edge(way: [f32; 2], size: (u32, u32)) -> [f32; 2] {
    let scale = layout_scale(size);
    let spare = [
        size.0 as f32 / scale - LAYOUT_WIDTH,
        size.1 as f32 / scale - LAYOUT_HEIGHT,
    ];
    [0, 1].map(|i| way[i] * spare[i] / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::iggy::Timeline;
    use toki_sim::mob_action::{BacSet, SkillInfo};

    fn cut_ins() -> CutIns {
        let movie = Movie {
            imports: HashMap::new(),
            exports: HashMap::new(),
            size: [1280, 720],
            characters: HashMap::new(),
            root: Timeline::default(),
        };
        CutIns::new(CutInArt {
            movie: Arc::new(MovieArt::new(movie, 0)),
            textures: Vec::new(),
            pictures: HashMap::from([((1, None), 7)]),
        })
    }

    /// The second fighter plays this entry of a skill at the first one.
    fn attack(code: &str, index: usize, entry: usize) -> BattleWorld {
        let mut world = BattleWorld::new_training_arena();
        let enemy = &mut world.fighters[1];
        let mut bac = BacSet::clone(enemy.mob_action.bac());
        let common = bac.slots.iter().flatten().next().cloned();
        let mut file = common.expect("the arena's fighters have actions");
        let any = file.entries.iter().find(|e| !e.types.is_empty()).cloned();
        file.entries = vec![any.expect("an action"); 5];
        bac.slots[slot::SKILL0 + index] = Some(file);
        bac.skill_info[index] = Some(SkillInfo {
            code: code.to_owned(),
            ..Default::default()
        });
        enemy.set_bac(bac.into());
        let action = SLOT_BASE_IDS[slot::SKILL0 + index] + entry as i32;
        assert!(enemy.mob_action.start_action(action));
        world
    }

    #[test]
    fn it_comes_from_the_side_of_the_enemy() {
        let name = |x, y| SIDES[side_of(Vec2::new(x, y))].label;
        assert_eq!(name(0.4, 0.0), "right");
        assert_eq!(name(0.3, 0.3), "rightbottom");
        assert_eq!(name(0.0, 0.1), "bottom");
        assert_eq!(name(-0.3, 0.3), "leftbottom");
        assert_eq!(name(-0.4, 0.01), "left");
        assert_eq!(name(-0.4, -0.01), "left");
        assert_eq!(name(-0.3, -0.3), "lefttop");
        assert_eq!(name(0.0, -0.2), "top");
        assert_eq!(name(0.3, -0.3), "righttop");
    }

    #[test]
    fn only_ultimates_call_for_one() {
        let wants = |code, slot, entry| wants_cut_in(&attack(code, slot, entry).fighters[1]);
        assert!(!wants("KMH", 0, 0));
        assert!(!wants("AWK", 8, 0));
        assert!(wants("GKS", 4, 0) && wants("GKS", 5, 3));
        assert!(!wants("ORD", 4, 0));
        assert!(wants("HZE", 4, 0) && !wants("HZE", 4, 1));
        assert!(wants("BDKK", 4, 1) && !wants("BDKK", 4, 2));
        assert!(wants("GCC", 4, 2) && !wants("GCC", 4, 3));
    }

    #[test]
    fn it_leaves_after_a_second_and_comes_once() {
        let mut world = attack("GKS", 4, 0);
        let mut shown = cut_ins();
        world.tick = 10;
        shown.update(&world, 0, Mat4::IDENTITY);
        assert_eq!(shown.shown.len(), 1);
        // The attacker's own screen has none.
        let mut own = cut_ins();
        own.update(&world, 1, Mat4::IDENTITY);
        assert!(own.shown.is_empty());

        world.tick += 79;
        shown.update(&world, 0, Mat4::IDENTITY);
        assert!(!shown.shown[&1].is_gone());
        world.tick += 11;
        shown.update(&world, 0, Mat4::IDENTITY);
        assert_eq!(shown.shown[&1].ticks, 90);
        assert!(shown.shown[&1].is_gone());
        world.fighters[1].lock_on = None;
        shown.update(&world, 0, Mat4::IDENTITY);
        assert!(shown.shown.is_empty());
    }

    #[test]
    fn it_stays_at_the_edge_of_wide_screens() {
        assert_eq!(to_edge([-1.0, 1.0], (1920, 1080)), [0.0, 0.0]);
        assert_eq!(to_edge([1.0, 1.0], (1720, 720)), [220.0, 0.0]);
        assert_eq!(to_edge([-1.0, 0.0], (1720, 720)), [-220.0, 0.0]);
    }
}
