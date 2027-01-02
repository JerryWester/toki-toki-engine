//! The banner of a DUAL ultimate at the top of the screen: how long allies can
//! still join, and what to press for it.
//!
//! The sprite trees are the game's, one for each side of the attack. Which
//! frames they show is in `HudSub_20` (`DBXV2.exe` 0x1401c9440 to 0x1401c9ff0)
//! and in its caller at 0x14010a730.

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Ems, Pose, Sprite, sort_sprites};
use toki_formats::msg::MsgFile;
use toki_sim::BattleWorld;
use toki_sim::dual::BannerKind;
use toki_sim::pad::ButtonMap;

use crate::button_text::{ButtonSet, Icons, Part, button_pictures};
use crate::hud::{self, Align, HudPlace, HudText, LAYOUT_WIDTH, Side, WHITE};
use crate::menu::Buttons;

/// The frames of a tree in which it opens.
const OPEN_FRAMES: f32 = 50.0;
/// The ones it goes through while allies can join, by how much of that time is
/// over and not by the clock.
const WAIT: [f32; 2] = [51.0, 181.0];
/// The ones in which it leaves, if nobody does.
const LEAVE: [f32; 2] = [182.0, 206.0];
/// More ticks than this since the last one, and it starts afresh.
const LONGEST_GAP: u64 = 120;

const TEXT_SIZE: f32 = 24.0;
/// How large the buttons in the text are.
const ICON_SIZE: f32 = 30.0;
/// Where the text is without the game's art.
const PLAIN_TEXT_Y: f32 = 200.0;

/// What one side of the attack sees.
#[derive(Debug, Clone, Copy)]
struct Names {
    banner: &'static str,
    /// Where the text is, and how it moves and fades there.
    place: &'static str,
    text: &'static str,
    /// When an ally joins.
    success: &'static str,
    message: &'static str,
    /// The message for who has none of the game's texts.
    plain: &'static str,
}

const fn names(kind: BannerKind) -> Names {
    match kind {
        BannerKind::Waiting => Names {
            banner: "DKY_first",
            place: "first_pos",
            text: "sys_first",
            success: "DKY_SUCCESS_first",
            message: "BHD_DKY_000_00",
            plain: "DUAL ultimate: waiting for an ally",
        },
        BannerKind::CanJoin => Names {
            banner: "DKY_second",
            place: "second_pos",
            text: "sys_second",
            success: "DKY_SUCCESS_second",
            message: "BHD_DKY_000_01",
            plain: "DUAL ultimate: join with [L1] + [BTN_4]",
        },
        BannerKind::Opponent => Names {
            banner: "DKY_enemy",
            place: "enemy_pos",
            text: "sys_enemy",
            success: "DKY_SUCCESS_enemy",
            message: "BHD_DKY_000_02",
            plain: "DUAL ultimate: stop your enemies",
        },
    }
}

const KINDS: [BannerKind; 3] = [
    BannerKind::Waiting,
    BannerKind::CanJoin,
    BannerKind::Opponent,
];

/// The sprite trees, textures and texts.
#[derive(Debug, Clone)]
pub struct DualHudArt {
    ems: Ems,
    pub textures: Vec<RgbaImage>,
    sizes: Vec<[u32; 2]>,
    /// The pictures of buttons, which come last.
    icons: Vec<(u16, usize)>,
    texts: MsgFile,
}

impl DualHudArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 4] = [
        "data/ui/sprite/DKY_HUD.ems",
        "data/ui/sprite/DKY_HUD_en.emb",
        "data/system/iggy/sysfont01_ab.iggytex",
        "data/msg/quest_btlhud_en.msg",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse([ems, emb, font, texts]: [&[u8]; 4]) -> Result<Self, String> {
        let failed =
            |file: usize| move |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[file]);
        let ems = Ems::parse(ems).map_err(failed(0))?;
        for kind in KINDS {
            let n = names(kind);
            let needed = [n.banner, n.place, n.text, n.success];
            if let Some(name) = needed.iter().find(|name| ems.find(name).is_none()) {
                return Err(format!("{}: no node {name}", Self::PATHS[0]));
            }
        }
        let mut textures = Vec::new();
        for texture in Emb::parse(emb).map_err(failed(1))?.entries {
            // Some places in the file can be empty.
            textures.push(match texture.data.len() {
                0 => RgbaImage {
                    width: 1,
                    height: 1,
                    mips: vec![vec![0; 4]],
                },
                _ => decode_dds(&texture.data).map_err(failed(1))?,
            });
        }
        let mut icons = Vec::new();
        for (number, image) in
            button_pictures(font).map_err(|e| format!("{}: {e}", Self::PATHS[2]))?
        {
            icons.push((number, textures.len()));
            textures.push(image);
        }
        Ok(Self {
            ems,
            sizes: textures.iter().map(|t| [t.width, t.height]).collect(),
            textures,
            icons,
            texts: MsgFile::parse(texts).map_err(failed(3))?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Allies can join.
    Open,
    /// Nobody has.
    Leaving,
    /// One has.
    Success,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown {
    kind: BannerKind,
    owner: usize,
    phase: Phase,
    frame: f32,
}

/// The banner on the screen of one player.
#[derive(Default)]
pub struct DualHud {
    art: Option<DualHudArt>,
    pictures: Option<Buttons>,
    tick: u64,
    shown: Option<Shown>,
}

/// What to draw of it.
#[derive(Debug, Default)]
pub struct Drawing {
    /// From the back to the front. Empty without the game's art.
    pub sprites: Vec<Sprite>,
    pub text: Vec<HudText>,
}

impl DualHud {
    pub fn set_art(&mut self, art: DualHudArt) {
        let icons = art.icons.iter();
        let square = [ICON_SIZE; 2];
        self.pictures = Some(Buttons::of(icons.map(|&(n, i)| (n, (i, square)))));
        self.art = Some(art);
    }

    /// The battle starts over: nothing of the last one stays.
    pub fn restart(&mut self) {
        self.shown = None;
    }

    /// Brings it to the battle as it is now, for the screen of `player`.
    pub fn update(&mut self, world: &BattleWorld, player: usize) {
        // A rollback can step back a little.
        if world.tick.abs_diff(self.tick) > LONGEST_GAP {
            self.shown = None;
        }
        let ticks = world.tick.saturating_sub(self.tick) as f32;
        self.tick = world.tick;
        if let Some(banner) = world.dual_banner(player) {
            let [first, last] = WAIT;
            self.shown = Some(Shown {
                kind: banner.kind,
                owner: banner.owner,
                phase: Phase::Open,
                frame: if banner.elapsed < OPEN_FRAMES {
                    banner.elapsed
                } else {
                    first + banner.progress * (last - first)
                },
            });
            return;
        }
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.phase == Phase::Open {
            (shown.phase, shown.frame) = match world.dual_attack_of(shown.owner) {
                Some(_) => (Phase::Success, 0.0),
                None => (Phase::Leaving, LEAVE[0]),
            };
        } else {
            shown.frame += ticks;
        }
        let last = match (shown.phase, &self.art) {
            (Phase::Success, Some(art)) => {
                let tree = art.ems.find(names(shown.kind).success);
                tree.map_or(0.0, |node| art.ems.frame_count(node) as f32 - 1.0)
            }
            (Phase::Success, None) => 0.0,
            _ => LEAVE[1],
        };
        if shown.frame >= last {
            self.shown = None;
        }
    }

    /// `own` are the buttons of the player at this screen. `width` says how wide
    /// a line of a size is.
    pub fn draw(
        &self,
        own: Option<&ButtonMap>,
        size: (u32, u32),
        width: impl Fn(&str, f32) -> f32,
    ) -> Drawing {
        let mut drawing = Drawing::default();
        let Some(shown) = self.shown else {
            return drawing;
        };
        let n = names(shown.kind);
        let mut place = ([LAYOUT_WIDTH / 2.0, PLAIN_TEXT_Y], 1.0);
        let mut message = n.plain;
        if let Some(art) = &self.art {
            let tree = match shown.phase {
                Phase::Success => n.success,
                _ => n.banner,
            };
            if let Some(node) = art.ems.find(tree) {
                let pose = Pose::at(shown.frame);
                art.ems.draw(node, &pose, &art.sizes, &mut drawing.sprites);
            }
            place = art.text_place(n, shown.frame).unwrap_or(place);
            message = art.texts.get(n.message).unwrap_or(message);
        }
        for corner in drawing.sprites.iter_mut().flat_map(|s| &mut s.corners) {
            *corner = hud::to_screen(*corner, Side::Top, size);
        }
        sort_sprites(&mut drawing.sprites);
        if shown.phase != Phase::Success {
            self.write(message, place, own, size, width, &mut drawing);
        }
        drawing
    }

    /// Adds a line with its middle at a place, and with buttons for its marks.
    fn write(
        &self,
        message: &str,
        ([x, y], alpha): ([f32; 2], f32),
        own: Option<&ButtonMap>,
        size: (u32, u32),
        width: impl Fn(&str, f32) -> f32,
        drawing: &mut Drawing,
    ) {
        let icons = Icons {
            set: ButtonSet::default(),
            pictures: self.pictures.as_ref(),
            own: own.copied().unwrap_or_default(),
        };
        let measure = |line: &str| width(line, TEXT_SIZE);
        let lines = icons.lines(message, LAYOUT_WIDTH, ICON_SIZE, measure);
        for (row, line) in lines.iter().enumerate() {
            let whole = line.last().map_or(0.0, |part| part.right);
            let left = x - whole / 2.0;
            let y = y + row as f32 * TEXT_SIZE * 1.25;
            for part in line {
                match &part.part {
                    Part::Text(words) => drawing.text.push(HudText {
                        place: HudPlace::Layout {
                            side: Side::Top,
                            x: left + part.left,
                            y,
                            align: Align::Left,
                        },
                        lines: vec![words.clone()],
                        size: TEXT_SIZE,
                        color: [WHITE[0], WHITE[1], WHITE[2], alpha],
                        has_outline: true,
                        max_width: None,
                        accent: None,
                    }),
                    Part::Icon(texture) => {
                        let [x0, x1] = [part.left, part.right].map(|x| left + x);
                        let [y0, y1] = [-0.5, 0.5].map(|half| y + half * ICON_SIZE);
                        let corners = [[x0, y0], [x1, y0], [x0, y1], [x1, y1]];
                        drawing.sprites.push(Sprite {
                            corners: corners.map(|c| hud::to_screen(c, Side::Top, size)),
                            z: 0.0,
                            texture: Some(*texture),
                            uv: [0.0, 0.0, 1.0, 1.0],
                            clamp: [true; 2],
                            point: false,
                            colors: [[1.0, 1.0, 1.0, alpha]; 4],
                            fade: [0.0; 4],
                            blend: Blend::Alpha,
                        });
                    }
                }
            }
        }
    }
}

impl DualHudArt {
    /// The middle of the text on the layout, and its alpha.
    fn text_place(&self, n: Names, frame: f32) -> Option<([f32; 2], f32)> {
        let ([x, y, _], _) = self.ems.place(self.ems.find(n.place)?, frame);
        let mut boxes = Vec::new();
        let node = self.ems.find(n.text)?;
        self.ems
            .draw(node, &Pose::at(frame), &self.sizes, &mut boxes);
        let text = boxes.first()?;
        let [top_left, .., bottom_right] = text.corners;
        let middle = |i: usize| (top_left[i] + bottom_right[i]) / 2.0;
        Some(([x + middle(0), y + middle(1)], text.colors[0][3]))
    }
}

#[cfg(test)]
mod tests {
    use toki_sim::dual::{Dual, Stage};
    use toki_sim::scenario::demo_team_brawl;

    use super::*;

    const SIZE: (u32, u32) = (1280, 720);
    const FRAMES: f32 = 220.0;

    /// Fighter 0 has struck 3, and only 1 can join.
    fn offered() -> BattleWorld {
        let mut world = demo_team_brawl();
        world.tick = 1000;
        world.duals = vec![Dual::offer([0, 3], 4, vec![1], FRAMES)];
        world
    }

    fn text(hud: &DualHud) -> Option<String> {
        let drawing = hud.draw(None, SIZE, |line, size| line.len() as f32 * size / 2.0);
        drawing.text.first().map(|t| t.lines[0].clone())
    }

    #[test]
    fn everyone_reads_what_concerns_them() {
        let world = offered();
        let read = [0, 1, 2, 4].map(|player| {
            let mut hud = DualHud::default();
            hud.update(&world, player);
            text(&hud)
        });
        let wanted = [
            Some("DUAL ultimate: waiting for an ally"),
            Some("DUAL ultimate: join with LB + Y"),
            None,
            Some("DUAL ultimate: stop your enemies"),
        ];
        assert_eq!(read, wanted.map(|t| t.map(str::to_owned)));
    }

    #[test]
    fn the_banner_follows_the_time_left_and_then_leaves() {
        let mut world = offered();
        let mut hud = DualHud::default();
        let mut frame_at = |elapsed: f32| {
            world.tick += 1;
            world.duals[0].elapsed = elapsed;
            hud.update(&world, 0);
            hud.shown.unwrap().frame
        };
        assert_eq!(frame_at(20.0), 20.0);
        assert_eq!(frame_at(OPEN_FRAMES), WAIT[0]);
        assert_eq!(frame_at((OPEN_FRAMES + FRAMES) / 2.0), 116.0);
        assert_eq!(frame_at(FRAMES), WAIT[1]);
        world.duals.clear();
        for frame in LEAVE[0] as u32..LEAVE[1] as u32 {
            world.tick += 1;
            hud.update(&world, 0);
            assert_eq!(hud.shown.unwrap().frame, frame as f32);
            assert!(text(&hud).is_some());
        }
        world.tick += 1;
        hud.update(&world, 0);
        assert!(hud.shown.is_none());
    }

    #[test]
    fn the_words_go_when_someone_joins() {
        let mut world = offered();
        let mut hud = DualHud::default();
        hud.update(&world, 1);
        world.duals[0].stage = Stage::Flight;
        world.tick += 1;
        hud.update(&world, 1);
        assert_eq!(text(&hud), None);
    }
}
