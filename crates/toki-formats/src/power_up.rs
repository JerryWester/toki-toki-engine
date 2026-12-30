//! Power-ups: what a skill does to its user for a while. Fighting poses and
//! other buffs are ones, and so are transformations.
//!
//! `data/system/powerup_parameter.pup` lists them. Beside changed stats, one
//! can bring items of `talisman_item.idb`, the list of the Super Souls, whose
//! effects do the rest, such as armour. The row's layout is `PowerUpEntry` in
//! the decomp's `SpecParamSystem.h`; the items were read from `DBXV2.exe`
//! (0x14006e1a0, 0x1400554a0).

use crate::Result;
use crate::bin_util::*;
use crate::chara_stats::{CharaStats, HitRates, SUPER_SOUL_PATH, find_super_soul};

pub const POWER_UP_PATH: &str = "data/system/powerup_parameter.pup";
/// The files of [`PowerUps::parse`], in its order.
pub const PATHS: [&str; 2] = [POWER_UP_PATH, SUPER_SOUL_PATH];

const ROW_START: usize = 0x10;
const ROW_SIZE: usize = 0x98;
pub(crate) const EFFECT_START: usize = 0x40;
pub(crate) const EFFECT_SIZE: usize = 0xF0;

/// Effects of an item.
pub const EFFECT_COUNT: usize = 3;
/// Items of a power-up.
pub const ITEM_COUNT: usize = 2;

/// Changes of the stats as shares of the fighter's own: 0.5 is half as much
/// again. What comes from several places adds up.
pub type StatBonus = CharaStats;

/// What an effect does besides changing stats ([`ItemEffect::kind`]).
pub mod effect_kind {
    /// Gives health, or takes it, for each frame.
    pub const HEALTH: i32 = 1;
    /// The same with ki.
    pub const KI: i32 = 3;
    /// The same with stamina.
    pub const STAMINA: i32 = 5;
    /// [`HEALTH`], [`KI`] and [`STAMINA`] as shares of the most there can be.
    pub const HEALTH_SHARE: i32 = 2;
    pub const KI_SHARE: i32 = 4;
    pub const STAMINA_SHARE: i32 = 6;
    /// [`KI`] and [`STAMINA`] in one, both with the first amount, and the same
    /// as shares.
    pub const KI_AND_STAMINA: i32 = 68;
    pub const KI_AND_STAMINA_SHARE: i32 = 69;
    /// [`HEALTH`], [`KI`] and [`STAMINA`], with the first, third and fifth
    /// amount.
    pub const ALL_GAUGES: i32 = 109;
    /// The fighter guards by itself while it does nothing else, and with the
    /// second one, each of those is a just guard.
    pub const AUTO_GUARD: i32 = 16;
    pub const AUTO_JUST_GUARD: i32 = 17;
    /// The fighter dodges blows by itself while it does nothing else.
    pub const DODGES: i32 = 90;
    /// Ends the timed power-up.
    pub const ENDS_POWER_UP: i32 = 94;
    /// Ultimates do more damage, with values like [`CHARGED_KI_BLAST`].
    pub const ULTIMATE_DAMAGE: i32 = 62;
    /// Armour as that of an action: hits hurt, but do not interrupt.
    pub const SUPER_ARMOR: i32 = 18;
    /// The same, and hits do no damage.
    pub const UNBREAKABLE_ARMOR: i32 = 19;
    /// Hits take stamina instead of health.
    pub const STAMINA_ARMOR: i32 = 20;
    /// A factor on the stamina that commands cost.
    pub const STAMINA_COST: i32 = 85;
    /// Nothing takes ki.
    pub const FREE_KI: i32 = 25;
    /// Commands cost no health, or no stamina.
    pub const FREE_HEALTH: i32 = 26;
    pub const FREE_STAMINA: i32 = 27;
    /// [`FREE_KI`], [`FREE_HEALTH`] and [`FREE_STAMINA`] in one.
    pub const FREE_COSTS: i32 = 28;
    /// Gets a fighter that is out back up with a share of its health. The only
    /// Super Soul with it (69) has it once it is up already, so it does nothing.
    pub const GET_UP: i32 = 9;
    /// The revival gauge of a fighter that is out fills by itself, at this
    /// share of the speed that it would revive an ally with.
    pub const REVIVES_ITSELF: i32 = 87;
    /// Health, ki and stamina once each time that the effect starts, as an
    /// amount and as a share.
    pub const HEALTH_ONCE: i32 = 96;
    pub const HEALTH_SHARE_ONCE: i32 = 97;
    pub const KI_ONCE: i32 = 98;
    pub const KI_SHARE_ONCE: i32 = 99;
    pub const STAMINA_ONCE: i32 = 100;
    pub const STAMINA_SHARE_ONCE: i32 = 101;
    /// The fighter cannot guard.
    pub const NO_GUARD: i32 = 15;
    /// It cannot use skills of a kind, or any but ki blasts.
    pub const NO_SUPERS: i32 = 21;
    pub const NO_ULTIMATES: i32 = 22;
    pub const NO_EVASIVES: i32 = 23;
    pub const NO_SKILLS: i32 = 24;
    pub const NO_AWOKEN: i32 = 77;
    /// Keeps candy, stuns, poison, slowness and sleep away, and ends the first
    /// four.
    pub const NO_STATUSES: i32 = 34;
    /// Keeps blinding, electric shocks, paralysis and being frozen away.
    pub const NO_HOLDS: i32 = 60;
    /// Keeps only sleep away.
    pub const NO_SLEEP: i32 = 55;
    /// The fighter falls asleep, or freezes.
    pub const SLEEP: i32 = 54;
    pub const FREEZE: i32 = 58;
    /// All enemies have to target the fighter as long as it lasts. As part of a
    /// timed power-up, the fighter is the one that has to keep its target.
    pub const TAUNT: i32 = 47;
    /// The fighter can neither let go of its target nor take one.
    pub const KEEPS_TARGET: i32 = 104;
    /// Gives back a share of the ki that was just used.
    pub const KI_BACK: i32 = 115;
    /// Something that would knock the fighter out leaves it this much health
    /// instead, at least 1.
    pub const SURVIVE: i32 = 10;
    /// The same as a share of the most there can be.
    pub const SURVIVE_SHARE: i32 = 11;
    /// Charged ki blasts do more damage. Each of the six amounts is for the ki
    /// blast with the number in the value beside it, or for any if that is -1.
    pub const CHARGED_KI_BLAST: i32 = 71;
    /// The target is poisoned. One is for charged attacks, the other for ki
    /// blasts, but the game treats them the same.
    pub const POISON_HIT: i32 = 41;
    pub const POISON: i32 = 83;
    /// The target gets slower.
    pub const SLOW: i32 = 44;
    /// Paralysis lasts this many times longer in addition.
    pub const PARALYSIS_TIME: i32 = 81;
    /// More damage to those that are poisoned, with values like
    /// [`CHARGED_KI_BLAST`].
    pub const AGAINST_POISONED: i32 = 95;
    /// The guard break runs down more slowly, or faster if the amount is
    /// negative.
    pub const GUARD_BREAK_TIME: i32 = 79;
    /// Changes the damage that Kamehamehas do to the fighter, with values like
    /// [`CHARGED_KI_BLAST`].
    pub const KAMEHAMEHA_TAKEN: i32 = 74;
    /// More damage to opponents of the same gender, or of the other one.
    pub const AGAINST_SAME_GENDER: i32 = 75;
    pub const AGAINST_OTHER_GENDER: i32 = 76;
    /// More damage from ki blasts that are not charged.
    pub const PLAIN_KI_BLAST: i32 = 84;
    /// Nobody can lock on to the fighter.
    pub const UNSEEN: i32 = 118;
    /// Hits do nothing until as many as the amount have come.
    pub const HOLDS_HITS: i32 = 119;
    /// Multiplies the effect's stats by the amount for the number of enemies.
    pub const PER_ENEMY: i32 = 121;
    /// Gives a share of the health, and with the third and the fifth amount ki
    /// and stamina, once.
    pub const ALL_ONCE: i32 = 124;
}

/// The [`ItemEffect::condition`] of effects that work all the time.
pub const ALWAYS: i32 = 1;

#[derive(Debug, Clone, PartialEq)]
pub struct ItemEffect {
    /// See [`effect_kind`]; 0 only changes stats.
    pub kind: i32,
    /// What sets it off. See [`ALWAYS`].
    pub condition: i32,
    /// How many times it works, or -1 for no end.
    pub times: i32,
    /// How much of it, for the kinds that count something.
    pub amount: f32,
    /// Skills that it is about, or -1.
    pub values: [f32; 6],
    /// An amount for each of the values.
    pub amounts: [f32; 6],
    pub bonus: StatBonus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PowerUpItem {
    pub id: u16,
    pub effects: [Option<ItemEffect>; EFFECT_COUNT],
}

#[derive(Debug, Clone, PartialEq)]
pub struct PowerUp {
    pub id: i32,
    /// The effect of `BTL_CMN` that shows on the fighter all the while.
    pub vfx: Option<u32>,
    pub items: [Option<PowerUpItem>; ITEM_COUNT],
    pub bonus: StatBonus,
    /// How long it lasts, in frames of 1/60 second. Transformations have a
    /// number here too, but the game does not use it.
    pub frames: f32,
}

/// All power-ups of the game.
#[derive(Debug, Clone, Default)]
pub struct PowerUps {
    pub rows: Vec<PowerUp>,
}

impl PowerUps {
    pub fn parse(pup: &[u8], items: &[u8]) -> Result<Self> {
        expect_magic(pup, b"#PUP")?;
        let count = u32_at(pup, 0x08)? as usize;
        check(pup, ROW_START, count.saturating_mul(ROW_SIZE))?;
        let rows = (0..count).map(|i| power_up(pup, ROW_START + i * ROW_SIZE, items));
        Ok(Self {
            rows: rows.collect::<Result<_>>()?,
        })
    }

    pub fn get(&self, id: i32) -> Option<&PowerUp> {
        self.rows.iter().find(|p| p.id == id)
    }
}

fn hit_rates(d: &[u8], o: usize) -> Result<HitRates> {
    let [basic_melee, basic_ki_blast, strike_super, ki_blast_super] = f32s_at(d, o)?;
    Ok(HitRates {
        basic_melee,
        basic_ki_blast,
        strike_super,
        ki_blast_super,
    })
}

fn power_up(d: &[u8], o: usize, items: &[u8]) -> Result<PowerUp> {
    let recovery = f32_at(d, o + 0x24)?;
    let item = |at: usize| match u16::try_from(i32_at(d, o + at)?) {
        Ok(id) => item(items, id),
        Err(_) => Ok(None),
    };
    Ok(PowerUp {
        id: i32_at(d, o)?,
        vfx: u32::try_from(i32_at(d, o + 0x04)?).ok(),
        items: [item(0x08)?, item(0x0C)?],
        bonus: StatBonus {
            health: f32_at(d, o + 0x10)?,
            ki: f32_at(d, o + 0x18)?,
            ki_gain: f32_at(d, o + 0x1C)?,
            stamina: f32_at(d, o + 0x20)?,
            stamina_recovery_move: recovery,
            stamina_recovery_air: recovery,
            stamina_recovery_ground: recovery,
            stamina_attack: f32_at(d, o + 0x28)?,
            stamina_defence: f32_at(d, o + 0x2C)?,
            attack: hit_rates(d, o + 0x34)?,
            defence: hit_rates(d, o + 0x44)?,
            ground_speed: f32_at(d, o + 0x54)?,
            air_speed: f32_at(d, o + 0x58)?,
            boost_speed: f32_at(d, o + 0x5C)?,
            boost_start_speed: f32_at(d, o + 0x60)?,
            stamina_break: 0.0,
            buff_time: 0.0,
            revive_health: 0.0,
            revive_energy: 0.0,
            revive_speed: 0.0,
            assist: None,
        },
        frames: f32_at(d, o + 0x68)?,
    })
}

/// The stats that an item's effect, which starts at `o`, changes.
pub(crate) fn item_bonus(d: &[u8], o: usize) -> Result<StatBonus> {
    let recovery = f32_at(d, o + 0x80)?;
    Ok(StatBonus {
        health: f32_at(d, o + 0x70)?,
        ki: f32_at(d, o + 0x74)?,
        ki_gain: f32_at(d, o + 0x78)?,
        stamina: f32_at(d, o + 0x7C)?,
        stamina_recovery_move: recovery,
        stamina_recovery_air: recovery,
        stamina_recovery_ground: recovery,
        stamina_attack: f32_at(d, o + 0x84)?,
        stamina_defence: f32_at(d, o + 0x88)?,
        ground_speed: f32_at(d, o + 0x8C)?,
        air_speed: f32_at(d, o + 0x90)?,
        boost_speed: f32_at(d, o + 0x94)?,
        boost_start_speed: f32_at(d, o + 0x98)?,
        attack: hit_rates(d, o + 0x9C)?,
        defence: hit_rates(d, o + 0xAC)?,
        stamina_break: 0.0,
        buff_time: 0.0,
        revive_health: f32_at(d, o + 0xC8)?,
        revive_energy: f32_at(d, o + 0xCC)?,
        revive_speed: f32_at(d, o + 0xD0)?,
        assist: None,
    })
}

fn item(d: &[u8], id: u16) -> Result<Option<PowerUpItem>> {
    let Some(start) = find_super_soul(d, id)? else {
        return Ok(None);
    };
    let effect = |i: usize| {
        let o = start + EFFECT_START + i * EFFECT_SIZE;
        let kind = i32_at(d, o)?;
        if kind < 0 {
            return Ok(None);
        }
        let bonus = item_bonus(d, o)?;
        Ok(Some(ItemEffect {
            kind,
            condition: i32_at(d, o + 0x04)?,
            times: i32_at(d, o + 0x08)?,
            amount: f32_at(d, o + 0x3C)?,
            values: f32s_at(d, o + 0x14)?,
            amounts: f32s_at(d, o + 0x3C)?,
            bonus,
        }))
    };
    Ok(Some(PowerUpItem {
        id,
        effects: [effect(0)?, effect(1)?, effect(2)?],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &mut [u8], o: usize, v: [u8; 4]) {
        d[o..o + 4].copy_from_slice(&v);
    }

    #[test]
    fn reads_a_row_and_its_item() {
        let mut pup = vec![0; ROW_START + 2 * ROW_SIZE];
        put(&mut pup, 0, *b"#PUP");
        put(&mut pup, 8, 2u32.to_le_bytes());
        for (row, [id, vfx, item]) in [[7, 934, -1], [12, -1, 207]].iter().enumerate() {
            let o = ROW_START + row * ROW_SIZE;
            put(&mut pup, o, i32::to_le_bytes(*id));
            put(&mut pup, o + 4, i32::to_le_bytes(*vfx));
            put(&mut pup, o + 8, i32::to_le_bytes(*item));
            put(&mut pup, o + 12, (-1i32).to_le_bytes());
            put(&mut pup, o + 0x4C, 0.5f32.to_le_bytes());
            put(&mut pup, o + 0x68, 480f32.to_le_bytes());
        }
        let mut idb = vec![0; 0x10 + 0x310];
        put(&mut idb, 0, *b"#IDB");
        put(&mut idb, 8, 1u32.to_le_bytes());
        put(&mut idb, 12, 0x10u32.to_le_bytes());
        put(&mut idb, 0x10, 207u32.to_le_bytes());
        let effect = |i: usize| 0x10 + EFFECT_START + i * EFFECT_SIZE;
        put(&mut idb, effect(1), 18i32.to_le_bytes());
        put(&mut idb, effect(1) + 0x04, 1i32.to_le_bytes());
        put(&mut idb, effect(1) + 0x08, (-1i32).to_le_bytes());
        put(&mut idb, effect(1) + 0x3C, 0.25f32.to_le_bytes());
        put(&mut idb, effect(1) + 0x88, 2f32.to_le_bytes());
        put(&mut idb, effect(2), (-1i32).to_le_bytes());

        let all = PowerUps::parse(&pup, &idb).unwrap();
        let first = all.get(7).unwrap();
        assert_eq!((first.vfx, &first.items), (Some(934), &[None, None]));
        assert_eq!(first.bonus.defence.strike_super, 0.5);
        let second = all.get(12).unwrap();
        assert_eq!((second.vfx, second.frames), (None, 480.0));
        let item = second.items[0].as_ref().unwrap();
        let armor = item.effects[1].as_ref().unwrap();
        assert_eq!(armor.kind, effect_kind::SUPER_ARMOR);
        assert_eq!(
            (armor.condition, armor.times, armor.amount),
            (ALWAYS, -1, 0.25)
        );
        assert_eq!(armor.bonus.stamina_defence, 2.0);
        assert_eq!(item.effects[2], None);
        assert!(all.get(8).is_none());
        assert!(PowerUps::parse(&pup[..0x40], &idb).is_err());
    }
}
