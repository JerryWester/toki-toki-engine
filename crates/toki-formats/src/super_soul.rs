//! Super Souls: what a fighter carries into a battle that changes its stats,
//! always or once something happens.
//!
//! `data/system/item/talisman_item.idb` lists them. Power-ups use items of the
//! same file ([`crate::power_up`]). The layout was read from `DBXV2.exe`
//! (0x1400554a0, 0x140054a20) and compared with the game's own descriptions.

use crate::Result;
use crate::bin_util::*;
use crate::chara_stats::{find_super_soul, super_soul_starts, super_soul_text};
use crate::power_up::{EFFECT_COUNT, EFFECT_SIZE, EFFECT_START, StatBonus, item_bonus};

/// Effect package and number in it. Package 0 is `BTL_CMN`, 1 is `BTL_AURA`.
pub type EffectId = (u32, u32);

/// What sets an effect off ([`SoulEffect::condition`]). [`SoulEffect::values`]
/// say more.
pub mod condition {
    pub const ALWAYS: i32 = 0;
    /// The fighter is knocked out, or would be if it did not survive that.
    pub const OWN_KO: i32 = 2;
    pub const ALLY_KO: i32 = 3;
    /// The fighter knocked someone out.
    pub const ENEMY_KO: i32 = 5;
    /// Health fell to a percentage.
    pub const HEALTH_FELL: i32 = 6;
    /// Used a skill, one of those with the numbers in the values.
    pub const SUPER: i32 = 7;
    pub const ULTIMATE: i32 = 8;
    pub const EVASIVE: i32 = 9;
    /// A skill of someone else hit the fighter, guarded or not.
    pub const HIT_BY_SUPER: i32 = 10;
    pub const HIT_BY_ULTIMATE: i32 = 11;
    pub const HIT_BY_EVASIVE: i32 = 12;
    /// Used a skill that gives a buff.
    pub const REINFORCEMENT: i32 = 13;
    /// Transformed. Without a time it lasts as long as the transformation.
    pub const AWOKEN: i32 = 14;
    /// Got back up after a knockout, or an ally or an enemy did.
    pub const REVIVED: i32 = 15;
    pub const ALLY_REVIVED: i32 = 16;
    pub const ENEMY_REVIVED: i32 = 17;
    /// Seconds since the battle began.
    pub const BATTLE_TIME: i32 = 20;
    /// As long as a gauge has at least a percentage.
    pub const HEALTH_ABOVE: i32 = 21;
    pub const KI_ABOVE: i32 = 22;
    pub const STAMINA_ABOVE: i32 = 23;
    /// As long as it has at most that.
    pub const HEALTH_BELOW: i32 = 24;
    pub const KI_BELOW: i32 = 25;
    pub const STAMINA_BELOW: i32 = 26;
    /// Survived a knockout.
    pub const SURVIVED: i32 = 27;
    /// Let go of a charged ki blast.
    pub const CHARGED_KI_BLAST: i32 = 30;
    /// The second value is how many frames have to pass before the next one
    /// counts.
    pub const JUST_GUARD: i32 = 33;
    /// A skill hit someone, guarded or not: any, or one with a number in the
    /// values. Their fraction is how many tens of seconds have to pass before
    /// the next hit counts.
    pub const SUPER_HIT: i32 = 38;
    pub const ULTIMATE_HIT: i32 = 39;
    pub const EVASIVE_HIT: i32 = 40;
    /// A charged ki blast hit someone who did not guard. The second value is
    /// how many frames have to pass between hits of [`RAPID_KI_BLAST`].
    ///
    /// [`RAPID_KI_BLAST`]: super::RAPID_KI_BLAST
    pub const CHARGED_KI_BLAST_HIT: i32 = 41;
    pub const HEAVY_SMASH_HIT: i32 = 42;
    /// Waits like [`JUST_GUARD`].
    pub const CHARGED_ATTACK_HIT: i32 = 44;
    pub const GUARD_BROKEN: i32 = 46;
    /// As long as the skill plays.
    pub const DURING_SUPER: i32 = 48;
    pub const DURING_ULTIMATE: i32 = 49;
    pub const DURING_EVASIVE: i32 = 50;
    /// While knocked out.
    pub const KNOCKED_OUT: i32 = 53;
    /// The ki has come up to a percentage.
    pub const KI_FULL: i32 = 92;
    /// Locked on to an enemy.
    pub const LOCKED_ON: i32 = 94;
    /// As long as the target has less ki, or more.
    pub const MORE_KI_THAN_TARGET: i32 = 95;
    pub const LESS_KI_THAN_TARGET: i32 = 96;
    /// Used at least this much ki at once.
    pub const KI_USED: i32 = 98;
    /// The target used a skill.
    pub const TARGET_SUPER: i32 = 109;
    pub const TARGET_ULTIMATE: i32 = 110;
    pub const TARGET_EVASIVE: i32 = 111;
    /// The target's health is at most a percentage.
    pub const TARGET_HEALTH_BELOW: i32 = 130;
}

/// Who gets the effect ([`SoulEffect::target`]).
pub mod target {
    pub const OWN: i32 = 0;
    /// The fighter and its allies.
    pub const TEAM: i32 = 1;
    /// All enemies.
    pub const ENEMIES: i32 = 2;
    /// Everyone but the fighter.
    pub const OTHERS: i32 = 3;
    pub const EVERYONE: i32 = 4;
    /// Who the fighter hit, or whose hit it guarded.
    pub const OPPONENT: i32 = 5;
    /// The same, or the target if there was no hit.
    pub const ENEMY: i32 = 6;
}

/// The ki blast whose charged version is many small shots (`1081_CMN_RSH`).
pub const RAPID_KI_BLAST: i32 = 1081;

#[derive(Debug, Clone, PartialEq)]
pub struct SoulEffect {
    /// See [`crate::power_up::effect_kind`]; 0 only changes stats.
    pub kind: i32,
    /// See [`condition`].
    pub condition: i32,
    /// How often it can start, or -1 for no end.
    pub times: i32,
    /// Starting again adds to what already works.
    pub stacks: bool,
    /// How long it works, in frames of 1/60 second. `None` is until its
    /// condition ends, if that can.
    pub frames: Option<f32>,
    /// -1 for those that are not used.
    pub values: [f32; 6],
    /// In how many of 100 cases it starts, if not in all.
    pub chance: Option<i32>,
    /// How much of it. Most kinds use the first one alone.
    pub amounts: [f32; 6],
    /// See [`target`].
    pub target: i32,
    /// Shows once when it starts.
    pub start_vfx: Option<EffectId>,
    /// Shows as long as it works.
    pub lasting_vfx: Option<EffectId>,
    /// Which picture of `STATES_3` the HUD shows for it.
    pub icon: u32,
    pub bonus: StatBonus,
}

impl SoulEffect {
    pub fn amount(&self) -> f32 {
        self.amounts[0]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SuperSoul {
    pub id: u16,
    pub name: String,
    pub effects: Vec<SoulEffect>,
}

impl SuperSoul {
    /// The numbers of all items in the file.
    pub fn numbers(idb: &[u8]) -> Result<Vec<u16>> {
        super_soul_starts(idb)?.map(|o| u16_at(idb, o)).collect()
    }

    /// `name` finds the text for a number. `None` if there is no such item.
    pub fn parse(
        idb: &[u8],
        id: u16,
        name: impl FnOnce(u16) -> Option<String>,
    ) -> Result<Option<Self>> {
        let Some(start) = find_super_soul(idb, id)? else {
            return Ok(None);
        };
        let effects = (0..EFFECT_COUNT)
            .filter_map(|i| effect(idb, start + EFFECT_START + i * EFFECT_SIZE).transpose())
            .collect::<Result<_>>()?;
        let name = super_soul_text(idb, id)?.and_then(name);
        Ok(Some(Self {
            id,
            name: name.unwrap_or_else(|| format!("Super Soul {id}")),
            effects,
        }))
    }
}

fn effect(d: &[u8], o: usize) -> Result<Option<SoulEffect>> {
    let kind = i32_at(d, o)?;
    if kind < 0 {
        return Ok(None);
    }
    let vfx = |at: usize| {
        let package = u32::try_from(i32_at(d, o + at)?).ok();
        Ok::<_, crate::FormatError>(package.zip(u32::try_from(i32_at(d, o + at + 4)?).ok()))
    };
    let seconds = f32_at(d, o + 0x10)?;
    Ok(Some(SoulEffect {
        kind,
        condition: i32_at(d, o + 0x04)?,
        times: i32_at(d, o + 0x08)?,
        stacks: i32_at(d, o + 0x0C)? != 0,
        frames: (seconds > 0.0).then_some(seconds * 60.0),
        values: f32s_at(d, o + 0x14)?,
        chance: Some(i32_at(d, o + 0x2C)?).filter(|c| (1..100).contains(c)),
        amounts: f32s_at(d, o + 0x3C)?,
        target: i32_at(d, o + 0x6C)?,
        start_vfx: vfx(0x54)?,
        lasting_vfx: vfx(0x5C)?,
        icon: if i32_at(d, o + 0x38)? == 1 { 5 } else { 6 },
        bonus: item_bonus(d, o)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_item() {
        let mut idb = vec![0; 0x10 + 0x310];
        let mut put = |o: usize, v: [u8; 4]| idb[o..o + 4].copy_from_slice(&v);
        put(0, *b"#IDB");
        put(8, 1u32.to_le_bytes());
        put(12, 0x10u32.to_le_bytes());
        put(0x10, 102u32.to_le_bytes());
        put(0x14, 33u32.to_le_bytes());
        let at = |i: usize| 0x10 + EFFECT_START + i * EFFECT_SIZE;
        put(at(0), (-1i32).to_le_bytes());
        put(at(1) + 0x04, condition::HEALTH_BELOW.to_le_bytes());
        put(at(1) + 0x08, (-1i32).to_le_bytes());
        put(at(1) + 0x10, (-1f32).to_le_bytes());
        put(at(1) + 0x14, 25f32.to_le_bytes());
        put(at(1) + 0x58, 70i32.to_le_bytes());
        put(at(1) + 0x60, (-1i32).to_le_bytes());
        put(at(1) + 0x9C, 0.1f32.to_le_bytes());
        put(at(2), 3i32.to_le_bytes());
        put(at(2) + 0x10, 0.5f32.to_le_bytes());
        put(at(2) + 0x2C, 20i32.to_le_bytes());
        put(at(2) + 0x3C, 0.2f32.to_le_bytes());

        let name = |text| (text == 33).then(|| "Go!".to_owned());
        let soul = SuperSoul::parse(&idb, 102, name).unwrap().unwrap();
        assert_eq!((soul.name.as_str(), soul.effects.len()), ("Go!", 2));
        let [below, ki] = &soul.effects[..] else {
            unreachable!()
        };
        assert_eq!((below.condition, below.values[0]), (24, 25.0));
        assert_eq!((below.times, below.frames), (-1, None));
        assert_eq!((below.start_vfx, below.lasting_vfx), (Some((0, 70)), None));
        assert_eq!((below.icon, below.bonus.attack.basic_melee), (6, 0.1));
        assert_eq!((ki.kind, ki.frames, ki.amount()), (3, Some(30.0), 0.2));
        assert_eq!((below.chance, ki.chance), (None, Some(20)));
        assert_eq!(SuperSoul::numbers(&idb).unwrap(), [102]);
        assert!(SuperSoul::parse(&idb, 7, name).unwrap().is_none());
        assert!(SuperSoul::parse(&idb[..0x100], 102, name).is_err());
    }
}
