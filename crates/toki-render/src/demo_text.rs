//! What lies over the picture before and after a fight: "READY?", "FIGHT!!!"
//! and who won, and the titles of a quest, with the game's own art, and the white that hides the change
//! of place after a KO.
//!
//! Which sprite tree belongs to what is read from `DBXV2.exe` (0x1401ad970,
//! 0x1401ad9c0 and 0x1401ad7e0, and their tables).

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Ems, Pose, Sprite, sort_sprites};
use toki_sim::demo::{Demo, Step, Verdict};
use toki_sim::quest::Title;
use toki_sim::{BattleWorld, Team};

use crate::hud::{self, Align, HudPlace, HudText, LAYOUT_HEIGHT, LAYOUT_WIDTH, Side};

/// One `.ems` file, with its textures at this place among all of them.
#[derive(Debug, Clone)]
struct Trees {
    ems: Ems,
    first_texture: usize,
    sizes: Vec<[u32; 2]>,
}

/// The sprite trees and textures of both files.
#[derive(Debug, Clone)]
pub struct DemoTextArt {
    start: Trees,
    finish: Trees,
    pub textures: Vec<RgbaImage>,
}

impl DemoTextArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 4] = [
        "data/ui/sprite/START.ems",
        "data/ui/sprite/START_en.emb",
        "data/ui/sprite/FINISH.ems",
        "data/ui/sprite/FINISH_en.emb",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(files: [&[u8]; 4]) -> Result<Self, String> {
        let mut textures = Vec::new();
        let mut trees = |ems: usize, emb: usize| {
            let tree = Ems::parse(files[ems]).map_err(|e| format!("{}: {e}", Self::PATHS[ems]))?;
            let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[emb]);
            let first_texture = textures.len();
            for texture in Emb::parse(files[emb]).map_err(failed)?.entries {
                // Some places in the file can be empty.
                textures.push(match texture.data.len() {
                    0 => RgbaImage {
                        width: 1,
                        height: 1,
                        mips: vec![vec![0; 4]],
                    },
                    _ => decode_dds(&texture.data).map_err(failed)?,
                });
            }
            Ok::<_, String>(Trees {
                ems: tree,
                first_texture,
                sizes: (textures[first_texture..].iter())
                    .map(|t: &RgbaImage| [t.width, t.height])
                    .collect(),
            })
        };
        let (start, finish) = (trees(0, 1)?, trees(2, 3)?);
        for (trees, path, names) in [
            (
                &start,
                Self::PATHS[0],
                &["TXT_READY", "TXT_GO", "TXT_START"][..],
            ),
            (
                &finish,
                Self::PATHS[2],
                &[
                    "TXT_YOUWIN",
                    "TXT_WON",
                    "TXT_YOULOSE",
                    "TXT_LOSE",
                    "TXT_DRAW",
                    "TXT_END",
                    "TXT_EXTRAFINISH",
                    "TXT_END_FAILED",
                ][..],
            ),
        ] {
            if let Some(name) = names.iter().find(|name| trees.ems.find(name).is_none()) {
                return Err(format!("{path}: no node {name}"));
            }
        }
        Ok(Self {
            start,
            finish,
            textures,
        })
    }
}

/// A line to show and how many frames it has been there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Line {
    is_start: bool,
    /// The sprite tree.
    node: &'static str,
    /// What it says, for who has no art.
    text: &'static str,
    frame: u16,
}

/// `is_alone`: whether nobody else is on that team. The game congratulates a
/// team with other words (0x14017e4ed).
fn line(demo: &Demo, team: Team, is_alone: bool) -> Option<Line> {
    let (is_start, node, text, frame) = match demo.step() {
        Step::Ready => (true, "TXT_READY", "READY?", demo.frame()),
        Step::Go => (true, "TXT_GO", "FIGHT!!!", demo.frame()),
        _ => {
            let frame = demo.verdict_frame()?;
            let (node, text) = match (demo.verdict(team), is_alone) {
                (Verdict::Won, true) => ("TXT_YOUWIN", "YOU WIN!!!"),
                (Verdict::Won, false) => ("TXT_WON", "YOUR TEAM WON!!"),
                (Verdict::Lost, true) => ("TXT_YOULOSE", "YOU LOSE..."),
                (Verdict::Lost, false) => ("TXT_LOSE", "YOUR TEAM LOST..."),
                (Verdict::Draw, _) => ("TXT_DRAW", "DRAW"),
            };
            (false, node, text, frame)
        }
    };
    Some(Line {
        is_start,
        node,
        text,
        frame,
    })
}

/// The title that a quest shows.
fn quest_line(title: Title, ticks: u32) -> Line {
    let (is_start, node, text) = match title {
        Title::Start => (true, "TXT_START", "START!!!"),
        Title::Success => (false, "TXT_END", "QUEST CLEAR"),
        Title::UltimateFinish => (false, "TXT_EXTRAFINISH", "ULTIMATE FINISH!!!"),
        Title::Failure => (false, "TXT_END_FAILED", "QUEST FAILED"),
    };
    Line {
        is_start,
        node,
        text,
        frame: u16::try_from(ticks).unwrap_or(u16::MAX),
    }
}

fn shown_line(world: &BattleWorld, player: usize) -> Option<Line> {
    if let Some(quest) = &world.quest {
        let title = quest.title()?;
        return Some(quest_line(title.what, title.ticks));
    }
    let team = world.fighters.get(player)?.team;
    let members = world.fighters.iter().filter(|f| f.team == team);
    line(world.demo.as_ref()?, team, members.count() == 1)
}

/// The sprites for the screen of `player`, from the back to the front.
pub fn sprites(
    art: &DemoTextArt,
    world: &BattleWorld,
    player: usize,
    size: (u32, u32),
) -> Vec<Sprite> {
    let mut all = Vec::new();
    let Some(line) = shown_line(world, player) else {
        return all;
    };
    let trees = if line.is_start {
        &art.start
    } else {
        &art.finish
    };
    let Some(node) = trees.ems.find(line.node) else {
        return all;
    };
    let pose = Pose::at(f32::from(line.frame));
    trees.ems.draw(node, &pose, &trees.sizes, &mut all);
    for sprite in &mut all {
        sprite.texture = sprite.texture.map(|t| t + trees.first_texture);
        for corner in &mut sprite.corners {
            *corner = hud::to_screen(*corner, Side::Center, size);
        }
    }
    sort_sprites(&mut all);
    all
}

/// The same as plain text, for who has no art.
pub fn text(world: &BattleWorld, player: usize) -> Option<HudText> {
    // As long as the art would show.
    const FRAMES: u16 = 80;
    const SIZE: f32 = 80.0;
    let line = shown_line(world, player).filter(|line| line.frame < FRAMES)?;
    Some(HudText {
        place: HudPlace::Layout {
            side: Side::Center,
            x: LAYOUT_WIDTH / 2.0,
            y: LAYOUT_HEIGHT / 2.0,
            align: Align::Center,
        },
        lines: vec![line.text.to_owned()],
        size: SIZE,
        color: [1.0, 0.8, 0.2, 1.0],
        has_outline: true,
        max_width: None,
        accent: None,
    })
}

/// The white over the whole screen, if there is any.
pub fn white(world: &BattleWorld, (width, height): (u32, u32)) -> Option<Sprite> {
    let alpha = world.demo.as_ref().map_or(0.0, Demo::white);
    let (right, bottom) = (width as f32, height as f32);
    (alpha > 0.0).then_some(Sprite {
        corners: [[0.0, 0.0], [right, 0.0], [0.0, bottom], [right, bottom]],
        z: 0.0,
        texture: None,
        uv: [0.0, 0.0, 1.0, 1.0],
        clamp: [true; 2],
        point: false,
        colors: [[1.0, 1.0, 1.0, alpha]; 4],
        fade: [0.0; 4],
        blend: Blend::Alpha,
    })
}

#[cfg(test)]
mod tests {
    use toki_sim::demo::INTRO_TICKS;
    use toki_sim::scenario::demo_brawl;
    use toki_sim::{Ending, PlayerInput, Simulation};

    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    #[test]
    fn a_match_says_when_it_begins_and_who_won() {
        let mut world = demo_brawl();
        world.begin_demo(Ending::Full);
        let mut lines: Vec<[Option<&str>; 2]> = Vec::new();
        let mut whitest = 0.0_f32;
        let mut ticks = 0;
        while !world.is_over() {
            if ticks == INTRO_TICKS + 10 {
                world.fighters[1].health = 0.0;
                world.fighters[1].stats.ko = true;
            }
            world.advance(&[PlayerInput::default(); 2]);
            ticks += 1;
            assert!(ticks < 2000, "it never ends");
            let shown = [0, 1].map(|p| shown_line(&world, p).map(|l| l.text));
            if lines.last() != Some(&shown) {
                lines.push(shown);
            }
            if let Some(white) = white(&world, SIZE) {
                whitest = whitest.max(white.colors[0][3]);
            }
        }
        let both = |text| [Some(text); 2];
        let wanted = [
            [None; 2],
            both("READY?"),
            both("FIGHT!!!"),
            [None; 2],
            [Some("YOU WIN!!!"), Some("YOU LOSE...")],
            [None; 2],
        ];
        assert_eq!(lines, wanted);
        assert_eq!(whitest, 1.0);
    }

    #[test]
    fn a_team_reads_that_it_won() {
        let mut world = toki_sim::scenario::demo_team_brawl();
        world.begin_demo(Ending::Full);
        let mut seen = Vec::new();
        for tick in 0..2000 {
            if tick == INTRO_TICKS + 10 {
                (3..6).for_each(|f| world.fighters[f].knock_out());
            }
            world.advance(&[PlayerInput::default(); 6]);
            // Allies see the same.
            let shown = [1, 4].map(|p| shown_line(&world, p).map(|l| l.text));
            if world.is_over() {
                break;
            }
            seen.push(shown);
        }
        assert!(seen.contains(&[Some("YOUR TEAM WON!!"), Some("YOUR TEAM LOST...")]));
        assert!(!seen.iter().flatten().any(|t| *t == Some("YOU WIN!!!")));
    }

    #[test]
    fn training_shows_none_of_it() {
        let world = demo_brawl();
        assert!(text(&world, 0).is_none() && white(&world, SIZE).is_none());
    }
}
