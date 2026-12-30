//! What earns points at the end of a quest (`data/result/result_param.rlt`),
//! from the decomp's `ResultStatsProc` and from the exe: 0x140235e70 goes
//! through the entries, 0x14023b680 fills the numbers that they look at and
//! 0x14023a7b0 works out the rank.

use crate::Result;
use crate::bin_util::*;

pub const RESULT_PATH: &str = "data/result/result_param.rlt";
/// The titles and descriptions of the bonuses, in `data1.cpk`.
pub const TEXT_PATH: &str = "data/msg/result_text_en.msg";

/// The numbers that a bonus can look at ([`Condition::check`]). Those that are
/// left out are for online play and other modes.
pub mod check {
    pub const SUCCESS: i32 = 0;
    /// Also what is there for the best was done.
    pub const GREAT_SUCCESS: i32 = 1;
    pub const FAILURE: i32 = 2;
    pub const DEFEATED: i32 = 4;
    pub const DEFEATED_BY_SUPERS: i32 = 5;
    pub const DEFEATED_BY_ULTIMATES: i32 = 6;
    /// The last enemy was beaten by this fighter, and with what.
    pub const LAST_BLOW: i32 = 7;
    pub const LAST_BLOW_BY_SUPER: i32 = 8;
    pub const LAST_BLOW_BY_ULTIMATE: i32 = 9;
    pub const NEVER_HIT: i32 = 11;
    /// How many fight on the same side.
    pub const PLAYERS: i32 = 12;
    /// Percent of the own health.
    pub const HEALTH: i32 = 16;
    pub const KI_BLASTS: i32 = 18;
    pub const REPELLED: i32 = 19;
    pub const GUARD_BREAKS: i32 = 20;
    /// The time that is left.
    pub const TIME: i32 = 21;
    /// By how many levels the strongest enemy beaten was above the fighter.
    pub const LEVELS_ABOVE: i32 = 23;
    pub const ATTACKS: i32 = 28;
    pub const THROWS: i32 = 34;
    pub const SUPERS_HIT: i32 = 35;
    pub const ULTIMATES_HIT: i32 = 36;
    pub const FROM_BEHIND: i32 = 39;
    pub const JUST_GUARDS: i32 = 40;
    /// Percent of the attacks that hit.
    pub const ACCURACY: i32 = 41;
    pub const LAST_BLOW_TRANSFORMED: i32 = 42;
    pub const VANISHES: i32 = 48;
    pub const EVASIVES: i32 = 52;
    pub const MAX_COMBO: i32 = 54;
    /// Beat one of the quest's strong enemies.
    pub const BEAT_STRONG: i32 = 55;

    /// Those that either hold or do not.
    pub(super) const YES_OR_NO: [i32; 9] = [
        SUCCESS,
        GREAT_SUCCESS,
        FAILURE,
        LAST_BLOW,
        LAST_BLOW_BY_SUPER,
        LAST_BLOW_BY_ULTIMATE,
        NEVER_HIT,
        LAST_BLOW_TRANSFORMED,
        BEAT_STRONG,
    ];
}

/// The ranks from lowest to highest.
pub const RANKS: [&str; 6] = ["D", "C", "B", "A", "S", "Z"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Condition {
    /// One of [`check`], or one that is not known.
    pub check: i32,
    pub args: [i32; 4],
}

/// Something to earn points with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bonus {
    pub id: i32,
    /// Of a group only the one with the lowest place counts.
    pub group: Option<i32>,
    pub place: i32,
    /// All of them have to hold.
    pub conditions: Vec<Condition>,
    pub points: i32,
    /// Bits of the kinds of quests that do not have it.
    left_out: u32,
    /// The lists of quests that alone have it, or do not have it.
    only_in: Option<usize>,
    not_in: Option<usize>,
    /// Key of its title in [`TEXT_PATH`].
    pub text: String,
}

/// What of a quest that has ended the bonuses look at.
pub struct Facts<'a> {
    /// The quest's name.
    pub quest: &'a str,
    pub seconds_left: f32,
    pub time_limit: f32,
    /// The other numbers of [`check`], or `None` where one is not counted.
    pub number: &'a dyn Fn(i32) -> Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultTable {
    pub bonuses: Vec<Bonus>,
    /// Names of quests.
    lists: Vec<Vec<String>>,
}

impl Condition {
    fn holds(&self, facts: &Facts) -> bool {
        let [wanted, second, third, _] = self.args;
        let compare = |value: i32, wanted: i32, at_most: bool| {
            if at_most {
                value <= wanted
            } else {
                value >= wanted
            }
        };
        if self.check == check::TIME {
            // `ResultStatsProc::Check_dc90`: a share of the limit, or seconds.
            let left = facts.seconds_left;
            return if wanted >= 0 {
                compare((left / facts.time_limit * 100.0) as i32, wanted, third != 0)
            } else {
                compare(left as i32, second, third != 0)
            };
        }
        let Some(value) = (facts.number)(self.check) else {
            return false;
        };
        if check::YES_OR_NO.contains(&self.check) {
            value != 0
        } else {
            compare(value, wanted, second != 0)
        }
    }
}

impl Bonus {
    /// The key of the description in [`TEXT_PATH`].
    pub fn description(&self) -> String {
        self.text.replacen("RES_VAL", "RES_TXT", 1)
    }
}

impl ResultTable {
    /// The bit of [`Bonus::left_out`] for parallel quests.
    const PARALLEL: u32 = 2;

    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#RLT")?;
        const SIZE: usize = 0x6C;
        let (count, start) = (u32_at(d, 0x08)? as usize, u32_at(d, 0x0C)? as usize);
        check(d, start, count.saturating_mul(SIZE))?;
        let link = |value: i32| usize::try_from(value).ok();
        let mut bonuses: Vec<Bonus> = Vec::new();
        for at in (0..count).map(|i| start + i * SIZE) {
            let args = u32_at(d, at + 0x1C)? as usize;
            let condition = Condition {
                check: i32_at(d, at + 0x14)?,
                args: [
                    i32_at(d, args)?,
                    i32_at(d, args + 4)?,
                    i32_at(d, args + 8)?,
                    i32_at(d, args + 12)?,
                ],
            };
            let id = i32_at(d, at)?;
            if let Some(last) = bonuses.last_mut().filter(|b| b.id == id) {
                last.conditions.push(condition);
                continue;
            }
            bonuses.push(Bonus {
                id,
                group: Some(i32_at(d, at + 0x0C)?).filter(|g| *g >= 0),
                place: i32_at(d, at + 0x10)?,
                conditions: vec![condition],
                points: i32_at(d, at + 0x34)?,
                left_out: u32_at(d, at + 0x38)?,
                only_in: link(i32_at(d, at + 0x40)?),
                not_in: link(i32_at(d, at + 0x44)?),
                text: fixed_str_at(d, at + 0x4C, 0x20)?,
            });
        }
        let (count, start) = (u32_at(d, 0x10)? as usize, u32_at(d, 0x14)? as usize);
        check(d, start, count.saturating_mul(16))?;
        let list = |at: usize| {
            let (names, first) = (u32_at(d, at + 4)? as usize, u32_at(d, at + 8)? as usize);
            check(d, first, names.saturating_mul(16))?;
            let names = 0..names;
            names.map(|i| fixed_str_at(d, first + i * 16, 16)).collect()
        };
        Ok(Self {
            bonuses,
            lists: (0..count)
                .map(|i| list(start + i * 16))
                .collect::<Result<_>>()?,
        })
    }

    /// What was earned in a parallel quest, in the order of the file.
    pub fn earned(&self, facts: &Facts) -> Vec<&Bonus> {
        let names = |list: usize| {
            let list = self.lists.get(list);
            list.is_some_and(|l| l.iter().any(|name| name == facts.quest))
        };
        let holds = |b: &&Bonus| {
            b.left_out & Self::PARALLEL == 0
                && b.only_in.is_none_or(names)
                && !b.not_in.is_some_and(names)
                && b.conditions.iter().all(|c| c.holds(facts))
        };
        let earned: Vec<&Bonus> = self.bonuses.iter().filter(holds).collect();
        let is_best = |b: &&Bonus| {
            b.group.is_none()
                || !(earned.iter()).any(|other| other.group == b.group && other.place < b.place)
        };
        earned.iter().copied().filter(is_best).collect()
    }
}

/// The index in [`RANKS`] for so many points: how many of the quest's limits
/// are reached, one after the other. `None` is no rank at all.
pub fn rank(points: i32, limits: &[i16; 6]) -> Option<usize> {
    let reached = limits.iter().take_while(|l| points >= i32::from(**l));
    reached.count().checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> Vec<u8> {
        // id, group, place, check, args, points, left out, only in
        type Row = (i32, i32, i32, i32, [i32; 4], i32, u32, i32);
        let rows: [Row; 7] = [
            (0, 0, 2, check::SUCCESS, [0; 4], 1, 0, -1),
            (1, 0, 1, check::GREAT_SUCCESS, [0; 4], 5, 0, -1),
            (4, -1, 0, check::SUCCESS, [0; 4], 9, 2, -1),
            (80, -1, 0, check::TIME, [-1, 720, 0, 0], 2, 0, -1),
            (81, -1, 0, check::TIME, [-1, 1, 0, 0], 2, 0, 0),
            (180, -1, 0, check::ATTACKS, [10, 0, 0, 0], 2, 0, -1),
            (180, -1, 0, check::ACCURACY, [80, 0, 0, 0], 0, 0, -1),
        ];
        let (start, size) = (0x20, 0x6C);
        let args = start + rows.len() * size;
        let list = args + rows.len() * 16;
        let mut d = vec![0u8; list + 32];
        let put = |d: &mut Vec<u8>, at: usize, v: i32| {
            d[at..at + 4].copy_from_slice(&v.to_le_bytes());
        };
        d[..4].copy_from_slice(b"#RLT");
        put(&mut d, 0x08, rows.len() as i32);
        put(&mut d, 0x0C, start as i32);
        put(&mut d, 0x10, 1);
        put(&mut d, 0x14, list as i32);
        put(&mut d, list + 4, 1);
        put(&mut d, list + 8, list as i32 + 16);
        d[list + 16..list + 24].copy_from_slice(b"TMQ_0402");
        for (i, row) in rows.iter().enumerate() {
            let (id, group, place, check, values, points, left_out, only_in) = *row;
            let at = start + i * size;
            let fields = [
                (0x00, id),
                (0x0C, group),
                (0x10, place),
                (0x14, check),
                (0x1C, (args + i * 16) as i32),
                (0x34, points),
                (0x38, left_out as i32),
                (0x40, only_in),
                (0x44, -1),
            ];
            for (offset, value) in fields {
                put(&mut d, at + offset, value);
            }
            for (n, value) in values.into_iter().enumerate() {
                put(&mut d, args + i * 16 + n * 4, value);
            }
            let text = format!("RES_VAL_00_{id:03}");
            d[at + 0x4C..at + 0x4C + text.len()].copy_from_slice(text.as_bytes());
        }
        d
    }

    fn ids(quest: &str, seconds_left: f32, great: bool, accuracy: i32) -> Vec<i32> {
        let table = ResultTable::parse(&file()).unwrap();
        let number = |code| match code {
            check::SUCCESS => Some(1),
            check::GREAT_SUCCESS => Some(i32::from(great)),
            check::ATTACKS => Some(10),
            check::ACCURACY => Some(accuracy),
            _ => None,
        };
        let facts = Facts {
            quest,
            seconds_left,
            time_limit: 900.0,
            number: &number,
        };
        table.earned(&facts).iter().map(|b| b.id).collect()
    }

    #[test]
    fn earns_what_holds() {
        assert_eq!(ids("TMQ_0101", 100.0, false, 79), [0]);
        assert_eq!(ids("TMQ_0101", 720.5, false, 80), [0, 80, 180]);
    }

    #[test]
    fn the_better_one_of_a_group_counts() {
        assert_eq!(ids("TMQ_0101", 100.0, true, 0), [1]);
    }

    #[test]
    fn some_are_for_certain_quests() {
        assert_eq!(ids("TMQ_0402", 100.0, false, 0), [0, 81]);
    }

    #[test]
    fn names_its_texts() {
        let table = ResultTable::parse(&file()).unwrap();
        assert_eq!(table.bonuses[0].text, "RES_VAL_00_000");
        assert_eq!(table.bonuses[0].description(), "RES_TXT_00_000");
    }

    #[test]
    fn ranks_need_every_limit_below() {
        let limits = [1, 3, 5, 7, 9, 11];
        assert_eq!(rank(0, &limits), None);
        assert_eq!(rank(1, &limits), Some(0));
        assert_eq!(rank(8, &limits), Some(3));
        assert_eq!(rank(40, &limits), Some(5));
    }
}
