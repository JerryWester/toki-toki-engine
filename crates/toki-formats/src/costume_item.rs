//! Clothes and accessories of created characters:
//! `data/system/item/costume_*_item.idb` and `accessory_item.idb`. The layout
//! of an item is that of the Super Souls ([`crate::super_soul`]); what its
//! first fields say was worked out from the names and part sets.

use crate::Result;
use crate::avatar::{AvatarLook, Race};
use crate::bcs::PartType;
use crate::bin_util::*;
use crate::chara_stats::{ATTRIBUTE_PATH, StatRates, attribute_rates, super_soul_starts};
use crate::excac::{Character, Preset, QqBang};
use crate::ki_blast::KiBlast;
use crate::msg::MsgFile;
use crate::owned_dlc::OwnedDlc;
use crate::power_up::{StatBonus, item_bonus};
use crate::skill::SkillCost;

/// Clothes for the upper body, lower body, hands and feet, and accessories.
pub const PATHS: [&str; 5] = [
    "data/system/item/costume_top_item.idb",
    "data/system/item/costume_bottom_item.idb",
    "data/system/item/costume_gloves_item.idb",
    "data/system/item/costume_shoes_item.idb",
    "data/system/item/accessory_item.idb",
];
/// The names, in `data1.cpk`: of clothes and of accessories.
pub const NAME_PATHS: [&str; 2] = [
    "data/msg/proper_noun_costume_name_en.msg",
    "data/msg/proper_noun_accessory_name_en.msg",
];
/// The parts of a character that each kind of clothes covers.
pub const CLOTHES_PARTS: [PartType; 4] = [
    PartType::Bust,
    PartType::Pants,
    PartType::Rist,
    PartType::Boots,
];

/// Where the values at `+0xB0` of an item start in an effect.
const BONUS: usize = 0xB0 - 0x70;

#[derive(Debug, Clone, PartialEq)]
pub struct CostumeItem {
    pub id: i32,
    /// Its place in the file of names.
    pub text: u16,
    /// Which downloadable content it belongs to, as
    /// [`crate::owned_dlc`] counts.
    pub key: u16,
    races: u32,
    /// The part set with its looks.
    pub part_set: i32,
    /// What it adds to the stats, as shares of the level's values.
    pub bonus: StatBonus,
}

/// The key of items that nothing in the game hands out: those of its own cast.
const CAST_ONLY: u16 = 255;
/// Whether a created character can have an item with this key.
pub fn is_open(key: u16, owned: &OwnedDlc) -> bool {
    key != CAST_ONLY && owned.meets(key)
}

/// What skills and Super Souls have in common with the clothes:
/// `data/system/item/skill_item.idb` and [`crate::chara_stats::SUPER_SOUL_PATH`].
#[derive(Debug, Clone, PartialEq)]
pub struct ItemHead {
    pub id: u16,
    /// How rare it is, from 1 to 6, or 0.
    pub stars: u16,
    /// The numbers of its name and of the text that explains it.
    pub text: u16,
    pub info: u16,
    /// Of a skill: 0 super, 1 ultimate, 2 evasive, 5 awoken.
    pub kind: u16,
    /// See [`CostumeItem::key`].
    pub key: u16,
    /// Bits as in [`Race::item_bit`].
    pub races: u32,
    /// Of a skill: the ki or stamina that the menus show for it. That is what
    /// its commands ask for, but for a few skills.
    pub cost: Option<SkillCost>,
    /// Of a Super Soul: the ki blasts that it gives.
    pub ki_blast: Option<KiBlast>,
    /// Of a Super Soul: the number of the text about its Limit Burst.
    pub limit_burst: u16,
}

pub const SKILL_ITEM_PATH: &str = "data/system/item/skill_item.idb";

impl ItemHead {
    pub fn parse_all(idb: &[u8]) -> Result<Vec<Self>> {
        let head = |o: usize| {
            Ok(Self {
                id: u16_at(idb, o)?,
                stars: u16_at(idb, o + 0x02)?,
                text: u16_at(idb, o + 0x04)?,
                info: u16_at(idb, o + 0x06)?,
                kind: u16_at(idb, o + 0x0C)?,
                key: u16_at(idb, o + 0x0E)?,
                races: u32_at(idb, o + 0x20)?,
                cost: match [f32_at(idb, o + 0xB4)?, f32_at(idb, o + 0xBC)?] {
                    [ki, _] if ki > 0.0 => Some(SkillCost::Ki(ki as u32)),
                    [_, stamina] if stamina > 0.0 => Some(SkillCost::Stamina(stamina as u32)),
                    _ => None,
                },
                ki_blast: KiBlast::of_item(i32_at(idb, o + 0x30)?),
                limit_burst: u16_at(idb, o + 0x38)?,
            })
        };
        super_soul_starts(idb)?.map(head).collect()
    }
}

impl CostumeItem {
    pub fn parse_all(idb: &[u8]) -> Result<Vec<Self>> {
        super_soul_starts(idb)?
            .map(|o| {
                Ok(Self {
                    id: i32::from(u16_at(idb, o)?),
                    text: u16_at(idb, o + 0x04)?,
                    key: u16_at(idb, o + 0x0E)?,
                    races: u32_at(idb, o + 0x20)?,
                    part_set: i32_at(idb, o + 0x30)?,
                    bonus: item_bonus(idb, o + BONUS)?,
                })
            })
            .collect()
    }

    /// Bits as in [`Race::item_bit`].
    pub fn races(&self) -> u32 {
        self.races
    }

    pub fn fits(&self, race: Race) -> bool {
        self.races & race.item_bit() != 0
    }

    pub fn name<'a>(&self, names: &'a MsgFile) -> Option<&'a str> {
        names.nth(usize::from(self.text)).filter(|n| !n.is_empty())
    }
}

/// All clothes and accessories.
#[derive(Debug, Clone, Default)]
pub struct Wardrobe {
    /// In the order of [`PATHS`].
    pub items: [Vec<CostumeItem>; 5],
    /// `data/system/item/detail_arrow.vbg` and
    /// `data/system/parameter_spec_avater.psa`.
    qq_bang: Vec<u8>,
    attributes: Vec<u8>,
}

/// The place of the accessories in [`Wardrobe::items`].
pub const ACCESSORIES: usize = 4;

impl Wardrobe {
    /// `read` gives the files of the archive, `None` for those it lacks.
    pub fn load(mut read: impl FnMut(&str) -> Option<Vec<u8>>) -> Result<Self> {
        let mut items: [Vec<CostumeItem>; 5] = Default::default();
        for (items, path) in items.iter_mut().zip(PATHS) {
            if let Some(file) = read(path) {
                *items = CostumeItem::parse_all(&file)?;
            }
        }
        Ok(Self {
            items,
            qq_bang: read(QQ_BANG_PATH).unwrap_or_default(),
            attributes: read(ATTRIBUTE_PATH).unwrap_or_default(),
        })
    }

    pub fn item(&self, kind: usize, id: i32) -> Option<&CostumeItem> {
        self.items[kind].iter().find(|item| item.id == id)
    }

    /// What a character looks like in the clothes of a preset. Without one of
    /// its clothes it wears the first that fits.
    pub fn look(&self, character: &Character, preset: &Preset) -> AvatarLook {
        let mut parts = character.parts;
        for (kind, (part, id)) in CLOTHES_PARTS.iter().zip(preset.clothes).enumerate() {
            let fits = |item: &&CostumeItem| item.fits(character.race);
            let first = || self.items[kind].iter().find(fits);
            let item = self.item(kind, id).filter(fits).or_else(first);
            parts[*part as usize] = item.map_or(-1, |item| item.part_set);
        }
        let accessory = preset.accessory.and_then(|id| self.item(ACCESSORIES, id));
        AvatarLook {
            body: character.body,
            parts,
            accessory: accessory.map(|item| item.part_set),
            colors: character.color_selectors(preset),
            mixed: character.mixed_colors(preset),
        }
    }

    /// What the attribute points, and the clothes or the QQ Bang, add to the
    /// rates of a character ([`crate::chara_stats::avatar_stats`],
    /// 0x140296ef0).
    pub fn bonus(&self, character: &Character, preset: &Preset) -> StatBonus {
        let rates = |file: &[u8], rates: &dyn Fn(&[u8]) -> Result<StatRates>| {
            rates(file).unwrap_or_default().bonus()
        };
        let points = rates(&self.attributes, &|f| attribute_rates(f, character.points));
        let equipment = match preset.qq_bang {
            Some(bang) => rates(&self.qq_bang, &|f| qq_bang_rates(f, bang)),
            None => {
                let ids = preset.clothes.into_iter().chain(preset.accessory);
                let worn = ids.enumerate().filter_map(|(kind, id)| self.item(kind, id));
                worn.fold(StatBonus::ZERO, |sum, item| sum.plus(item.bonus))
            }
        };
        points.plus(equipment)
    }
}

/// How much one step of a QQ Bang is worth: `data/system/item/detail_arrow.vbg`
/// (0x140296ef0). Health, ki, stamina, basic attacks, strikes, ki blasts.
pub const QQ_BANG_PATH: &str = "data/system/item/detail_arrow.vbg";

/// The stats of a QQ Bang.
pub fn qq_bang_rates(vbg: &[u8], bang: QqBang) -> Result<StatRates> {
    /// 0x140f69108.
    const FACTOR: f32 = 4.0;
    let steps: [f32; 6] = f32s_at(vbg, 0)?;
    Ok(StatRates(std::array::from_fn(|i| {
        f32::from(bang.0[i]) * steps[i] * FACTOR
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_says_what_it_uses() {
        let cost = |ki: f32, stamina: f32| {
            let mut idb = vec![0; 0x10 + 0x310];
            idb[..4].copy_from_slice(b"#IDB");
            idb[8] = 1;
            idb[12] = 0x10;
            idb[0xC4..0xC8].copy_from_slice(&ki.to_le_bytes());
            idb[0xCC..0xD0].copy_from_slice(&stamina.to_le_bytes());
            ItemHead::parse_all(&idb).unwrap()[0].cost
        };
        assert_eq!(cost(300.0, 0.0), Some(SkillCost::Ki(300)));
        assert_eq!(cost(0.0, 200.0), Some(SkillCost::Stamina(200)));
        assert_eq!(cost(0.0, 0.0), None);
    }

    #[test]
    fn reads_an_item() {
        let mut idb = vec![0; 0x10 + 0x310];
        idb[..4].copy_from_slice(b"#IDB");
        idb[8] = 1;
        idb[12] = 0x10;
        let o = 0x10;
        idb[o] = 7;
        idb[o + 4] = 3;
        idb[o + 0x20] = 0b10;
        idb[o + 0x30..o + 0x34].copy_from_slice(&755i32.to_le_bytes());
        idb[o + 0xB0..o + 0xB4].copy_from_slice(&0.025f32.to_le_bytes());
        idb[o + 0xE8..o + 0xEC].copy_from_slice(&(-0.01f32).to_le_bytes());
        let items = CostumeItem::parse_all(&idb).unwrap();
        let item = &items[0];
        assert_eq!((item.id, item.text, item.part_set), (7, 3, 755));
        assert!(item.fits(Race::HumanFemale) && !item.fits(Race::HumanMale));
        assert_eq!(item.bonus.health, 0.025);
        assert_eq!(item.bonus.attack.ki_blast_super, -0.01);
        assert!(CostumeItem::parse_all(&idb[..0x300]).is_err());
    }

    #[test]
    fn five_steps_of_a_qq_bang_are_a_tenth_of_the_health() {
        let mut vbg = Vec::new();
        for step in [0.005f32, 0.02, 0.02, 0.005, 0.005, 0.005] {
            vbg.extend(step.to_le_bytes());
        }
        let rates = qq_bang_rates(&vbg, QqBang([5, -5, 0, 0, 0, 1])).unwrap();
        assert!((rates.0[0] - 0.1).abs() < 1e-6);
        assert!((rates.0[1] + 0.4).abs() < 1e-6);
        assert!((rates.0[5] - 0.02).abs() < 1e-6);
    }
}
