//! The player's skills while the skill button is held, or what a fighter that is
//! out can do, drawn with the game's
//! own art (`COMMAND.ems`).
//!
//! Read from `DBXV2.exe`, because the decomp lacks the class (0x1401bf240 to
//! 0x1401c3e00, at `HudCockpit +0x1ba58`): 0x1401c3090 fills the rows,
//! 0x1401c3560 and 0x1401c3900 slide them in and out, 0x1401c3b20 places the
//! names and 0x1401ed9e0 picks the button pictures.

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Ems, Pose, Sprite, sort_sprites};
use toki_sim::input::{buttons, pad};
use toki_sim::{BattleWorld, ButtonMap};

use crate::grip_pictures;
use crate::hud::{self, Align, HudPlace, HudText, SKILL_BUTTONS, Side};

/// The base slides in up to this frame, and then stays at `SHOWN_FRAME`.
const OPEN_END: f32 = 4.0;
const SHOWN_FRAME: f32 = 99.0;
/// It slides out from here until `CLOSE_END`.
const CLOSE_START: f32 = 100.0;
const CLOSE_END: f32 = 105.0;

/// More ticks than this since the last picture, and the palette starts closed.
const LONGEST_GAP: u64 = 120;

/// Half the width of a button's picture. A name's node ends this far before it.
const HALF_ICON: f32 = 21.0;
/// From the corner of a name's node to where its letters end, and from the
/// middle of the node to theirs, as measured in `orig/skill_palette.mkv`.
const NAME_OFFSET: [f32; 2] = [-6.0, 1.0];

/// What a row without a skill says.
const NO_SKILL: &str = "---";

/// What a fighter that is out can do, in the order of [`SKILL_BUTTONS`]
/// (`BHD_STR_03_000` to `_003` of the game's `quest_btlhud_en.msg`).
pub const WHILE_OUT: [&str; 4] = [
    "View Next Player",
    "View Previous Player",
    "Assist",
    "View self",
];
const ASSIST_ROW: usize = 2;

/// Names in grey belong to skills that can't start now.
const USABLE: [f32; 3] = [1.0; 3];
const UNUSABLE: [f32; 3] = [0.6; 3];

/// The pictures of the Xbox pad's buttons, as frames of the row's tree. The
/// next frame has the same button in grey.
const ICONS: [(u32, f32); 16] = [
    (pad::DPAD_UP, 546.0),
    (pad::DPAD_DOWN, 548.0),
    (pad::DPAD_LEFT, 550.0),
    (pad::DPAD_RIGHT, 552.0),
    (pad::SOUTH, 554.0),
    (pad::EAST, 556.0),
    (pad::WEST, 558.0),
    (pad::NORTH, 560.0),
    (pad::LB, 562.0),
    (pad::RB, 564.0),
    (pad::SELECT, 566.0),
    (pad::START, 568.0),
    (pad::LS, 570.0),
    (pad::RS, 572.0),
    (pad::LT, 574.0),
    (pad::RT, 576.0),
];

/// The slot of the awoken skill, which can also follow another skill.
const AWOKEN_SLOT: usize = 8;

/// The sprite trees and textures of the palette.
#[derive(Debug, Clone)]
pub struct SkillPaletteArt {
    ems: Ems,
    pub textures: Vec<RgbaImage>,
    base: usize,
    /// The plate and button of each row, in the order of [`SKILL_BUTTONS`].
    rows: [usize; 4],
    /// Where the name of each row goes.
    names: [usize; 4],
    /// The textures of the grip buttons, which are not the game's.
    grips: Vec<(u32, usize)>,
}

impl SkillPaletteArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 2] = [
        "data/ui/sprite/COMMAND.ems",
        "data/ui/sprite/COMMAND_en.emb",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(ems: &[u8], emb: &[u8]) -> Result<Self, String> {
        let ems = Ems::parse(ems).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = Emb::parse(emb).map_err(failed)?.entries;
        // Some places in the file are empty.
        let textures = textures.iter().map(|t| match t.data.len() {
            0 => Ok(RgbaImage {
                width: 1,
                height: 1,
                mips: vec![vec![0; 4]],
            }),
            _ => decode_dds(&t.data),
        });
        let textures = textures.collect::<Result<_, _>>().map_err(failed)?;
        Self::new(ems, textures)
    }

    fn new(ems: Ems, mut textures: Vec<RgbaImage>) -> Result<Self, String> {
        let find = |name: &str| {
            ems.find(name)
                .ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        let mut grips = Vec::new();
        for (button, _, image) in grip_pictures::all() {
            grips.push((button, textures.len()));
            textures.push(image);
        }
        // The game's row 2 has the B button, and its row 4 the X button.
        Ok(Self {
            base: find("base_guide")?,
            rows: [
                find("guide1")?,
                find("guide4")?,
                find("guide2")?,
                find("guide3")?,
            ],
            names: [
                find("sys_guide1")?,
                find("sys_guide4")?,
                find("sys_guide2")?,
                find("sys_guide3")?,
            ],
            grips,
            ems,
            textures,
        })
    }
}

/// One skill of the palette.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkillRow {
    pub name: String,
    pub is_usable: bool,
    /// The [`pad`] button that starts it, 0 for none.
    pub button: u32,
}

/// What the palette shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Supers,
    /// The ultimates, the evasive and the awoken skill.
    Ultimates,
    /// What a fighter that is out can do, without holding anything.
    WhileOut,
}

/// The skills of `f` on this page, in the order of [`SKILL_BUTTONS`].
fn rows(world: &BattleWorld, player: usize, page: Page, own: Option<&ButtonMap>) -> [SkillRow; 4] {
    let f = &world.fighters[player];
    if page == Page::WhileOut {
        return std::array::from_fn(|row| SkillRow {
            name: WHILE_OUT[row].to_owned(),
            is_usable: row != ASSIST_ROW || world.lock_target_of(player).is_some(),
            button: hud::pad_button(f, SKILL_BUTTONS[row].0, own),
        });
    }
    SKILL_BUTTONS.map(|(action, plain, with_ultimate)| {
        let slot = if page == Page::Ultimates {
            with_ultimate
        } else {
            plain
        };
        let skill = &f.mob_action.bac().skill_info[slot];
        // During a skill only the awoken one can be ready to follow it.
        let can_use = if f.is_in_skill() {
            slot == AWOKEN_SLOT && f.can_follow_with_awoken()
        } else {
            f.can_use_skill(slot)
        };
        SkillRow {
            name: match skill {
                Some(_) if slot == AWOKEN_SLOT => f.awoken_skill_name(),
                skill => skill.as_ref().map(|s| s.name.as_str()),
            }
            .unwrap_or(NO_SKILL)
            .to_owned(),
            is_usable: skill.is_some() && can_use,
            button: hud::pad_button(f, action, own),
        }
    })
}

/// The page for `player`: it holds the buttons for it, or is out.
fn wanted_page(world: &BattleWorld, player: usize) -> Option<Page> {
    let f = world.fighters.get(player)?;
    if world.is_out(player) {
        return Some(Page::WhileOut);
    }
    let held = f.command.pad_output().buttons;
    if held & buttons::ULT_MOD != 0 {
        Some(Page::Ultimates)
    } else if held & buttons::SKILL_MOD != 0 {
        Some(Page::Supers)
    } else {
        None
    }
}

/// The palette with its four rows.
pub struct SkillPalette {
    art: SkillPaletteArt,
    sizes: Vec<[u32; 2]>,
    tick: u64,
    /// What it shows; it stays until the palette has slid out.
    page: Option<Page>,
    is_closing: bool,
    frame: f32,
    rows: [SkillRow; 4],
}

impl SkillPalette {
    pub fn new(art: SkillPaletteArt) -> Self {
        Self {
            sizes: art.textures.iter().map(|t| [t.width, t.height]).collect(),
            art,
            tick: 0,
            page: None,
            is_closing: false,
            frame: 0.0,
            rows: Default::default(),
        }
    }

    /// The battle starts over: the next update shows nothing of the last one.
    pub fn restart(&mut self) {
        // Far from every tick, which update takes for another battle.
        self.tick = u64::MAX;
    }

    /// Brings the palette to the battle as it is now. `player` is the fighter
    /// that this screen belongs to, and `own` the pad buttons of who plays it,
    /// if they are not the layout's.
    pub fn update(&mut self, world: &BattleWorld, player: usize, own: Option<&ButtonMap>) {
        // A rollback can step back a little; the palette waits until it caught up.
        let gap = world.tick.abs_diff(self.tick);
        let mut ticks = world.tick.saturating_sub(self.tick);
        if gap > LONGEST_GAP {
            (self.page, ticks) = (None, 1);
        }
        self.tick = world.tick;
        let held = wanted_page(world, player);
        for _ in 0..ticks {
            self.step(held);
        }
        // Back on its feet, the fighter still has the old page until it slid out.
        if let Some(page) = self.page.filter(|_| player < world.fighters.len()) {
            self.rows = rows(world, player, page, own);
        }
    }

    /// Shows these rows, as after the buttons were held for a while.
    pub fn show(&mut self, page: Page, rows: [SkillRow; 4]) {
        (self.page, self.is_closing) = (Some(page), false);
        (self.frame, self.rows) = (SHOWN_FRAME, rows);
    }

    /// One tick of the sliding (0x1401c0f30, 0x1401c3560 and 0x1401c3900).
    fn step(&mut self, held: Option<Page>) {
        if self.page.is_none() {
            self.page = held;
            (self.frame, self.is_closing) = (0.0, false);
            return;
        }
        if self.is_closing {
            // Pressed again, it only opens once it is gone.
            self.frame += 1.0;
            if self.frame >= CLOSE_END {
                self.page = None;
            }
            return;
        }
        match held {
            None => (self.is_closing, self.frame) = (true, CLOSE_START),
            Some(_) => {
                self.page = held;
                self.frame += 1.0;
                if self.frame >= OPEN_END {
                    self.frame = SHOWN_FRAME;
                }
            }
        }
    }

    /// Where the rows are in the game's layout, and their alpha.
    fn place(&self) -> Option<([f32; 2], f32)> {
        self.page?;
        let ([x, y, _], alpha) = self.art.ems.place(self.art.base, self.frame);
        Some(([x, y], alpha))
    }

    /// The sprites in drawing order, in pixels of a screen of this size.
    pub fn sprites(&self, size: (u32, u32)) -> Vec<Sprite> {
        let mut all = Vec::new();
        let Some((offset, alpha)) = self.place() else {
            return all;
        };
        for (row, &node) in self.rows.iter().zip(&self.art.rows) {
            let grey = if row.is_usable { 0.0 } else { 1.0 };
            let icon = ICONS.iter().find(|(button, _)| *button == row.button);
            // Our own pictures take the place of one of the game's.
            let (_, frame) = icon.unwrap_or(&ICONS[0]);
            let pose = Pose {
                cell_frame: Some(frame + grey),
                offset,
                alpha,
                ..Pose::at(grey)
            };
            let start = all.len();
            self.art.ems.draw(node, &pose, &self.sizes, &mut all);
            if icon.is_none()
                && let Some(index) = self.button(node)
            {
                let mut grips = self.art.grips.iter();
                match grips.find(|(button, _)| *button == row.button) {
                    Some(&(_, texture)) => all[start + index].texture = Some(texture),
                    None => _ = all.remove(start + index),
                }
            }
        }
        for corner in all.iter_mut().flat_map(|s| &mut s.corners) {
            *corner = hud::to_screen(*corner, Side::Right, size);
        }
        sort_sprites(&mut all);
        all
    }

    /// Which of the sprites of a row is its button: the one that looks
    /// different with another picture.
    fn button(&self, node: usize) -> Option<usize> {
        let [one, other] = [ICONS[0], ICONS[1]].map(|(_, frame)| {
            let mut sprites = Vec::new();
            let pose = Pose {
                cell_frame: Some(frame),
                ..Pose::default()
            };
            self.art.ems.draw(node, &pose, &self.sizes, &mut sprites);
            sprites
        });
        one.iter().zip(&other).position(|(one, other)| one != other)
    }

    /// The names of the skills.
    pub fn text(&self) -> Vec<HudText> {
        let Some((base, alpha)) = self.place() else {
            return Vec::new();
        };
        let line = |(row, &node): (&SkillRow, &usize)| {
            let mut sprites = Vec::new();
            let pose = Pose::default();
            self.art.ems.draw(node, &pose, &self.sizes, &mut sprites);
            let [_, [right, top], [_, bottom], _] = sprites.first()?.corners;
            let [r, g, b] = if row.is_usable { USABLE } else { UNUSABLE };
            Some(HudText {
                place: HudPlace::Layout {
                    side: Side::Right,
                    x: base[0] + right - HALF_ICON + NAME_OFFSET[0],
                    y: base[1] + (top + bottom) / 2.0 + NAME_OFFSET[1],
                    align: Align::Right,
                },
                lines: vec![row.name.clone()],
                size: hud::NAME_SIZE,
                color: [r, g, b, alpha],
                has_outline: true,
                max_width: None,
                accent: None,
            })
        };
        let rows = self.rows.iter().zip(&self.art.names);
        rows.filter_map(line).collect()
    }
}

#[cfg(test)]
mod tests {
    use toki_sim::PlayerInput;
    use toki_sim::mob_action::{BacSet, SkillInfo};

    use super::*;

    /// Art with the nodes of the palette and nothing on them.
    fn empty_art() -> SkillPaletteArt {
        let numbered = |name: &str| (1..=4).map(|i| format!("{name}{i}")).collect::<Vec<_>>();
        let mut names = vec!["base_guide".to_owned()];
        names.extend(numbered("guide"));
        names.extend(numbered("sys_guide"));
        let mut file = vec![0u8; 0x20];
        file[..4].copy_from_slice(b"#EMS");
        file[0xC] = names.len() as u8;
        file[0x14] = 0x20;
        let nodes = 0x20 + names.len() * 4;
        for i in 0..names.len() {
            file.extend(((nodes + i * 0x40) as u32).to_le_bytes());
        }
        for name in names {
            let mut node = [0u8; 0x40];
            node[0x20..][..name.len()].copy_from_slice(name.as_bytes());
            file.extend(node);
        }
        SkillPaletteArt::new(Ems::parse(&file).unwrap(), Vec::new()).unwrap()
    }

    #[test]
    fn the_palette_slides_in_and_out() {
        let mut palette = SkillPalette::new(empty_art());
        let mut after = |ticks, held| {
            for _ in 0..ticks {
                palette.step(held);
            }
            palette.page.map(|page| (page, palette.frame))
        };
        let (supers, ultimates) = (Some(Page::Supers), Some(Page::Ultimates));
        assert_eq!(after(3, None), None);
        assert_eq!(after(1, supers), Some((Page::Supers, 0.0)));
        assert_eq!(after(3, supers), Some((Page::Supers, 3.0)));
        assert_eq!(after(1, supers), Some((Page::Supers, 99.0)));
        assert_eq!(after(50, supers), Some((Page::Supers, 99.0)));
        // The other page does not slide.
        assert_eq!(after(1, ultimates), Some((Page::Ultimates, 99.0)));
        assert_eq!(after(1, None), Some((Page::Ultimates, 100.0)));
        // Pressed again while it closes: closed first, then opened.
        assert_eq!(after(4, supers), Some((Page::Ultimates, 104.0)));
        assert_eq!(after(1, supers), None);
        assert_eq!(after(1, supers), Some((Page::Supers, 0.0)));
    }

    #[test]
    fn the_rows_follow_the_buttons_and_the_skills() {
        let mut world = BattleWorld::new_training_arena();
        let f = &mut world.fighters[0];
        let mut bac = BacSet::clone(f.mob_action.bac());
        for (slot, name) in [(1, "Second One"), (8, "Awoken")] {
            bac.skill_info[slot] = Some(SkillInfo {
                name: name.to_owned(),
                is_ki_blast: false,
                has_hold_effect: false,
                ..Default::default()
            });
        }
        f.set_bac(bac.into());
        let mut palette = SkillPalette::new(empty_art());
        let mut names = |buttons| {
            let input = PlayerInput {
                buttons,
                ..Default::default()
            };
            world.step(&[input]);
            palette.update(&world, 0, None);
            // Without their commands none of them can start.
            assert!(palette.rows.iter().all(|r| !r.is_usable));
            let buttons = palette.rows.each_ref().map(|r| r.button);
            let names = palette.rows.each_ref().map(|r| r.name.clone());
            palette.page.map(|page| (page, buttons, names))
        };
        let face = [pad::NORTH, pad::WEST, pad::EAST, pad::SOUTH];
        assert_eq!(names(pad::LT), None);
        let supers = ["Second One", "---", "---", "---"].map(str::to_owned);
        assert_eq!(names(pad::RT), Some((Page::Supers, face, supers)));
        let others = ["---", "---", "Awoken", "---"].map(str::to_owned);
        let ultimates = Some((Page::Ultimates, face, others));
        assert_eq!(names(pad::RT | pad::LT), ultimates);
        assert_eq!(names(pad::EXTRA3), ultimates);
    }

    #[test]
    fn whoever_is_out_sees_what_is_left_to_do() {
        let mut world = toki_sim::scenario::demo_team_brawl();
        let mut palette = SkillPalette::new(empty_art());
        world.fighters[0].knock_out();
        let ally = (1..world.fighters.len()).find(|&i| world.is_ally(0, i));
        let mut assist = |lock_on| {
            world.fighters[0].lock_on = lock_on;
            world.tick += 1;
            palette.update(&world, 0, None);
            assert_eq!(palette.page, Some(Page::WhileOut));
            assert_eq!(palette.rows.each_ref().map(|r| &*r.name), WHILE_OUT);
            assert!([0, 1, 3].iter().all(|&i| palette.rows[i].is_usable));
            palette.rows[2].is_usable
        };
        assert!(!assist(None));
        assert!(assist(ally));
    }
}
