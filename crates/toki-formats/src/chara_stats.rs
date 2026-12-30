//! What a fighter starts a battle with: health, ki, stamina, attack, defence
//! and speeds.
//!
//! `SpecParamSystem::SetupStats` (0x140295890) in the decomp works them out
//! from two tables: `parameter_spec_char.psc` has the rates of each costume and
//! `level_character_parameter.lcp` the values of each level.

use crate::bin_util::*;
use crate::{FormatError, Result};

/// The values of each level.
pub const LEVEL_PARAM_PATH: &str = "data/system/level_character_parameter.lcp";
/// Values that are the same for every fighter.
pub const BATTLE_SETTING_PATH: &str = "data/system/setting.stg";
/// The most ki and stamina a fighter can have (`EventMobSpec::ApplyStats`).
const GAUGE_LIMIT: f32 = 1500.0;
/// Which of the two groups of the `.psc` a battle uses. The game takes 1 in some
/// battle modes (9 to 16, 26, 28 and 29 in 0x140850b50) and 0 in the others.
/// Which modes those are is not known, but the health and ki that its scouter
/// shows for Goku and Vegeta at level 199 are those of group 1.
const PSC_GROUP: usize = 1;
/// The level of every fighter, until there is a way to choose one.
pub const FIGHTER_LEVEL: u32 = 199;

pub(crate) const PSC_ENTRY_SIZE: usize = 0x0C;
pub(crate) const PSC_SPEC_SIZE: usize = 0xC8;
const LCP_ENTRY_SIZE: usize = 8;
/// One level in the `.lcp`: 32 floats (`Game::Common::LevelValue`).
const LCP_LEVEL_SIZE: usize = 0x80;

/// Four values of the attack or defence, one for each kind of hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitRates {
    pub basic_melee: f32,
    pub basic_ki_blast: f32,
    pub strike_super: f32,
    pub ki_blast_super: f32,
}

impl HitRates {
    pub const ONE: Self = Self {
        basic_melee: 1.0,
        basic_ki_blast: 1.0,
        strike_super: 1.0,
        ki_blast_super: 1.0,
    };
    pub const ZERO: Self = Self {
        basic_melee: 0.0,
        basic_ki_blast: 0.0,
        strike_super: 0.0,
        ki_blast_super: 0.0,
    };

    fn zip(self, other: Self, f: impl Fn(f32, f32) -> f32) -> Self {
        Self {
            basic_melee: f(self.basic_melee, other.basic_melee),
            basic_ki_blast: f(self.basic_ki_blast, other.basic_ki_blast),
            strike_super: f(self.strike_super, other.strike_super),
            ki_blast_super: f(self.ki_blast_super, other.ki_blast_super),
        }
    }
}

/// The stats of a fighter at the start of a battle (`MobStatsB0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaStats {
    /// `+0x54`.
    pub health: f32,
    /// `+0x60`, 100 for each bar.
    pub ki: f32,
    /// `+0x74`: scales the ki a hit gives.
    pub ki_gain: f32,
    /// `+0xc0`, 100 for each bar.
    pub stamina: f32,
    /// `+0xc4`: stamina that comes back in a frame of 1/60 second.
    pub stamina_recovery_move: f32,
    /// `+0xc8`: the same while hovering in place.
    pub stamina_recovery_air: f32,
    /// `+0xcc`: the same while standing.
    pub stamina_recovery_ground: f32,
    /// `+0xd0`, `+0xd4`: scale the stamina a hit takes from the other, and
    /// from this fighter.
    pub stamina_attack: f32,
    pub stamina_defence: f32,
    /// `+0x88` to `+0x94`: scale the damage a hit does.
    pub attack: HitRates,
    /// `+0x98` to `+0xa4`: scale the damage a hit does to this fighter, so
    /// less is better.
    pub defence: HitRates,
    /// `+0x128`, `+0x12c`: how fast the fighter moves on the ground and in the
    /// air, as a share of the speed of its actions.
    pub ground_speed: f32,
    pub air_speed: f32,
    /// `+0x13c`, `+0x140`: the boost dash, whose actions 13 to 20 have a speed
    /// of their own.
    pub boost_speed: f32,
    pub boost_start_speed: f32,
    /// `+0x2fc`: seconds that a stamina break lasts with 300 stamina.
    pub stamina_break: f32,
    /// How long power-ups last on it, as a share of their own time
    /// (`SpecParamSystem::GetPowerUp`). Only one character has more than 1.
    pub buff_time: f32,
    /// `+0xe8`: percentage of the health that a revival gives.
    pub revive_health: f32,
    /// `+0xec`: what the revival gauge takes to fill up.
    pub revive_energy: f32,
    /// `+0xf0`: how much of that the fighter gives in a frame, to an ally or
    /// itself.
    pub revive_speed: f32,
    /// What it gives to an ally while it is out itself.
    pub assist: Option<Assist>,
}

/// What a fighter that is out gives to an ally in each frame that it assists
/// (`Mob::GiveSupport`, 0x1400e7500).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Assist {
    Ki(f32),
    Stamina(f32),
    Health(f32),
    /// Scales the damage that the ally takes.
    Defence(f32),
    /// Scales the damage that it does.
    Attack(f32),
    /// Scales how fast it moves.
    Speed(f32),
}

impl Assist {
    /// In the order of the kinds in the `.psc` (`+0x9c`). The amounts follow
    /// there, and are the last six values of a level.
    const KINDS: [fn(f32) -> Self; 6] = [
        Self::Ki,
        Self::Stamina,
        Self::Health,
        Self::Defence,
        Self::Attack,
        Self::Speed,
    ];
}

impl CharaStats {
    pub const ZERO: Self = Self {
        health: 0.0,
        ki: 0.0,
        ki_gain: 0.0,
        stamina: 0.0,
        stamina_recovery_move: 0.0,
        stamina_recovery_air: 0.0,
        stamina_recovery_ground: 0.0,
        stamina_attack: 0.0,
        stamina_defence: 0.0,
        attack: HitRates::ZERO,
        defence: HitRates::ZERO,
        ground_speed: 0.0,
        air_speed: 0.0,
        boost_speed: 0.0,
        boost_start_speed: 0.0,
        stamina_break: 0.0,
        buff_time: 0.0,
        revive_health: 0.0,
        revive_energy: 0.0,
        revive_speed: 0.0,
        assist: None,
    };

    fn zip(self, other: Self, f: impl Fn(f32, f32) -> f32) -> Self {
        let by = |of: fn(&Self) -> f32| f(of(&self), of(&other));
        Self {
            health: by(|s| s.health),
            ki: by(|s| s.ki),
            ki_gain: by(|s| s.ki_gain),
            stamina: by(|s| s.stamina),
            stamina_recovery_move: by(|s| s.stamina_recovery_move),
            stamina_recovery_air: by(|s| s.stamina_recovery_air),
            stamina_recovery_ground: by(|s| s.stamina_recovery_ground),
            stamina_attack: by(|s| s.stamina_attack),
            stamina_defence: by(|s| s.stamina_defence),
            attack: self.attack.zip(other.attack, &f),
            defence: self.defence.zip(other.defence, &f),
            ground_speed: by(|s| s.ground_speed),
            air_speed: by(|s| s.air_speed),
            boost_speed: by(|s| s.boost_speed),
            boost_start_speed: by(|s| s.boost_start_speed),
            stamina_break: by(|s| s.stamina_break),
            buff_time: by(|s| s.buff_time),
            revive_health: by(|s| s.revive_health),
            revive_energy: by(|s| s.revive_energy),
            revive_speed: by(|s| s.revive_speed),
            assist: self.assist,
        }
    }

    /// Two changes together.
    pub fn plus(self, other: Self) -> Self {
        self.zip(other, |a, b| a + b)
    }

    pub fn times(self, factor: f32) -> Self {
        self.zip(self, |a, _| a * factor)
    }

    /// These stats changed by the sum of all bonuses (0x140057b20 in the exe).
    pub fn with_bonus(self, bonus: Self) -> Self {
        let changed = self.zip(bonus, |own, share| own * (1.0 + share));
        Self {
            ki: changed.ki.clamp(0.0, GAUGE_LIMIT),
            stamina: changed.stamina.clamp(0.0, GAUGE_LIMIT),
            ..changed
        }
    }
}

/// The part of `setting.stg` that the engine uses (0x1402f5220 in the exe).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BattleSetting {
    /// `+0x14`: what being slowed adds to the speeds, as a share of them.
    pub slow: f32,
    /// `+0x18`: the seconds that a fighter stays candy.
    pub candy_seconds: f32,
    /// `+0x1c`: how fast poison takes health.
    pub poison: f32,
    /// `+0x24`: the most stamina a fighter can have.
    pub max_stamina: f32,
    /// `+0x68`: the entry of the common hits that puts a fighter to sleep
    /// without an attacker.
    pub sleep_hit: i32,
    /// `+0xec`: how much longer a stamina break lasts with that much stamina
    /// than with 300.
    pub break_rate: f32,
}

impl BattleSetting {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#STG")?;
        if u16_at(d, 0x06)? != 6 {
            return Err(FormatError::Unsupported("#STG version"));
        }
        Ok(Self {
            slow: f32_at(d, 0x14)?,
            candy_seconds: f32_at(d, 0x18)?,
            poison: f32_at(d, 0x1C)?,
            max_stamina: f32_at(d, 0x24)?,
            sleep_hit: u32_at(d, 0x68)? as i32,
            break_rate: f32_at(d, 0xEC)?,
        })
    }
}

/// Where the values of a character's costumes start in
/// `parameter_spec_char.psc`.
fn costume_specs(psc: &[u8], chara: i32) -> Result<impl Iterator<Item = usize> + Clone> {
    expect_magic(psc, b"#PSC")?;
    let start = u16_at(psc, 0x06)? as usize;
    let count = u32_at(psc, 0x08)? as usize;
    let groups = u32_at(psc, 0x10)? as usize;
    let table_len = count.saturating_mul(groups).saturating_mul(PSC_ENTRY_SIZE);
    check(psc, start, table_len)?;
    // The specs of all entries follow the entry table in order.
    let mut spec = start + table_len;
    let mut found = 0;
    let group = PSC_GROUP.min(groups.saturating_sub(1)) * count;
    for i in 0..count * groups {
        let entry = start + i * PSC_ENTRY_SIZE;
        let specs = u32_at(psc, entry + 4)? as usize;
        if i >= group && i32_at(psc, entry)? == chara {
            check(psc, spec, specs.saturating_mul(PSC_SPEC_SIZE))?;
            found = specs;
            break;
        }
        spec = spec.saturating_add(specs.saturating_mul(PSC_SPEC_SIZE));
    }
    Ok((0..found).map(move |i| spec + i * PSC_SPEC_SIZE))
}

/// Where a costume's values start. A costume without an entry of its own gets
/// the character's first one.
pub(crate) fn costume_spec(psc: &[u8], chara: i32, costume: i32) -> Result<Option<usize>> {
    let mut specs = costume_specs(psc, chara)?;
    let own = |o: &usize| i32_at(psc, *o).is_ok_and(|c| c == costume);
    Ok(specs.clone().find(own).or_else(|| specs.next()))
}

/// The item number of the Super Soul that a costume has.
pub fn super_soul(psc: &[u8], chara: i32, costume: i32) -> Result<Option<u16>> {
    let Some(spec) = costume_spec(psc, chara, costume)? else {
        return Ok(None);
    };
    Ok(u16::try_from(i32_at(psc, spec + 0xB8)?).ok())
}

/// `talisman_item.idb`, which lists the Super Souls.
pub const SUPER_SOUL_PATH: &str = "data/system/item/talisman_item.idb";

/// Where each Super Soul is in `talisman_item.idb`.
pub(crate) fn super_soul_starts(idb: &[u8]) -> Result<impl Iterator<Item = usize> + use<>> {
    const ITEM_SIZE: usize = 0x310;
    expect_magic(idb, b"#IDB")?;
    let count = u32_at(idb, 0x08)? as usize;
    let start = u32_at(idb, 0x0C)? as usize;
    check(idb, start, count.saturating_mul(ITEM_SIZE))?;
    Ok((0..count).map(move |i| start + i * ITEM_SIZE))
}

/// Where the one with this number is.
pub(crate) fn find_super_soul(idb: &[u8], item: u16) -> Result<Option<usize>> {
    let mut items = super_soul_starts(idb)?;
    Ok(items.find(|&at| u16_at(idb, at).is_ok_and(|number| number == item)))
}

/// The number in the name of a Super Soul's text (`talisman_NNN`).
pub fn super_soul_text(idb: &[u8], item: u16) -> Result<Option<u16>> {
    let found = find_super_soul(idb, item)?;
    found.map(|at| u16_at(idb, at + 4)).transpose()
}

/// The six values of the chart on the character screen: health, ki, stamina,
/// basic attacks, strikes and ki blasts, where the end of the chart is 200.
/// `SpecParamSystem::GetStatSheet` (0x140295180) and 0x1405b3230 in the exe,
/// for fighters that are not created ones. `None` if the character is not in
/// the table.
pub fn stat_chart(
    [psc, lcp, setting, super_souls]: [&[u8]; 4],
    chara: i32,
    costume: i32,
    level: u32,
) -> Result<Option<[i32; 6]>> {
    let Some(spec) = costume_spec(psc, chara, costume)? else {
        return Ok(None);
    };
    let soul = u16::try_from(i32_at(psc, spec + 0xB8)?).ok();
    let files = [psc, lcp, setting, super_souls];
    chart(files, spec, level, soul, &CharaStats::ZERO).map(Some)
}

/// The chart of a created character. `extra` is as for [`avatar_stats`]. That
/// the game adds it up the same way is a guess.
pub fn avatar_chart(
    files: [&[u8]; 4],
    chara: i32,
    body: i32,
    level: u32,
    extra: &CharaStats,
    super_soul: Option<u16>,
) -> Result<Option<[i32; 6]>> {
    let spec = costume_spec(files[0], chara, body)?;
    spec.map(|spec| chart(files, spec, level, super_soul, extra))
        .transpose()
}

/// Of the values that start at `spec`.
fn chart(
    [psc, lcp, setting, super_souls]: [&[u8]; 4],
    spec: usize,
    level: u32,
    super_soul: Option<u16>,
    extra: &CharaStats,
) -> Result<[i32; 6]> {
    let extra = [
        extra.health,
        extra.ki,
        extra.stamina,
        extra.attack.basic_melee,
        extra.attack.strike_super,
        extra.attack.ki_blast_super,
    ];
    /// How much of the ki and stamina is left out: every fighter has it.
    const LEFT_OUT: [f32; 6] = [0.0, 200.0, 200.0, 0.0, 0.0, 0.0];
    const END: f32 = 200.0;
    /// Where the rate is in the costume's values and in the Super Soul, and
    /// the number of the level's value.
    const PARTS: [(usize, usize, usize); 6] = [
        (0x18, 0xB0, 0),
        (0x20, 0xB4, 1),
        (0x34, 0xBC, 3),
        (0x50, 0xDC, 7),
        (0x58, 0xE4, 9),
        (0x5C, 0xE8, 10),
    ];
    let of_level = level_values(lcp, level)?;
    BattleSetting::parse(setting)?;
    let ends: [f32; 6] = f32s_at(setting, 0x20)?;
    let soul = super_soul.map(|item| find_super_soul(super_souls, item));
    let soul = soul.transpose()?.flatten();
    let mut values = [0; 6];
    for (i, (rate, bonus, value)) in PARTS.into_iter().enumerate() {
        let bonus = soul.map_or(Ok(0.0), |at| f32_at(super_souls, at + bonus))?;
        let sum = (f32_at(psc, spec + rate)? + 1.0 + extra[i] + bonus) * of_level[value];
        values[i] = ((sum - LEFT_OUT[i]) / (ends[i] - LEFT_OUT[i]) * END) as i32;
    }
    Ok(values)
}

/// The costumes that have values of their own.
pub fn costumes(psc: &[u8], chara: i32) -> Result<Vec<i32>> {
    costume_specs(psc, chara)?.map(|o| i32_at(psc, o)).collect()
}

/// The 32 values of a level (0x1402c5cd0, 0x1402c5d70). The first level is 1,
/// and 0 counts as 1. The game does not check for a level past the last; here
/// it gets the last one's.
fn level_values(lcp: &[u8], level: u32) -> Result<[f32; 32]> {
    expect_magic(lcp, b"#LCP")?;
    let start = u16_at(lcp, 0x06)? as usize;
    let count = u32_at(lcp, 0x08)? as usize;
    let last = count
        .checked_sub(1)
        .ok_or(FormatError::Unsupported("#LCP without levels"))?;
    // The values follow an entry table with one entry to spare.
    let values = start.saturating_add((count + 1).saturating_mul(LCP_ENTRY_SIZE));
    let index = (level.max(1) - 1) as usize;
    let o = values.saturating_add(index.min(last).saturating_mul(LCP_LEVEL_SIZE));
    f32s_at(lcp, o)
}

/// The stats of a costume at a level. `None` if the character is not in the
/// table. For what attribute points and equipment add see [`avatar_stats`];
/// Super Souls are in [`crate::super_soul`].
pub fn chara_stats(
    psc: &[u8],
    lcp: &[u8],
    chara: i32,
    costume: i32,
    level: u32,
) -> Result<Option<CharaStats>> {
    let of_level = level_values(lcp, level)?;
    let Some(spec) = costume_spec(psc, chara, costume)? else {
        return Ok(None);
    };
    stats_of(psc, spec, &of_level).map(Some)
}

/// Shares of the level's values that the stats of the character screen get on
/// top: health, ki, stamina, basic attacks, strikes and ki blasts.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StatRates(pub [f32; 6]);

impl StatRates {
    /// As a change of all stats. Basic attacks are blows and ki blasts.
    pub fn bonus(self) -> CharaStats {
        let [health, ki, stamina, basic, strike, ki_blast] = self.0;
        CharaStats {
            health,
            ki,
            stamina,
            attack: HitRates {
                basic_melee: basic,
                basic_ki_blast: basic,
                strike_super: strike,
                ki_blast_super: ki_blast,
            },
            ..CharaStats::ZERO
        }
    }
}

/// What each number of attribute points is worth.
pub const ATTRIBUTE_PATH: &str = "data/system/parameter_spec_avater.psa";

/// What the attribute points of a created character add
/// (`SpecParamSystem::GetAttributeRates`, 0x140296d90). The order is that of
/// [`crate::excac::Character::points`].
pub fn attribute_rates(psa: &[u8], points: [i32; 6]) -> Result<StatRates> {
    const ROW_SIZE: usize = 24;
    expect_magic(psa, b"#PSA")?;
    let start = u16_at(psa, 0x06)? as usize;
    let last = u32_at(psa, 0x08)? as usize;
    // As in the `.lcp`, the rows follow a table with an entry for each, and
    // there is one row more than the count says.
    let rows = start.saturating_add((last + 1).saturating_mul(LCP_ENTRY_SIZE));
    let [health, ki, basic, strike, ki_blast, stamina] = points;
    let mut rates = StatRates::default();
    let columns = [health, ki, stamina, basic, strike, ki_blast];
    for (i, (rate, points)) in rates.0.iter_mut().zip(columns).enumerate() {
        let row = usize::try_from(points).unwrap_or(0).min(last);
        *rate = f32_at(psa, rows + row * ROW_SIZE + 4 * i)?;
    }
    Ok(rates)
}

/// The stats of a created character. `extra` is what its attribute points and
/// its clothes or QQ Bang add to the rates of its body.
pub fn avatar_stats(
    psc: &[u8],
    lcp: &[u8],
    chara: i32,
    body: i32,
    level: u32,
    extra: &CharaStats,
) -> Result<Option<CharaStats>> {
    let Some(own) = chara_stats(psc, lcp, chara, body, level)? else {
        return Ok(None);
    };
    let of_level = stats_of(&[0; PSC_SPEC_SIZE], 0, &level_values(lcp, level)?)?;
    let sum = own.plus(of_level.zip(*extra, |value, share| value * share));
    Ok(Some(CharaStats {
        ki: sum.ki.clamp(0.0, GAUGE_LIMIT),
        stamina: sum.stamina.clamp(0.0, GAUGE_LIMIT),
        ..sum
    }))
}

/// The stats of a character that is not in the table: all of its rates are 1
/// (0x140294640), so it has twice the values of the level. The only one is the
/// first stage of Broly (DB Super), which no command of the skill starts.
pub fn unlisted_stats(lcp: &[u8], level: u32) -> Result<CharaStats> {
    let mut spec = [0; PSC_SPEC_SIZE];
    for rate in spec[0x18..0xB8].as_chunks_mut().0 {
        *rate = 1f32.to_le_bytes();
    }
    spec[0xC4..].copy_from_slice(&8f32.to_le_bytes());
    stats_of(&spec, 0, &level_values(lcp, level)?)
}

/// The stats from the values that start at `spec`.
fn stats_of(psc: &[u8], spec: usize, of_level: &[f32; 32]) -> Result<CharaStats> {
    // The rates count from 0 in the file.
    let stat = |rate: usize, value: usize| -> Result<f32> {
        Ok((f32_at(psc, spec + rate)? + 1.0) * of_level[value])
    };
    // The file has it for each second.
    let recovery = |rate: usize| Ok::<_, FormatError>(stat(rate, 4)? / 60.0);
    let hits = |rate: usize, value: usize| {
        Ok::<_, FormatError>(HitRates {
            basic_melee: stat(rate, value)?,
            basic_ki_blast: stat(rate + 4, value + 1)?,
            strike_super: stat(rate + 8, value + 2)?,
            ki_blast_super: stat(rate + 12, value + 3)?,
        })
    };
    Ok(CharaStats {
        health: stat(0x18, 0)?,
        ki: stat(0x20, 1)?.min(GAUGE_LIMIT),
        ki_gain: stat(0x24, 2)?,
        stamina: stat(0x34, 3)?.min(GAUGE_LIMIT),
        stamina_recovery_move: recovery(0x38)?,
        stamina_recovery_air: recovery(0x3C)?,
        stamina_recovery_ground: recovery(0x40)?,
        stamina_attack: stat(0x44, 5)?,
        stamina_defence: stat(0x48, 6)?,
        attack: hits(0x50, 7)?,
        defence: hits(0x60, 11)?,
        ground_speed: stat(0x70, 15)?,
        air_speed: stat(0x74, 16)?,
        boost_speed: stat(0x78, 17)?,
        boost_start_speed: stat(0x7C, 18)?,
        stamina_break: f32_at(psc, spec + 0xC4)?,
        buff_time: f32_at(psc, spec + 0x84)? + 1.0,
        revive_health: stat(0x8C, 22)?,
        revive_energy: stat(0x90, 23)?,
        revive_speed: stat(0x94, 24)?,
        assist: match usize::try_from(i32_at(psc, spec + 0x9C)?) {
            Ok(kind) if kind < Assist::KINDS.len() => {
                Some(Assist::KINDS[kind](stat(0xA0 + 4 * kind, 26 + kind)?))
            }
            _ => None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &mut [u8], o: usize, v: [u8; 4]) {
        d[o..o + 4].copy_from_slice(&v);
    }

    fn header(magic: &[u8; 4], start: u16, count: i32, len: usize) -> Vec<u8> {
        let mut d = vec![0; len];
        d[..4].copy_from_slice(magic);
        d[6..8].copy_from_slice(&start.to_le_bytes());
        put(&mut d, 8, count.to_le_bytes());
        d
    }

    /// Character 5 with costumes 0 and 3 in the second group, where every rate of
    /// the second costume is 0.5. The first group has one costume, 7.
    fn psc() -> Vec<u8> {
        let start = 20 + 2 * PSC_ENTRY_SIZE;
        let mut d = header(b"#PSC", 20, 1, start + 3 * PSC_SPEC_SIZE);
        put(&mut d, 0x10, 2i32.to_le_bytes());
        for (entry, specs) in [(20, 1i32), (20 + PSC_ENTRY_SIZE, 2)] {
            put(&mut d, entry, 5i32.to_le_bytes());
            put(&mut d, entry + 4, specs.to_le_bytes());
        }
        put(&mut d, start, 7i32.to_le_bytes());
        let second = start + 2 * PSC_SPEC_SIZE;
        put(&mut d, second, 3i32.to_le_bytes());
        for o in (0x18..0x80).step_by(4) {
            put(&mut d, second + o, 0.5f32.to_le_bytes());
        }
        put(&mut d, second + 0xC4, 8.0f32.to_le_bytes());
        d
    }

    /// Two levels; value `i` of level `n` is `100 * n + i`.
    fn lcp() -> Vec<u8> {
        let values = 16 + 3 * LCP_ENTRY_SIZE;
        let mut d = header(b"#LCP", 16, 2, values + 2 * LCP_LEVEL_SIZE);
        for i in 0..64 {
            let v = (100 * (i / 32 + 1) + i % 32) as f32;
            put(&mut d, values + i * 4, v.to_le_bytes());
        }
        d
    }

    #[test]
    fn a_character_without_values_has_twice_those_of_the_level() {
        let of_level = level_values(&lcp(), 2).unwrap();
        let s = unlisted_stats(&lcp(), 2).unwrap();
        assert_eq!(s.attack.strike_super, 2.0 * of_level[9]);
        assert_eq!(s.boost_start_speed, 2.0 * of_level[18]);
        assert_eq!((s.stamina_break, s.buff_time), (8.0, 2.0));
    }

    #[test]
    fn stats_are_the_costumes_rates_times_the_levels_values() {
        let s = chara_stats(&psc(), &lcp(), 5, 3, 2).unwrap().unwrap();
        assert_eq!((s.health, s.ki, s.ki_gain), (300.0, 301.5, 303.0));
        assert_eq!((s.stamina, s.stamina_recovery_move), (304.5, 306.0 / 60.0));
        assert_eq!((s.stamina_attack, s.stamina_defence), (307.5, 309.0));
        assert_eq!(
            (s.attack.basic_melee, s.attack.ki_blast_super),
            (310.5, 315.0)
        );
        assert_eq!(
            (s.defence.basic_melee, s.defence.ki_blast_super),
            (316.5, 321.0)
        );
        assert_eq!((s.ground_speed, s.boost_start_speed), (322.5, 327.0));
        assert_eq!((s.revive_health, s.revive_speed), (222.0, 224.0));
        assert_eq!(s.stamina_break, 8.0);
    }

    #[test]
    fn attribute_points_and_equipment_add_to_the_rates() {
        let rows = 0x10 + 3 * LCP_ENTRY_SIZE;
        let mut psa = header(b"#PSA", 0x10, 2, rows + 3 * 24);
        for i in 0..18 {
            put(&mut psa, rows + 4 * i, (i as f32).to_le_bytes());
        }
        // Health, ki, basic, strike, ki blast, stamina; there is no third row.
        let rates = attribute_rates(&psa, [0, 1, 0, 1, 2, 9]).unwrap();
        assert_eq!(rates.0, [0.0, 7.0, 14.0, 3.0, 10.0, 17.0]);

        let extra = StatRates([0.5, 0.0, 0.0, 1.0, 0.0, 0.25]).bonus();
        let s = avatar_stats(&psc(), &lcp(), 5, 3, 2, &extra);
        let s = s.unwrap().unwrap();
        assert_eq!((s.health, s.ki), (2.0 * 200.0, 1.5 * 201.0));
        assert_eq!(s.attack.basic_melee, 2.5 * 207.0);
        assert_eq!(s.attack.ki_blast_super, 1.75 * 210.0);
        assert_eq!(s.stamina_break, 8.0);
    }

    #[test]
    fn ki_and_stamina_have_a_limit() {
        let mut lcp = lcp();
        for value in [0, 1, 3] {
            let o = 16 + 3 * LCP_ENTRY_SIZE + value * 4;
            put(&mut lcp, o, 2000.0f32.to_le_bytes());
        }
        let s = chara_stats(&psc(), &lcp, 5, 0, 1).unwrap().unwrap();
        assert_eq!((s.health, s.ki, s.stamina), (2000.0, 1500.0, 1500.0));
    }

    #[test]
    fn levels_count_from_one_and_stop_at_the_last() {
        let health = |level| {
            chara_stats(&psc(), &lcp(), 5, 0, level)
                .unwrap()
                .unwrap()
                .health
        };
        assert_eq!([0, 1, 2, 3].map(health), [100.0, 100.0, 200.0, 200.0]);
    }

    #[test]
    fn another_costume_falls_back_to_the_first() {
        let health = |chara, costume| {
            chara_stats(&psc(), &lcp(), chara, costume, 1)
                .unwrap()
                .map(|s| s.health)
        };
        assert_eq!(health(5, 9), Some(100.0));
        assert_eq!(health(6, 0), None);
        assert_eq!(costumes(&psc(), 5).unwrap(), [0, 3]);
    }

    #[test]
    fn finds_the_text_of_a_super_soul() {
        let mut psc = psc();
        let spec = costume_spec(&psc, 5, 3).unwrap().unwrap();
        put(&mut psc, spec + 0xB8, 7i32.to_le_bytes());
        assert_eq!(super_soul(&psc, 5, 3).unwrap(), Some(7));
        put(&mut psc, spec + 0xB8, (-1i32).to_le_bytes());
        assert_eq!(super_soul(&psc, 5, 3).unwrap(), None);
        assert_eq!(super_soul(&psc, 6, 3).unwrap(), None);

        let mut idb = vec![0; 16 + 2 * 0x310];
        put(&mut idb, 0, *b"#IDB");
        put(&mut idb, 8, 2u32.to_le_bytes());
        put(&mut idb, 12, 16u32.to_le_bytes());
        put(&mut idb, 16 + 0x310, [7, 0, 1, 0]);
        put(&mut idb, 16 + 0x314, [33, 0, 0, 0]);
        assert_eq!(super_soul_text(&idb, 7).unwrap(), Some(33));
        assert_eq!(super_soul_text(&idb, 8).unwrap(), None);
        assert!(super_soul_text(&idb[..0x400], 7).is_err());
    }

    #[test]
    fn the_chart_counts_from_what_every_fighter_has() {
        let mut psc = psc();
        let spec = costume_spec(&psc, 5, 3).unwrap().unwrap();
        put(&mut psc, spec + 0xB8, 7i32.to_le_bytes());
        let mut idb = vec![0; 16 + 0x310];
        put(&mut idb, 0, *b"#IDB");
        put(&mut idb, 8, 1u32.to_le_bytes());
        put(&mut idb, 12, 16u32.to_le_bytes());
        put(&mut idb, 16, [7, 0, 0, 0]);
        put(&mut idb, 16 + 0xE8, 0.5f32.to_le_bytes());
        let mut stg = header(b"#STG", 6, 0, 0x100);
        for (i, end) in [600.0f32, 400.0, 400.0, 621.0, 627.0, 840.0]
            .iter()
            .enumerate()
        {
            put(&mut stg, 0x20 + 4 * i, end.to_le_bytes());
        }
        let chart = stat_chart([&psc, &lcp(), &stg, &idb], 5, 3, 2).unwrap();
        // 1.5 times 200, 201, 203, 207 and 209, and twice 210.
        assert_eq!(chart, Some([100, 101, 104, 100, 100, 100]));
        assert_eq!(
            stat_chart([&psc, &lcp(), &stg, &idb], 6, 3, 2).unwrap(),
            None
        );
    }

    #[test]
    fn broken_tables_are_errors() {
        let (psc, lcp) = (psc(), lcp());
        assert!(chara_stats(&psc[..psc.len() - 1], &lcp, 5, 3, 1).is_err());
        assert!(chara_stats(&psc, &lcp[..lcp.len() - 1], 5, 3, 2).is_err());
        assert!(chara_stats(&psc, &header(b"#LCP", 16, 0, 64), 5, 3, 1).is_err());
        assert!(BattleSetting::parse(&header(b"#STG", 5, 0, 0x100)).is_err());
    }
}
