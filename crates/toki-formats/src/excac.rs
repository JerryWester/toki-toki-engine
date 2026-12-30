//! Created characters, and the `.excac` files that the Xenoverse 2 Save Editor
//! exports them to. The engine keeps its own characters in such files too.
//!
//! An `.excac` is XML with two blocks of the game's save file as decimal bytes.
//! The places in them were worked out from two exports and compared with what
//! the editor shows. Only some of the bytes are known: the others are kept as
//! they were, and are zero in characters made by the engine.

use crate::avatar::{COLOR_GROUPS, Race};
use crate::bcs::{ColorSelector, MixedColor};
use crate::bin_util::*;
use crate::skill::SLOT_COUNT;
use crate::{FormatError, Result};

pub const EXTENSION: &str = "excac";
/// Sets of clothes and skills of one character.
pub const PRESET_COUNT: usize = 8;
/// The most points that one attribute can have
/// ([`crate::chara_stats::ATTRIBUTE_PATH`]).
pub const MAX_POINTS: i32 = 200;

const BASE_SIZE: usize = 0xC6C8;
const DLC_SIZE: usize = 0x6330;
const RACE: usize = 0x7414;
const VOICE: usize = 0x7418;
const BODY: usize = 0x741C;
const COLORS: usize = 0x7424;
const NAME: usize = 0x7444;
const NAME_SIZE: usize = 0x40;
const PARTS: usize = 0x7484;
const LEVEL: usize = 0x74AC;
const POINTS: usize = 0x74B8;
const PRESETS: usize = 0x74D0;
const PRESET_SIZE: usize = 0x60;

/// Bonuses of a QQ Bang for health, ki, stamina, basic attacks, strikes and ki
/// blasts, from -5 to 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QqBang(pub [i8; 6]);

impl QqBang {
    /// Four bits for each, holding the bonus plus 5. The game counts no bonus
    /// past 5 (0x140617a30).
    pub fn from_bits(bits: i32) -> Option<Self> {
        let bonus = |i: usize| ((bits >> (4 * i) & 15) as i8 - 5).min(5);
        (bits != -1).then(|| Self(std::array::from_fn(bonus)))
    }

    pub fn to_bits(self) -> i32 {
        let bonus = |v: i8| i32::from(v.clamp(-5, 5)) + 5;
        (0..6).fold(0, |bits, i| bits | bonus(self.0[i]) << (4 * i))
    }
}

/// What a character wears and can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    /// Item ids of the clothes: upper body, lower body, hands, feet.
    pub clothes: [i32; 4],
    pub accessory: Option<i32>,
    pub super_soul: Option<u16>,
    /// Takes the place of what the clothes do.
    pub qq_bang: Option<QqBang>,
    /// Four colours of each piece of clothing.
    pub clothes_colors: [[u16; 4]; 4],
    /// Colours of the player's own over those ([`Character::mixed`]).
    pub clothes_mixed: [[Option<[u8; 3]>; 4]; 4],
    /// Skill ids by slot ([`crate::skill::SkillSpec::id`]), -1 for none.
    pub skills: [i16; SLOT_COUNT],
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            clothes: [0; 4],
            accessory: None,
            super_soul: None,
            qq_bang: None,
            clothes_colors: [[0; 4]; 4],
            clothes_mixed: [[None; 4]; 4],
            skills: [-1; SLOT_COUNT],
        }
    }
}

/// A created character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Character {
    pub name: String,
    pub race: Race,
    /// Which of the voices of its gender, from 0.
    pub voice: u8,
    /// Height times three plus build.
    pub body: u32,
    /// Skin (four), hair, eyes, make-up (three): one of each group of
    /// [`COLOR_GROUPS`].
    pub colors: [u16; 9],
    /// Red, green and blue of the player's own over those. The game has no such
    /// colours: they are in an element of the file that it does not read, and
    /// `colors` has the game's nearest.
    pub mixed: [Option<[u8; 3]>; 9],
    /// The part sets that the ten parts come from. The clothes' are not used:
    /// those come from the items.
    pub parts: [i32; 10],
    pub level: i32,
    /// Attribute points in health, ki, basic attacks, strikes, ki blasts and
    /// stamina.
    pub points: [i32; 6],
    pub presets: [Preset; PRESET_COUNT],
    /// The blocks of the file, for what is not known of them.
    base: Vec<u8>,
    dlc: Vec<u8>,
}

impl Character {
    /// One with nothing chosen yet.
    pub fn new(name: &str, race: Race) -> Self {
        let mut base = vec![0; BASE_SIZE];
        // What the exports have before the race.
        for (at, value) in [(0x7404, -1), (0x7408, 0xFF), (0x740C, -1i32)] {
            put(&mut base, at, value.to_le_bytes());
        }
        Self {
            name: name.to_owned(),
            race,
            voice: 0,
            body: 4,
            colors: [0; 9],
            mixed: [None; 9],
            parts: [0; 10],
            level: 1,
            points: [0; 6],
            presets: Default::default(),
            base,
            dlc: vec![0; DLC_SIZE],
        }
    }

    /// Reads an `.excac` file.
    pub fn parse(file: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(file).map_err(|_| BAD)?;
        let base = block(text, "Base")?;
        let dlc = block(text, "DLC")?;
        if base.len() != BASE_SIZE || dlc.len() != DLC_SIZE {
            return Err(FormatError::Unsupported("size of the .excac blocks"));
        }
        let race = Race::from_index(i32_at(&base, RACE)?)
            .ok_or(FormatError::Unsupported("race of the character"))?;
        let int = |at: usize| i32_at(&base, at);
        let name = &base[NAME..NAME + NAME_SIZE];
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        let mut presets: [Preset; PRESET_COUNT] = Default::default();
        for (i, preset) in presets.iter_mut().enumerate() {
            *preset = read_preset(&base, PRESETS + i * PRESET_SIZE)?;
        }
        let mut colors = [0; 9];
        for (i, color) in colors.iter_mut().enumerate() {
            *color = u16_at(&base, COLORS + 2 * i)?;
        }
        let mut parts = [0; 10];
        for (i, part) in parts.iter_mut().enumerate() {
            *part = int(PARTS + 4 * i)?;
        }
        let mut points = [0; 6];
        for (i, value) in points.iter_mut().enumerate() {
            *value = int(POINTS + 4 * i)?.clamp(0, MAX_POINTS);
        }
        let mut character = Self {
            name: String::from_utf8_lossy(name).into_owned(),
            race,
            voice: u8::try_from(i32_at(&base, VOICE)?).unwrap_or(0),
            body: u32::try_from(i32_at(&base, BODY)?).unwrap_or(0),
            colors,
            mixed: [None; 9],
            parts,
            level: i32_at(&base, LEVEL)?,
            points,
            presets,
            dlc,
            base,
        };
        character.read_mixed(text);
        Ok(character)
    }

    /// Where a colour of the player's own goes: by itself for the body, or
    /// preset, kind of clothes and which of the four.
    fn mixed_mut(&mut self, place: &str) -> Option<&mut Option<[u8; 3]>> {
        let numbers: Option<Vec<usize>> = place.split('.').map(|n| n.parse().ok()).collect();
        match numbers?[..] {
            [i] => self.mixed.get_mut(i),
            [preset, kind, i] => {
                let preset = self.presets.get_mut(preset)?;
                preset.clothes_mixed.get_mut(kind)?.get_mut(i)
            }
            _ => None,
        }
    }

    fn read_mixed(&mut self, text: &str) {
        let Some((_, rest)) = text.split_once(&format!("<{MIXED} colors=\"")) else {
            return;
        };
        let all = rest.split('"').next().unwrap_or_default();
        for (place, code) in all.split(',').filter_map(|one| one.split_once('=')) {
            if let (Some(rgb), Some(mixed)) = (color_of_code(code), self.mixed_mut(place)) {
                *mixed = Some(rgb);
            }
        }
    }

    /// The element with the player's own colours, if there are any.
    fn mixed_element(&self) -> Option<String> {
        let body = self.mixed.iter().enumerate();
        let body = body.map(|(i, mixed)| (i.to_string(), *mixed));
        let presets = self.presets.iter().enumerate();
        let clothes = presets.flat_map(|(preset, p)| {
            let all = p.clothes_mixed.iter().flatten().enumerate();
            all.map(move |(i, mixed)| (format!("{preset}.{}.{}", i / 4, i % 4), *mixed))
        });
        let one = |(place, mixed): (String, Option<_>)| {
            mixed.map(|rgb| format!("{place}={}", code_of_color(rgb)))
        };
        let all: Vec<_> = body.chain(clothes).filter_map(one).collect();
        (!all.is_empty()).then(|| format!("  <{MIXED} colors=\"{}\" />\r\n", all.join(",")))
    }

    /// The character as an `.excac` file.
    pub fn to_excac(&self) -> Vec<u8> {
        let mut base = self.base.clone();
        let mut int = |at: usize, value: i32| put(&mut base, at, value.to_le_bytes());
        int(RACE, self.race as i32);
        int(VOICE, i32::from(self.voice));
        int(BODY, self.body as i32);
        int(LEVEL, self.level);
        for (i, part) in self.parts.iter().enumerate() {
            int(PARTS + 4 * i, *part);
        }
        for (i, points) in self.points.iter().enumerate() {
            int(POINTS + 4 * i, *points);
        }
        for (i, color) in self.colors.iter().enumerate() {
            put(&mut base, COLORS + 2 * i, color.to_le_bytes());
        }
        let name = truncated(&self.name, NAME_SIZE - 1).as_bytes();
        base[NAME..NAME + NAME_SIZE].fill(0);
        base[NAME..NAME + name.len()].copy_from_slice(name);
        for (i, preset) in self.presets.iter().enumerate() {
            write_preset(&mut base, PRESETS + i * PRESET_SIZE, preset);
        }
        let mut out = String::with_capacity((BASE_SIZE + DLC_SIZE) * 3);
        out.push_str("\u{FEFF}<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n");
        out.push_str(&format!(
            "<CharacterExport Name=\"{}\" Level=\"{}\" Race=\"{}\">\r\n",
            escaped(&self.name),
            self.level,
            self.race.code()
        ));
        for (tag, bytes) in [("Base", &base), ("DLC", &self.dlc)] {
            let bytes: Vec<String> = bytes.iter().map(u8::to_string).collect();
            out.push_str(&format!("  <{tag} bytes=\"{}\" />\r\n", bytes.join(",")));
        }
        out.extend(self.mixed_element());
        out.push_str("</CharacterExport>");
        out.into_bytes()
    }

    /// What another player has to know of the character to have it in a battle:
    /// all of the preset, and what the presets share. The rest of the file stays
    /// here, since it can hold anything of the player's save.
    ///
    /// Replays keep it too: whoever changes the layout has to raise `VERSION` in
    /// `toki-net/src/replay.rs`, and `PROTOCOL` in `setup.rs` beside it.
    pub fn to_packet(&self, preset: usize) -> Option<Vec<u8>> {
        let preset = self.presets.get(preset)?;
        let body = u8::try_from(self.body).ok()?;
        let mut out = vec![self.race as u8, self.voice, body];
        out.extend(self.points.map(|p| u8::try_from(p).unwrap_or(u8::MAX)));
        out.extend(self.colors.iter().flat_map(|c| c.to_le_bytes()));
        out.extend(self.parts.iter().flat_map(|p| p.to_le_bytes()));
        for mixed in self.mixed_with(preset) {
            let [r, g, b] = mixed.unwrap_or_default();
            out.extend([u8::from(mixed.is_some()), r, g, b]);
        }
        let mut bytes = [0; PRESET_SIZE];
        write_preset(&mut bytes, 0, preset);
        out.extend(bytes);
        out.extend(truncated(&self.name, NAME_SIZE - 1).as_bytes());
        Some(out)
    }

    /// Reads [`Self::to_packet`]. The clothes and skills are those of `preset`,
    /// and the other presets are empty. `None` if it is something else. What it
    /// says can still be against the rules ([`crate::character_rules`]).
    pub fn from_packet(packet: &[u8], preset: usize) -> Option<Self> {
        let mut rest = packet;
        let mut take = |count: usize| {
            let (first, after) = rest.split_at_checked(count)?;
            rest = after;
            Some(first)
        };
        let &[race, voice, body] = take(3)? else {
            return None;
        };
        let mut character = Self::new("", Race::from_index(race.into())?);
        character.voice = voice;
        character.body = body.into();
        for (points, sent) in character.points.iter_mut().zip(take(6)?) {
            *points = (*sent).into();
        }
        let colors = take(2 * character.colors.len())?;
        for (i, color) in character.colors.iter_mut().enumerate() {
            *color = u16_at(colors, 2 * i).ok()?;
        }
        let parts = take(4 * character.parts.len())?;
        for (i, part) in character.parts.iter_mut().enumerate() {
            *part = i32_at(parts, 4 * i).ok()?;
        }
        let mixed = take(4 * (character.mixed.len() + 16))?;
        let mixed = mixed
            .as_chunks()
            .0
            .iter()
            .map(|&[is_mixed, r, g, b]| (is_mixed != 0).then_some([r, g, b]));
        let worn = character.presets.get_mut(preset)?;
        *worn = read_preset(take(PRESET_SIZE)?, 0).ok()?;
        let places = character.mixed.iter_mut();
        let places = places.chain(worn.clothes_mixed.iter_mut().flatten());
        places.zip(mixed).for_each(|(place, mixed)| *place = mixed);
        if rest.len() >= NAME_SIZE {
            return None;
        }
        let is_shown = |c: &char| !c.is_control() && !is_invisible(*c);
        let name = std::str::from_utf8(rest).ok()?;
        character.name = name.chars().filter(is_shown).collect();
        Some(character)
    }

    fn mixed_with(&self, preset: &Preset) -> impl Iterator<Item = Option<[u8; 3]>> {
        let clothes = preset.clothes_mixed.into_iter().flatten();
        self.mixed.into_iter().chain(clothes)
    }

    /// The colours that it has all over, for the clothes of a preset.
    pub fn color_selectors(&self, preset: &Preset) -> Vec<ColorSelector> {
        let own = COLOR_GROUPS.iter().copied().zip(self.colors);
        let clothes = preset.clothes_colors.iter().flatten().copied();
        let clothes = (crate::avatar::CLOTHES_COLOR_GROUP..).zip(clothes);
        own.chain(clothes)
            .map(|(group, color)| ColorSelector { group, color })
            .collect()
    }

    /// Those of the player's own, for the same.
    pub fn mixed_colors(&self, preset: &Preset) -> Vec<MixedColor> {
        let own = COLOR_GROUPS.iter().copied().zip(self.mixed);
        let clothes = preset.clothes_mixed.iter().flatten().copied();
        let clothes = (crate::avatar::CLOTHES_COLOR_GROUP..).zip(clothes);
        own.chain(clothes)
            .filter_map(|(group, rgb)| Some(MixedColor { group, rgb: rgb? }))
            .collect()
    }
}

/// The element of the player's own colours.
const MIXED: &str = "TokiTokiColors";

/// A colour as six hexadecimal digits.
pub fn code_of_color([r, g, b]: [u8; 3]) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

pub fn color_of_code(code: &str) -> Option<[u8; 3]> {
    let is_code = code.len() == 6 && code.bytes().all(|b| b.is_ascii_hexdigit());
    let all = u32::from_str_radix(code, 16).ok().filter(|_| is_code)?;
    let [_, r, g, b] = all.to_be_bytes();
    Some([r, g, b])
}

const BAD: FormatError = FormatError::Unsupported(".excac text");

fn put<const N: usize>(d: &mut [u8], at: usize, value: [u8; N]) {
    d[at..at + N].copy_from_slice(&value);
}

/// The bytes that an element of this name has as text.
fn block(text: &str, tag: &str) -> Result<Vec<u8>> {
    let start = text.find(&format!("<{tag} ")).ok_or(BAD)?;
    let rest = &text[start..];
    let rest = &rest[..rest.find('>').ok_or(BAD)?];
    let (_, value) = rest.split_once("bytes=").ok_or(BAD)?;
    let value = value.strip_prefix('"').ok_or(BAD)?;
    let (value, _) = value.split_once('"').ok_or(BAD)?;
    value
        .split(',')
        .map(|byte| byte.trim().parse().map_err(|_| BAD))
        .collect()
}

/// Marks without a letter that can turn the order of the text around it.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

/// As much of the text as fits, without cutting a character apart.
fn truncated(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn read_preset(d: &[u8], at: usize) -> Result<Preset> {
    let int = |o: usize| i32_at(d, at + o);
    let mut preset = Preset {
        accessory: Some(int(0x10)?).filter(|id| *id >= 0),
        super_soul: u16::try_from(int(0x14)?).ok(),
        qq_bang: QqBang::from_bits(int(0x18)?),
        ..Preset::default()
    };
    for (i, item) in preset.clothes.iter_mut().enumerate() {
        *item = int(4 * i)?;
    }
    for (i, color) in preset.clothes_colors.iter_mut().flatten().enumerate() {
        *color = u16_at(d, at + 0x1C + 2 * i)?;
    }
    for (i, skill) in preset.skills.iter_mut().enumerate() {
        *skill = i16::try_from(int(0x3C + 4 * i)?).unwrap_or(-1);
    }
    Ok(preset)
}

fn write_preset(d: &mut [u8], at: usize, preset: &Preset) {
    let mut int = |o: usize, value: i32| put(d, at + o, value.to_le_bytes());
    for (i, item) in preset.clothes.iter().enumerate() {
        int(4 * i, *item);
    }
    int(0x10, preset.accessory.unwrap_or(-1));
    int(0x14, preset.super_soul.map_or(-1, i32::from));
    int(0x18, preset.qq_bang.map_or(-1, QqBang::to_bits));
    for (i, skill) in preset.skills.iter().enumerate() {
        int(0x3C + 4 * i, i32::from(*skill));
    }
    for (i, color) in preset.clothes_colors.iter().flatten().enumerate() {
        put(d, at + 0x1C + 2 * i, color.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Character {
        let mut c = Character::new("Zoë <&\"3\">", Race::HumanFemale);
        c.voice = 10;
        c.colors = [107, 0, 0, 0, 11, 97, 13, 97, 11];
        c.parts = [126, 110, 114, 90, 74, 74, 755, 755, 755, 755];
        c.points = [0, 10, 200, 3, 4, 5];
        c.presets[1] = Preset {
            clothes: [293, 0, 293, 7],
            accessory: Some(131),
            super_soul: Some(102),
            qq_bang: Some(QqBang([5, -5, 0, 1, 2, -3])),
            clothes_colors: [[5, 53, 0, 0], [6, 9, 97, 0], [69, 0, 0, 0], [52, 25, 33, 0]],
            clothes_mixed: Default::default(),
            skills: [340, -1, 302, 5, 5101, -1, 10101, 21080, 25001],
        };
        c
    }

    #[test]
    fn reads_what_it_writes() {
        let c = sample();
        let file = c.to_excac();
        let read = Character::parse(&file).unwrap();
        assert_eq!(read.to_excac(), file);
        assert_eq!((&read.name, &read.presets), (&c.name, &c.presets));
        assert_eq!((read.colors, read.parts), (c.colors, c.parts));
        assert_eq!((read.points, read.voice, read.race), (c.points, 10, c.race));
        assert!(read.presets[0].qq_bang.is_none());
    }

    #[test]
    fn keeps_mixed_colors_in_an_element_of_their_own() {
        let mut c = sample();
        assert!(!String::from_utf8(c.to_excac()).unwrap().contains(MIXED));
        c.mixed[4] = Some([255, 128, 0]);
        c.presets[7].clothes_mixed[3][2] = Some([1, 2, 3]);
        let file = c.to_excac();
        let text = std::str::from_utf8(&file).unwrap();
        assert!(text.contains("<TokiTokiColors colors=\"4=FF8000,7.3.2=010203\" />"));
        let read = Character::parse(&file).unwrap();
        assert_eq!((read.mixed, &read.presets), (c.mixed, &c.presets));
        let own = read.mixed_colors(&read.presets[7]);
        assert_eq!(own.iter().map(|m| m.group).collect::<Vec<_>>(), [4, 20]);

        // Nonsense is passed over.
        let odd = text.replace("4=FF8000", "9=FF8000,4=+F8000,x,1.2=000000,0=00000a");
        let read = Character::parse(odd.as_bytes()).unwrap();
        assert_eq!(read.mixed[0], Some([0, 0, 10]));
        assert!(read.mixed[1..].iter().all(Option::is_none));
        assert_eq!(read.presets, c.presets);
    }

    #[test]
    fn a_packet_has_all_that_a_battle_needs() {
        let mut c = sample();
        c.base[0x4D8] = 77;
        c.mixed[4] = Some([255, 128, 0]);
        c.presets[1].clothes_mixed[3][2] = Some([1, 2, 3]);
        c.presets[2].skills[0] = 9;
        let packet = c.to_packet(1).unwrap();
        let read = Character::from_packet(&packet, 1).unwrap();
        let mut wanted = Character::new(&c.name, c.race);
        wanted.voice = c.voice;
        wanted.body = c.body;
        wanted.colors = c.colors;
        wanted.mixed = c.mixed;
        wanted.parts = c.parts;
        wanted.points = c.points;
        wanted.presets[1] = c.presets[1].clone();
        // Neither the other presets nor what is unknown of the file.
        assert_eq!(read, wanted);
        assert_eq!(read.to_packet(1), Some(packet.clone()));
        assert_eq!(c.to_packet(PRESET_COUNT), None);

        c.name = "é".repeat(40);
        let longest = c.to_packet(1).unwrap();
        assert!(longest.len() < 400, "{}", longest.len());
        assert!(Character::from_packet(&longest, 1).is_some());
        assert_eq!(Character::from_packet(&packet, PRESET_COUNT), None);
        let without_name = packet.len() - sample().name.len();
        for len in 0..without_name {
            assert_eq!(Character::from_packet(&packet[..len], 1), None, "{len}");
        }
        assert!(Character::from_packet(&packet[..without_name], 1).is_some());
        assert_eq!(Character::from_packet(&[0; 1000], 1), None);
        let mut odd = packet;
        odd[0] = 8;
        assert_eq!(Character::from_packet(&odd, 1), None);
        c.name = "a\n\u{202E}b".to_owned();
        let read = Character::from_packet(&c.to_packet(1).unwrap(), 1).unwrap();
        assert_eq!(read.name, "ab");
    }

    #[test]
    fn keeps_the_bytes_it_does_not_know() {
        let mut c = sample();
        c.base[0x4D8] = 77;
        c.dlc[5] = 200;
        let mut read = Character::parse(&c.to_excac()).unwrap();
        read.name = "Other".to_owned();
        let again = Character::parse(&read.to_excac()).unwrap();
        assert_eq!((again.base[0x4D8], again.dlc[5]), (77, 200));
        assert_eq!(again.name, "Other");
    }

    #[test]
    fn refuses_other_files() {
        assert!(Character::parse(b"").is_err());
        assert!(Character::parse(&[0xFF, 0xFE]).is_err());
        assert!(Character::parse(b"<Base bytes=>").is_err());
        assert!(Character::parse(b"<Base bytes=\"1,2\" /><DLC bytes=\"3\" />").is_err());
        assert!(Character::parse(b"<Base bytes=\"1,256\" /><DLC bytes=\"3\" />").is_err());
    }

    #[test]
    fn long_names_keep_whole_letters() {
        let mut c = sample();
        c.name = "é".repeat(40);
        let read = Character::parse(&c.to_excac()).unwrap();
        assert_eq!(read.name, "é".repeat(31));
    }

    #[test]
    fn a_qq_bang_has_four_bits_for_each_bonus() {
        let bang = QqBang([5, -5, 0, 1, 2, -3]);
        assert_eq!(bang.to_bits(), 0x27650A);
        assert_eq!(QqBang::from_bits(0x27650A), Some(bang));
        assert_eq!(QqBang::from_bits(-1), None);
        assert_eq!(QqBang::from_bits(0xF).unwrap().0[0], 5);
    }
}
