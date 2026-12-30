//! Describes a Super Soul by what its effects do.
//!
//! The wording is that of the game's own descriptions
//! (`proper_noun_talisman_info_en.msg`), where the same thing often has several
//! names: the most common one is used here. Two things differ on purpose.
//! Amounts are numbers instead of sizes from `(S)` to `(XXL)`, and what a soul
//! does comes from its data, even where the game's text says something else.

use crate::power_up::{StatBonus, effect_kind as kind};
use crate::super_soul::{SoulEffect, SuperSoul, condition, skills, target};

/// The kinds of skills that conditions name by number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkillSort {
    Super,
    Ultimate,
    Evasive,
    Awoken,
}

/// Amounts below this only fill a field.
const NOTHING: f32 = 0.0005;
/// Something that lasts this many frames or longer works for a time.
const A_WHILE: f32 = 60.0;
/// More ki or stamina than any fighter has.
const ALL_OF_A_GAUGE: f32 = 1000.0;
/// How many skills stand for a whole group of them (0x14005a6d0).
const GROUP_SIZE: usize = 6;

/// The effects under one condition.
struct Section {
    /// See [`Condition::is_same`].
    condition: Condition,
    lines: Vec<String>,
    /// What stands below the lines, with an asterisk.
    notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Condition {
    /// See [`condition`].
    id: i32,
    /// Skills, forms or an amount.
    values: Vec<f32>,
    is_once: bool,
    is_by_chance: bool,
}

/// `None` if there is an effect that this cannot tell about. `skill` gives the
/// name of a skill by its number.
pub fn describe(
    soul: &SuperSoul,
    skill: &dyn Fn(SkillSort, i32) -> Option<String>,
) -> Option<String> {
    let mut sections: Vec<Section> = Vec::new();
    for effect in &soul.effects {
        let (lines, notes) = effect_lines(effect, skill)?;
        if lines.is_empty() {
            continue;
        }
        let condition = Condition::of(effect);
        // A condition has room for six skills, so some souls have an effect
        // twice.
        let same = sections.iter_mut().find(|s| {
            s.condition.is_same(&condition)
                || s.condition.is_same_but_skills(&condition) && s.lines == lines
        });
        let Some(same) = same else {
            sections.push(Section {
                condition,
                lines,
                notes,
            });
            continue;
        };
        for value in condition.values {
            if !same.condition.values.contains(&value) {
                same.condition.values.push(value);
            }
        }
        add_new(&mut same.lines, lines);
        add_new(&mut same.notes, notes);
    }
    join_halves(&mut sections);
    if sections.is_empty() {
        return Some("No special effects.".to_owned());
    }
    // What always works comes first, as in most of the game's texts.
    sections.sort_by_key(|s| s.condition.id != condition::ALWAYS);
    let mut texts = Vec::new();
    for section in sections {
        let mut text = vec![format!("[{}]", section.condition.text(skill)?)];
        text.extend(section.lines);
        text.extend(section.notes);
        texts.push(text.join("\n"));
    }
    // The game leaves a line empty before the next condition.
    Some(texts.join("\n\n"))
}

fn add_new(all: &mut Vec<String>, more: Vec<String>) {
    for line in more {
        if !all.contains(&line) {
            all.push(line);
        }
    }
}

/// What works above some health and also below it always works.
fn join_halves(sections: &mut Vec<Section>) {
    let find = |sections: &[Section], id: i32| sections.iter().position(|s| s.condition.id == id);
    let (Some(above), Some(below)) = (
        find(sections, condition::HEALTH_ABOVE),
        find(sections, condition::HEALTH_BELOW),
    ) else {
        return;
    };
    let share = |at: usize| sections[at].condition.values.first().copied();
    let is_whole = share(above).zip(share(below));
    if !is_whole.is_some_and(|(a, b)| (a - b).abs() < 0.2) {
        return;
    }
    let others = sections[below].lines.clone();
    let lines: Vec<_> = (sections[above].lines.iter())
        .filter(|line| others.contains(line))
        .cloned()
        .collect();
    if lines.is_empty() {
        return;
    }
    for at in [above, below] {
        sections[at].lines.retain(|line| !lines.contains(line));
    }
    sections.retain(|s| !s.lines.is_empty());
    sections.push(Section {
        condition: Condition {
            id: condition::ALWAYS,
            values: Vec::new(),
            is_once: false,
            is_by_chance: false,
        },
        lines,
        notes: Vec::new(),
    });
}

impl Condition {
    fn of(effect: &SoulEffect) -> Self {
        use condition::*;
        let always = matches!(
            effect.condition,
            // Listed skills are told with the effect, and so is what the
            // amount depends on.
            ALWAYS | FROM_START | DURING_LISTED | ENEMY_COUNT | SAME_RACE_ALLIES
        ) && !is_reward(effect.kind)
            // The amount is what the dash costs.
            || is_free_dash(effect)
            // So is what a charged ki blast costs.
            || effect.condition == CHARGED_KI_BLAST && effect.kind == kind::STAMINA;
        let id = match effect.condition {
            _ if always => ALWAYS,
            _ if is_reward(effect.kind) => BATTLE_END,
            SUPER_USED => SUPER,
            ULTIMATE_USED => ULTIMATE,
            EVASIVE_USED => EVASIVE,
            DURING_SUPER => SUPER,
            DURING_ULTIMATE => ULTIMATE,
            DURING_EVASIVE => EVASIVE,
            HIT_BY_SUPER | STRUCK_BY_SUPER => HIT_BY_SUPER,
            HIT_BY_ULTIMATE | STRUCK_BY_ULTIMATE => HIT_BY_ULTIMATE,
            HIT_BY_EVASIVE | STRUCK_BY_EVASIVE => HIT_BY_EVASIVE,
            AWOKEN_SKILL => AWOKEN,
            ANY_ALLY_KO => ALLY_KO,
            HEALTH_LOW => HEALTH_BELOW,
            KI_FULL => KI_ABOVE,
            // It survives because it was knocked out.
            SURVIVED | KNOCKED_OUT => OWN_KO,
            id => id,
        };
        let values = effect.values.iter().copied();
        let values = match id {
            AWOKEN
            | SUPER
            | ULTIMATE
            | EVASIVE
            | SUPER_HIT
            | ULTIMATE_HIT
            | EVASIVE_HIT
            | HIT_BY_SUPER
            | HIT_BY_ULTIMATE
            | HIT_BY_EVASIVE
            | TARGET_SUPER
            | TARGET_ULTIMATE
            | TARGET_EVASIVE
            | HELD_AGAINST_SUPER
            | HELD_AGAINST_ULTIMATE
            | HELD_AGAINST_EVASIVE => values.filter(|v| *v >= 0.0).map(f32::floor).collect(),
            HEALTH_FELL | HEALTH_ABOVE | KI_ABOVE | STAMINA_ABOVE | HEALTH_BELOW | KI_BELOW
            | STAMINA_BELOW | BATTLE_TIME | TARGET_HEALTH_BELOW | TARGET_KI_ABOVE | IN_FORM => {
                values.take(1).collect()
            }
            LOW_HEALTH_ULTIMATE | LOW_HEALTH_EVASIVE => values.skip(1).take(1).collect(),
            _ => Vec::new(),
        };
        // These souls have the health first.
        let values = match id {
            LOW_HEALTH_ULTIMATE | LOW_HEALTH_EVASIVE if values.iter().all(|v| *v < 0.0) => {
                vec![effect.values[0]]
            }
            _ => values,
        };
        // These come once anyway.
        let comes_once = matches!(id, ALWAYS | BATTLE_TIME | BATTLE_END);
        Self {
            id,
            values,
            is_once: effect.times == 1 && !comes_once,
            is_by_chance: effect.chance.is_some() || id == CAPSULE_USED,
        }
    }

    /// Whether both have the same text.
    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn is_same_but_skills(&self, other: &Self) -> bool {
        let values = other.values.clone();
        sort_of(self.id).is_some()
            && *other
                == Self {
                    values,
                    ..self.clone()
                }
    }

    fn text(&self, skill: &dyn Fn(SkillSort, i32) -> Option<String>) -> Option<String> {
        use condition::*;
        let value = self.values.first().map_or(0.0, |v| v.round());
        let used = |any: &str| {
            let sort = sort_of(self.id)?;
            Some(named_skills(sort, &self.values, skill)?.unwrap_or_else(|| any.to_owned()))
        };
        let text = match self.id {
            ALWAYS => return Some("Always".to_owned()),
            BATTLE_END => return Some("When the battle ends".to_owned()),
            BATTLE_TIME if value < 1.0 => return Some("When the battle begins".to_owned()),
            BATTLE_TIME => return Some("A bit of time after the battle begins".to_owned()),
            NO_ALLIES => return Some("No allies (doesn't activate in versus mode)".to_owned()),
            OWN_KO => "when KO'ed".to_owned(),
            ALLY_KO => "when an ally gets KO'ed".to_owned(),
            ENEMY_KO => "when an enemy is KO'ed".to_owned(),
            HEALTH_FELL | HEALTH_BELOW => format!("when health is below {value}%"),
            HEALTH_ABOVE => format!("when health is above {value}%"),
            KI_ABOVE if value >= 100.0 => "when Ki is maxed out".to_owned(),
            KI_ABOVE => format!("when Ki is above {value}%"),
            KI_BELOW => format!("when Ki is below {value}%"),
            STAMINA_ABOVE if value >= 100.0 => "when stamina is maxed out".to_owned(),
            STAMINA_ABOVE => format!("when stamina is above {value}%"),
            STAMINA_BELOW => format!("when stamina is below {value}%"),
            AWOKEN => return self.awoken_text(skill),
            SUPER => format!("when using {}", used("a Super Attack")?),
            ULTIMATE => format!("when using {}", used("an Ultimate Attack")?),
            EVASIVE => format!("when using {}", used("an Evasive Skill")?),
            SUPER_HIT => format!("when {} hits or is blocked", used("a Super Attack")?),
            ULTIMATE_HIT => format!("when {} hits or is blocked", used("an Ultimate Attack")?),
            EVASIVE_HIT => format!("when {} hits or is blocked", used("an Evasive Skill")?),
            HIT_BY_SUPER => format!("when hit with {}", used("a Super Attack")?),
            HIT_BY_ULTIMATE => format!("when hit with {}", used("an Ultimate Attack")?),
            HIT_BY_EVASIVE => format!("when hit with {}", used("an Evasive Skill")?),
            HELD_AGAINST_SUPER => {
                format!(
                    "when hit with {} and you have stamina",
                    used("a Super Attack")?
                )
            }
            HELD_AGAINST_ULTIMATE => {
                let used = used("an Ultimate Attack")?;
                format!("when hit with {used} and you have stamina")
            }
            HELD_AGAINST_EVASIVE => {
                let used = used("an Evasive Skill")?;
                format!("when hit with {used} and you have stamina")
            }
            TARGET_SUPER => format!("when opponent uses {}", used("a Super Attack")?),
            TARGET_ULTIMATE => format!("when opponent uses {}", used("an Ultimate Attack")?),
            TARGET_EVASIVE => format!("when opponent uses {}", used("an Evasive Skill")?),
            HIT_BY_STRIKE_SUPER => "when hit with a Strike Super Attack".to_owned(),
            HIT_BY_KI_SUPER => "when hit with a Ki Blast Super Attack".to_owned(),
            HIT_BY_STRIKE_ULTIMATE => "when hit with a Strike Ultimate Attack".to_owned(),
            HIT_BY_KI_ULTIMATE => "when hit with a Ki Blast Ultimate Attack".to_owned(),
            HIT_BY_STRIKE_SKILL => "when hit by a Strike Skill".to_owned(),
            HIT_BY_KI_SKILL => "when hit by a Ki Blast Skill".to_owned(),
            REINFORCEMENT => "when using a Reinforcement Skill".to_owned(),
            REVIVED => "when revived".to_owned(),
            ALLY_REVIVED => "when an ally revives".to_owned(),
            ENEMY_REVIVED => "when an enemy revives".to_owned(),
            HIT_BY_CHARGED_KI_BLAST => "when hit by a Charged Ki Blast".to_owned(),
            CHARGED_KI_BLAST => "when charging a Ki Blast".to_owned(),
            REVIVING => "when reviving".to_owned(),
            JUST_GUARD => "when succeeding at a Just Guard".to_owned(),
            AWOKEN_AND_BUFFED => {
                "when Awoken Skill and Reinforcement Skill are activated".to_owned()
            }
            HIT_BY_HEAVY_SMASH => "when hit by a Heavy Smash".to_owned(),
            CHARGED_KI_BLAST_HIT => "when a Charged Ki Blast hits".to_owned(),
            HEAVY_SMASH_HIT => "when a Heavy Smash hits".to_owned(),
            CHARGED_ATTACK_HIT => "when a charged attack hits".to_owned(),
            HIT_BY_CHARGED_ATTACK => "when hit by a charged attack".to_owned(),
            GUARD_BROKEN => "when guard is broken".to_owned(),
            AFTERIMAGE => "when using an Afterimage Attack".to_owned(),
            IN_FORM if value == SUPER_SAIYAN_2_FORM => "while Super Saiyan 2".to_owned(),
            POSE => "when using a pose".to_owned(),
            THROWING => "when using a throw".to_owned(),
            ENEMY_KO_BY_ALLY => "when an ally KO's an enemy".to_owned(),
            ENEMY_REINFORCEMENT => "when an opponent activates a power-up".to_owned(),
            THREW => "when throwing the opponent".to_owned(),
            ACTION => "when using Z-Vanish during an attack".to_owned(),
            ASSISTED => "when assisted by an ally".to_owned(),
            LOCKED_ON => "when locking onto an enemy".to_owned(),
            MORE_KI_THAN_TARGET => "when you have more Ki remaining than the opponent".to_owned(),
            LESS_KI_THAN_TARGET => "when you have less Ki remaining than the opponent".to_owned(),
            FLASH_REVIVE => "when using Flash Revive".to_owned(),
            KI_USED => "when using a Super/Ultimate Attack".to_owned(),
            CAPSULE_USED => "when using a capsule".to_owned(),
            TARGET_KI_ABOVE => format!("when opponent's Ki is at {value}% or higher"),
            LOW_HEALTH_ULTIMATE => {
                format!("when using an Ultimate Attack while health is below {value}%")
            }
            LOW_HEALTH_EVASIVE => {
                format!("when using an Evasive Skill while health is below {value}%")
            }
            BOOST_DASHING => "when using a Boost Dash".to_owned(),
            TARGET_BOOST_DASHING => "when opponent uses a Boost Dash".to_owned(),
            TARGET_HEALTH_BELOW => format!("when opponent's health is below {value}%"),
            GUARD_WHOLE => "when not in guard break status".to_owned(),
            DURING_GUARD_BREAK => "when in guard break status".to_owned(),
            _ => return None,
        };
        Some(self.with_start(text))
    }

    /// Puts how often it comes in front.
    fn with_start(&self, text: String) -> String {
        let start = match (self.is_once, self.is_by_chance) {
            (true, _) => "Once only ",
            (_, true) => "Occasionally ",
            _ => "",
        };
        capital(&format!("{start}{text}"))
    }

    fn awoken_text(&self, skill: &dyn Fn(SkillSort, i32) -> Option<String>) -> Option<String> {
        let mut numbers: Vec<_> = self.values.iter().map(|v| *v as i32).collect();
        let all = numbers.len();
        numbers.retain(|n| *n != GOLDEN);
        let is_golden = numbers.len() < all;
        let text = match &numbers[..] {
            [] if is_golden => "while Golden".to_owned(),
            [GIANT] => "while Giant".to_owned(),
            [PURIFICATION] => "while Purified".to_owned(),
            [] => "when using an Awoken Skill".to_owned(),
            some if is_group(some, skills::SUPER_SAIYANS) => {
                let more = if is_golden { " or Golden" } else { "" };
                format!("while Super Saiyan{more}")
            }
            _ => {
                let names = named_skills(SkillSort::Awoken, &self.values, skill)??;
                format!("when using {names}")
            }
        };
        Some(self.with_start(text))
    }
}

/// Awoken skills whose form has a name.
const GIANT: i32 = 2;
const GOLDEN: i32 = 3;
const PURIFICATION: i32 = 4;
/// Value of [`condition::IN_FORM`].
const SUPER_SAIYAN_2_FORM: f32 = 1.0;
/// Not a condition of the game: what these do shows after the battle.
const BATTLE_END: i32 = -1;
/// Conditions that the engine's battles do not have.
const REVIVING: i32 = 32;
const ASSISTED: i32 = 90;
const FLASH_REVIVE: i32 = 97;
const CAPSULE_USED: i32 = 99;
const NO_ALLIES: i32 = 126;
const SAME_RACE_ALLIES: i32 = 135;

/// Kinds of effects that the engine's battles do not have.
mod other_kind {
    pub const ZENI: i32 = 12;
    pub const SCORE: i32 = 13;
    pub const CAPSULE_TIME: i32 = 14;
    pub const NO_BLINDNESS: i32 = 51;
    pub const PER_SAME_RACE_ALLY: i32 = 82;
    pub const PER_ASSIST: i32 = 102;
    pub const ALLIES_STAY_DOWN: i32 = 105;
    pub const HEALTH_OF_ALLY: i32 = 106;
    pub const COSTUMES: i32 = 107;
    pub const FREE_FLASH_REVIVE: i32 = 108;
    pub const RESTORES_ALL: i32 = 113;
    pub const KEEPS_CAPSULE: i32 = 116;
    pub const DROPS: i32 = 117;
    pub const ZENI_AND_SCORE: i32 = 120;
    pub const RANDOM_ZENI: i32 = 122;
    pub const RANDOM_SCORE: i32 = 123;
}
/// The allies that got the fighter back up ([`SoulEffect::target`]).
const REVIVERS: i32 = 8;

fn is_reward(kind: i32) -> bool {
    use other_kind::*;
    matches!(
        kind,
        ZENI | SCORE | COSTUMES | DROPS | ZENI_AND_SCORE | RANDOM_ZENI | RANDOM_SCORE
    )
}

fn is_free_dash(effect: &SoulEffect) -> bool {
    (effect.condition, effect.kind) == (condition::BOOST_DASHING, kind::STAMINA)
        && effect.amount() > 0.0
}

fn sort_of(id: i32) -> Option<SkillSort> {
    use condition::*;
    Some(match id {
        SUPER | SUPER_HIT | HIT_BY_SUPER | HELD_AGAINST_SUPER | TARGET_SUPER => SkillSort::Super,
        ULTIMATE | ULTIMATE_HIT | HIT_BY_ULTIMATE | HELD_AGAINST_ULTIMATE | TARGET_ULTIMATE => {
            SkillSort::Ultimate
        }
        EVASIVE | EVASIVE_HIT | HIT_BY_EVASIVE | HELD_AGAINST_EVASIVE | TARGET_EVASIVE => {
            SkillSort::Evasive
        }
        AWOKEN => SkillSort::Awoken,
        _ => return None,
    })
}

/// Whether these stand for a whole group of skills.
fn is_group(numbers: &[i32], group: &[i32]) -> bool {
    numbers.len() >= GROUP_SIZE && numbers.iter().all(|n| group.contains(n))
}

/// `Some(None)` is any skill, `None` one without a name.
fn named_skills(
    sort: SkillSort,
    values: &[f32],
    skill: &dyn Fn(SkillSort, i32) -> Option<String>,
) -> Option<Option<String>> {
    let numbers: Vec<_> = values.iter().map(|v| *v as i32).collect();
    if numbers.is_empty() {
        return Some(None);
    }
    let group = match sort {
        SkillSort::Super if is_group(&numbers, skills::KAMEHAMEHA_SUPERS) => {
            Some("a Kamehameha Super Attack")
        }
        SkillSort::Super if is_group(&numbers, skills::CHARGES) => Some("charge skills"),
        SkillSort::Ultimate if is_group(&numbers, skills::KAMEHAMEHA_ULTIMATES) => {
            Some("a Kamehameha Ultimate Attack")
        }
        _ => None,
    };
    if let Some(group) = group {
        return Some(Some(group.to_owned()));
    }
    let mut names = Vec::new();
    // One without a name is a copy of another. Some have one for each gender.
    let all = numbers.iter().filter_map(|n| skill(sort, *n)).map(|name| {
        let name = name.trim_end_matches(" (Male)");
        name.trim_end_matches(" (Female)").to_owned()
    });
    add_new(&mut names, all.collect());
    (!names.is_empty()).then(|| Some(names.join(" or ")))
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

/// `0.15` is `15%`.
fn percent(share: f32) -> String {
    let tenths = (share.abs() * 1000.0).round();
    format!("{}%", tenths / 10.0)
}

/// Whom an effect is for, in the ways that the lines need it.
struct Whom {
    /// Whose ki, for example, with a space after it, or nothing for the
    /// fighter's own.
    whose: &'static str,
    /// The same at the end of a line.
    for_whom: &'static str,
    is_own: bool,
}

impl Whom {
    fn of(effect: &SoulEffect) -> Option<Self> {
        let (whose, for_whom) = match effect.target {
            target::OWN => ("", ""),
            target::TEAM => ("all allies' and your ", " for all allies and you"),
            target::ALLIES => ("all allies' ", " for all allies"),
            target::ENEMIES => ("all enemies' ", " for all enemies"),
            target::OTHERS => ("everyone else's ", " for everyone else"),
            target::EVERYONE => ("everyone's ", " for everyone"),
            target::OPPONENT | target::ENEMY => ("the opponent's ", " for the opponent"),
            REVIVERS => (
                "the reviving allies' ",
                " for all allies who last revived you",
            ),
            _ => return None,
        };
        Some(Self {
            whose,
            for_whom,
            is_own: effect.target == target::OWN,
        })
    }
}

/// Collects the lines of an effect.
struct Lines {
    lines: Vec<String>,
    is_timed: bool,
}

impl Lines {
    /// `amount` may be empty.
    fn add(&mut self, text: &str, amount: &str) {
        let start = if self.is_timed { "temporarily " } else { "" };
        self.add_plain(&format!("{start}{text}"), amount);
    }

    /// Without saying that it is only for a time.
    fn add_plain(&mut self, text: &str, amount: &str) {
        let end = match amount {
            "" => String::new(),
            amount => format!(" ({amount})"),
        };
        self.lines.push(format!("{}.{end}", capital(text)));
    }
}

/// The lines about an effect, and the notes for below them.
fn effect_lines(
    effect: &SoulEffect,
    skill: &dyn Fn(SkillSort, i32) -> Option<String>,
) -> Option<(Vec<String>, Vec<String>)> {
    let whom = Whom::of(effect)?;
    let mut lines = Lines {
        lines: Vec::new(),
        is_timed: effect.frames.is_some_and(|f| f >= A_WHILE),
    };
    let mut notes = Vec::new();
    // What is bad about it comes last.
    if is_drawback(effect) {
        stat_lines(effect, &whom, &mut lines, skill)?;
        kind_lines(effect, &whom, &mut lines, &mut notes)?;
    } else {
        kind_lines(effect, &whom, &mut lines, &mut notes)?;
        stat_lines(effect, &whom, &mut lines, skill)?;
    }
    if effect.times > 1 && !lines.lines.is_empty() {
        let what = if effect.stacks { "stacked" } else { "used" };
        notes.push(format!("*Can be {what} up to {} times.", effect.times));
    }
    Some((lines.lines, notes))
}

fn is_drawback(effect: &SoulEffect) -> bool {
    let is_limit = matches!(
        effect.kind,
        kind::NO_GUARD | kind::NO_SUPERS..=kind::NO_SKILLS | kind::NO_AWOKEN
    );
    let is_gauge = matches!(effect.kind, kind::HEALTH..=kind::STAMINA_SHARE);
    is_limit || is_gauge && effect.amount() < 0.0
}

/// What an effect does besides changing stats.
fn kind_lines(
    effect: &SoulEffect,
    whom: &Whom,
    lines: &mut Lines,
    notes: &mut Vec<String>,
) -> Option<()> {
    use other_kind::*;
    let Whom {
        whose, for_whom, ..
    } = whom;
    let amount = effect.amount();
    // Kinds that have a value beside each amount: souls only use one of them.
    let largest = (effect.amounts.iter().copied())
        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0);
    match effect.kind {
        0 | kind::GET_UP | kind::PER_ENEMY | PER_SAME_RACE_ALLY => {}
        _ if is_free_dash(effect) => lines.add("Boost Dashes no longer consume Stamina", ""),
        kind::STAMINA if effect.condition == condition::CHARGED_KI_BLAST && amount < 0.0 => {
            let cost = -amount;
            let text = format!("Stamina required to fire a Charged Ki Blast becomes {cost}");
            lines.add_plain(&text, "");
        }
        kind::HEALTH..=kind::STAMINA_SHARE
        | kind::KI_AND_STAMINA
        | kind::KI_AND_STAMINA_SHARE
        | kind::ALL_GAUGES
        | kind::HEALTH_ONCE..=kind::STAMINA_SHARE_ONCE
        | kind::ALL_ONCE => gauge_lines(effect, whom, lines),
        kind::SURVIVE | kind::SURVIVE_SHARE => {
            let left = match effect.kind {
                kind::SURVIVE => format!("{} point of health", amount.max(1.0)),
                _ => format!("{} of health", percent(amount)),
            };
            lines.add(&format!("survives the first KO with {left} remaining"), "");
        }
        ZENI | SCORE => {
            let what = match effect.kind {
                ZENI => "Zeni earned",
                _ => "score gained",
            };
            match amount {
                0.0 => lines.add(&format!("reduces {what} to 0"), ""),
                2.0 => lines.add(&format!("doubles {what}"), ""),
                3.0 => lines.add(&format!("triples {what}"), ""),
                _ => lines.add(&format!("{amount}x {what}"), ""),
            }
        }
        ZENI_AND_SCORE => {
            lines.add(&format!("{}x Zeni earned", effect.amounts[0]), "");
            lines.add(&format!("{}x score gained", effect.amounts[1]), "");
        }
        RANDOM_ZENI | RANDOM_SCORE => {
            let what = match effect.kind {
                RANDOM_ZENI => "Zeni earned",
                _ => "score gained",
            };
            let mut factors: Vec<_> = effect.amounts.iter().map(|a| format!("{a}x")).collect();
            factors.dedup();
            let last = factors.pop()?;
            let factors = format!("{}, or {last}", factors.join(", "));
            lines.add(&format!("{factors} {what}"), "random");
        }
        COSTUMES => lines.add("boosts the chances of getting a costume", ""),
        DROPS => lines.add("boosts item drop rate", ""),
        CAPSULE_TIME => lines.add("boosts Capsule recovery speed", &percent(amount - 1.0)),
        KEEPS_CAPSULE => {
            lines.add(
                "activates a capsule's effect without losing the capsule",
                "",
            );
        }
        kind::SUPER_ARMOR => lines.add("grants super armor", ""),
        kind::NO_GUARD => lines.add("disables guarding", ""),
        kind::NO_SUPERS => lines.add("disables Super Attacks", ""),
        kind::NO_ULTIMATES => lines.add("disables Ultimate Attacks", ""),
        kind::NO_EVASIVES => lines.add("disables Evasive Skills", ""),
        kind::NO_AWOKEN => lines.add("seals Awoken Skills", ""),
        kind::NO_SKILLS => {
            let time = if lines.is_timed { "temporarily " } else { "" };
            let text = format!("all skills become {time}unusable{for_whom}");
            lines.add_plain(&text, "");
        }
        kind::FREE_KI => lines.add("prevents Ki from depleting", ""),
        kind::FREE_HEALTH => lines.add("prevents health from depleting", ""),
        kind::FREE_STAMINA => lines.add("prevents Stamina from depleting", ""),
        kind::FREE_COSTS => lines.add("prevents Ki and Stamina from depleting", ""),
        kind::NO_STATUSES if effect.condition == condition::ALWAYS => {
            lines.add(&format!("nullifies poison{for_whom}"), "");
            lines.add(&format!("nullifies movement reduction{for_whom}"), "");
        }
        kind::NO_STATUSES => lines.add_plain(&format!("cures {whose}status ailments"), ""),
        kind::NO_HOLDS => lines.add(&format!("nullifies hindrance damage{for_whom}"), ""),
        kind::NO_SLEEP => lines.add(&format!("prevents sleep{for_whom}"), ""),
        NO_BLINDNESS => lines.add(&format!("prevents blindness{for_whom}"), ""),
        kind::SLEEP => lines.add("deals sleep damage to self", ""),
        kind::FREEZE => lines.add("deals ice damage to self", ""),
        kind::SLOW => lines.add("slows down opponents", ""),
        kind::POISON | kind::POISON_HIT => lines.add("poisons opponents", ""),
        kind::PARALYSIS_TIME => lines.add(
            "extends paralysis time for Charged Ki Blasts",
            &percent(amount),
        ),
        kind::TAUNT => lines.add("forces all enemies to target you", ""),
        kind::KEEPS_TARGET => lines.add("removes ability to lock on/off", ""),
        kind::UNSEEN => lines.add("prevents opponents from locking on to you", ""),
        kind::HOLDS_HITS => {
            lines.add_plain("blocks all attacks", &format!("up to {amount} hits"));
        }
        kind::CHARGED_KI_BLAST => {
            let verb = boosts(largest);
            lines.add(&format!("{verb} Charged Ki Blasts"), &percent(largest));
        }
        kind::PLAIN_KI_BLAST => {
            let verb = boosts(largest);
            lines.add(&format!("{verb} normal Ki Blasts"), &percent(largest));
        }
        kind::KAMEHAMEHA_TAKEN if largest <= -1.0 => {
            lines.add("nullifies Kamehameha damage", "");
        }
        kind::KAMEHAMEHA_TAKEN => {
            let verb = increases(largest);
            lines.add(&format!("{verb} Kamehameha damage"), &percent(largest));
        }
        kind::AGAINST_SAME_GENDER | kind::AGAINST_OTHER_GENDER | kind::AGAINST_POISONED => {
            let whom = match effect.kind {
                kind::AGAINST_SAME_GENDER => "opponents of the same gender",
                kind::AGAINST_OTHER_GENDER => "opponents of the opposite gender",
                _ => "poisoned opponents",
            };
            let verb = boosts(largest);
            let text = format!("{verb} strength of all attacks against {whom}");
            lines.add(&text, &percent(largest));
            if effect.kind != kind::AGAINST_POISONED {
                notes.push("*Ineffective against Namekians and the Frieza Race.".to_owned());
            }
        }
        kind::GUARD_BREAK_TIME if !whom.is_own => {
            let verb = if amount < 0.0 { "shortens" } else { "extends" };
            let text = format!("{verb} time of guard break when opponent is knocked off balance");
            lines.add_plain(&text, &percent(amount));
        }
        // Next to nothing is left of it.
        kind::GUARD_BREAK_TIME if amount < -0.9 => lines.add("recovers from guard break", ""),
        kind::GUARD_BREAK_TIME if amount < 0.0 => {
            lines.add("shortens time of guard break", &percent(amount));
        }
        kind::GUARD_BREAK_TIME => lines.add("extends own guard break time", &percent(amount)),
        kind::REVIVES_ITSELF => {
            lines.add_plain("activates automatic revival gauge recovery", "");
        }
        kind::KI_BACK if amount == 1.0 => lines.add("restores the Ki that was used", ""),
        kind::KI_BACK => lines.add("restores part of the Ki that was used", &percent(amount)),
        PER_ASSIST => {
            let text = "boosts strength of all attacks";
            lines.add(text, &shares(1.0, &effect.amounts));
            notes.push("*Effect increases based on number of allies assisting.".to_owned());
        }
        ALLIES_STAY_DOWN => lines.add("prevents allies from reviving", ""),
        HEALTH_OF_ALLY => {
            let text = "restores your health in proportion to the ally's max health";
            lines.add(text, &percent(amount));
        }
        FREE_FLASH_REVIVE => lines.add("revives an ally without consuming health", ""),
        RESTORES_ALL => {
            lines.add(
                &format!("fully restores health, Ki, and stamina{for_whom}"),
                "",
            );
            notes.push("NOTE: Effects are only active in quests.".to_owned());
        }
        _ => return None,
    }
    Some(())
}

/// Several amounts of the same thing, one for each number of fighters.
fn shares(share: f32, factors: &[f32]) -> String {
    let used = factors.iter().filter(|f| **f > 0.0);
    let mut all: Vec<_> = used.map(|f| percent(share * f)).collect();
    all.dedup();
    all.join("/")
}

/// Health, ki and stamina that the effect gives or takes.
fn gauge_lines(effect: &SoulEffect, whom: &Whom, lines: &mut Lines) {
    let Whom {
        whose, for_whom, ..
    } = whom;
    let [first, _, third, _, fifth, _] = effect.amounts;
    // How much of health, ki and stamina, and whether that is a share of the
    // most there can be.
    let (gauges, is_share) = match effect.kind {
        kind::HEALTH | kind::HEALTH_ONCE => ([first, 0.0, 0.0], [false; 3]),
        kind::HEALTH_SHARE | kind::HEALTH_SHARE_ONCE => ([first, 0.0, 0.0], [true; 3]),
        kind::KI | kind::KI_ONCE => ([0.0, first, 0.0], [false; 3]),
        kind::KI_SHARE | kind::KI_SHARE_ONCE => ([0.0, first, 0.0], [true; 3]),
        kind::STAMINA | kind::STAMINA_ONCE => ([0.0, 0.0, first], [false; 3]),
        kind::STAMINA_SHARE | kind::STAMINA_SHARE_ONCE => ([0.0, 0.0, first], [true; 3]),
        kind::KI_AND_STAMINA => ([0.0, first, first], [false; 3]),
        kind::KI_AND_STAMINA_SHARE => ([0.0, first, first], [true; 3]),
        kind::ALL_ONCE => ([first, third, fifth], [true, false, false]),
        _ => ([first, third, fifth], [false; 3]),
    };
    let comes_once = matches!(
        effect.kind,
        kind::HEALTH_ONCE..=kind::STAMINA_SHARE_ONCE | kind::ALL_ONCE
    );
    // What hits do to the opponent has no time, but does not go on.
    let is_event = matches!(effect.target, target::OPPONENT | target::ENEMY);
    let is_short = match effect.frames {
        Some(frames) => frames < A_WHILE,
        None => is_event,
    };
    let gauges: Vec<_> = (gauges.into_iter().zip(is_share))
        .zip(["Health", "Ki", "Stamina"])
        .filter(|((amount, _), _)| *amount != 0.0)
        .collect();
    if comes_once || is_short {
        // The amount comes in each frame.
        let ticks = match effect.frames {
            Some(frames) if !comes_once => (frames * 65536.0).floor() / 65536.0,
            _ => 1.0,
        };
        let ticks = ticks.ceil().max(1.0);
        for ((amount, is_share), name) in gauges {
            let amount = amount * ticks;
            let shown = match (is_share, name) {
                (true, _) => percent(amount),
                // As skills name what they cost: 100 is a bar.
                _ => format!("{}", (amount.abs() * 10.0).round() / 10.0),
            };
            if amount < 0.0 {
                let text = match name {
                    "Health" if whom.is_own => "take damage".to_owned(),
                    _ => format!("reduces {whose}{name}"),
                };
                lines.add_plain(&text, &shown);
            } else if amount >= if is_share { 1.0 } else { ALL_OF_A_GAUGE } {
                lines.add_plain(&format!("completely restores {whose}{name}"), "");
            } else {
                let text = match effect.target {
                    REVIVERS => format!("restores {name}{for_whom}"),
                    _ => format!("restores {whose}{name}"),
                };
                lines.add_plain(&text, &shown);
            }
        }
        return;
    }
    let Some(((amount, _), _)) = gauges.first() else {
        return;
    };
    let names: Vec<_> = gauges.iter().map(|(_, name)| *name).collect();
    let names = match &names[..] {
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b}, and {c}"),
        _ => return,
    };
    if *amount > 0.0 {
        lines.add(
            &format!("activates {names} Auto-Recovery Mode{for_whom}"),
            "",
        );
    } else if whom.is_own {
        lines.add(&format!("drains {names}"), "");
    } else {
        lines.add(&format!("activates {names} Auto-Reduction{for_whom}"), "");
    }
}

fn boosts(amount: f32) -> &'static str {
    if amount < 0.0 { "reduces" } else { "boosts" }
}

fn increases(amount: f32) -> &'static str {
    if amount < 0.0 { "reduces" } else { "increases" }
}

/// The one value that all have, if they do.
fn common(values: &[f32]) -> Option<f32> {
    let first = *values.first()?;
    let is_same = values.iter().all(|v| (v - first).abs() < NOTHING);
    (is_same && first.abs() >= NOTHING).then_some(first)
}

/// The changed stats.
fn stat_lines(
    effect: &SoulEffect,
    whom: &Whom,
    lines: &mut Lines,
    skill: &dyn Fn(SkillSort, i32) -> Option<String>,
) -> Option<()> {
    let Whom {
        whose, for_whom, ..
    } = whom;
    let factors: &[f32] = match effect.kind {
        kind::PER_ENEMY | other_kind::PER_SAME_RACE_ALLY => &effect.amounts,
        _ => &[1.0],
    };
    let percent = |share: f32| shares(share.abs(), factors);
    let b: &StatBonus = &effect.bonus;
    let attack = [
        b.attack.basic_melee,
        b.attack.basic_ki_blast,
        b.attack.strike_super,
        b.attack.ki_blast_super,
    ];
    let defence = [
        b.defence.basic_melee,
        b.defence.basic_ki_blast,
        b.defence.strike_super,
        b.defence.ki_blast_super,
    ];
    let speed = [
        b.ground_speed,
        b.air_speed,
        b.boost_speed,
        b.boost_start_speed,
    ];
    let recovery = b.stamina_recovery_move;
    let more = [b.ki_gain, recovery, b.stamina_attack, -b.stamina_defence];
    let less = defence.map(|d| -d);
    let all: Vec<_> = [more, speed, attack, less].concat();
    if let Some(all) = common(&all) {
        let verb = boosts(all);
        let text = format!("{verb} all abilities{for_whom}");
        lines.add(&text, &percent(all));
        return Some(());
    }
    attack_lines(effect, attack, whom, lines, &percent, skill)?;
    let names = [
        "normal attacks",
        "Ki Blasts",
        "Strike Skills",
        "Ki Blast Skills",
    ];
    let mut damage = |amount: f32, what: &str| {
        if amount <= -1.0 {
            lines.add(&format!("nullifies damage from {what}{for_whom}"), "");
        } else if amount.abs() >= NOTHING {
            let verb = increases(amount);
            let text = format!("{verb} damage taken from {what}{for_whom}");
            lines.add(&text, &percent(amount));
        }
    };
    if let Some(amount) = common(&defence) {
        damage(amount, "all attacks");
    } else {
        for (amount, name) in defence.into_iter().zip(names) {
            damage(amount, name);
        }
    }
    if let Some(amount) = common(&speed) {
        let text = format!("{} {whose}movement speed", boosts(amount));
        lines.add(&text, &percent(amount));
    } else if let Some(amount) = common(&[b.boost_speed]) {
        let verb = if amount < 0.0 {
            "slows down"
        } else {
            "speeds up"
        };
        lines.add(&format!("{verb} {whose}Boost Dash"), &percent(amount));
    }
    if common(&[recovery]).is_some_and(|r| r <= -1.0) {
        let text = format!("prevents {whose}Stamina from automatically recovering");
        lines.add(&text, "");
    } else if recovery.abs() >= NOTHING {
        let text = format!("{} {whose}Stamina recovery speed", boosts(recovery));
        lines.add(&text, &percent(recovery));
    }
    let mut plain = |amount: f32, verb: &dyn Fn(f32) -> &'static str, what: &str| {
        // One soul has a hundredth of a percent of health to be there at all.
        if amount.abs() >= NOTHING {
            let text = format!("{} {what}", verb(amount));
            lines.add(&text, &percent(amount));
        }
    };
    let ki_gain = format!("amount of Ki restored{for_whom}");
    plain(b.ki_gain, &boosts, &ki_gain);
    plain(b.stamina_attack, &boosts, "all attacks' Stamina damage");
    let taken = "stamina damage from all attacks";
    plain(b.stamina_defence, &increases, taken);
    plain(b.health, &increases, "maximum Health");
    plain(b.ki, &increases, "maximum Ki");
    plain(b.stamina, &increases, "maximum stamina");
    plain(effect.assist, &boosts, "assist effects");
    let speed = b.revive_speed;
    if speed.abs() >= NOTHING {
        let verb = if speed < 0.0 { "extends" } else { "shortens" };
        lines.add(&format!("{verb} revive time"), &percent(speed));
    }
    // These work later than the effect, so its time does not matter.
    let mut plain = |amount: f32, verb: &str, what: &str| {
        if amount.abs() >= NOTHING {
            lines.add_plain(&format!("{verb} {what}"), &percent(amount));
        }
    };
    let energy = b.revive_energy;
    let verb = if energy < 0.0 { "lowers" } else { "increases" };
    plain(energy, verb, "energy needed to revive");
    let who = match whom.is_own {
        true => "health restored when revived",
        false => "health restored when you and allies revive",
    };
    plain(b.revive_health, boosts(b.revive_health), who);
    if factors.len() > 1 && !lines.lines.is_empty() {
        let what = match effect.kind {
            kind::PER_ENEMY => "opponents",
            _ => "allies who are the same race",
        };
        let text = format!("*Effect increases based on number of {what}.");
        lines.lines.push(text);
    }
    Some(())
}

/// How strong attacks are. While a skill plays, that is about the skill.
fn attack_lines(
    effect: &SoulEffect,
    attack: [f32; 4],
    whom: &Whom,
    lines: &mut Lines,
    percent: &dyn Fn(f32) -> String,
    skill: &dyn Fn(SkillSort, i32) -> Option<String>,
) -> Option<()> {
    use condition::*;
    let whose = whom.whose;
    let mut add = |amount: f32, what: &str| {
        let verb = boosts(amount);
        let text = match (whose, what) {
            ("", "attacks") => format!("{verb} strength of all attacks"),
            ("", _) if amount < 0.0 => format!("{verb} strength of {what}"),
            ("", _) => format!("{verb} {what}"),
            _ => format!("{verb} the strength of {whose}{what}"),
        };
        lines.add(&text, &percent(amount));
    };
    let supers = [attack[2], attack[3]];
    let only_supers = attack[..2] == [0.0; 2];
    let strongest = supers[0].max(supers[1]);
    match effect.condition {
        DURING_SUPER | DURING_ULTIMATE if only_supers && strongest > 0.0 => {
            let (sort, any) = match effect.condition {
                DURING_SUPER => (SkillSort::Super, "Super Attacks"),
                _ => (SkillSort::Ultimate, "Ultimate Attacks"),
            };
            let condition = Condition::of(effect);
            let names = named_skills(sort, &condition.values, skill)?;
            add(strongest, names.as_deref().unwrap_or(any));
            return Some(());
        }
        DURING_LISTED if only_supers => {
            let is_destruction = effect.values.iter().filter(|v| **v >= 0.0).all(|v| {
                let list = match (v.fract() * 10.0).round() {
                    0.0 => skills::DESTRUCTION_SUPERS,
                    _ => skills::DESTRUCTION_ULTIMATES,
                };
                list.contains(&(*v as i32))
            });
            if !is_destruction {
                return None;
            }
            add(strongest, "God of Destruction attacks");
            return Some(());
        }
        THROWING if attack[0] > 0.0 => {
            add(attack[0], "throws");
            return Some(());
        }
        _ => {}
    }
    if let Some(amount) = common(&attack) {
        add(amount, "attacks");
        return Some(());
    }
    let names: [&[&str]; 4] = [
        &["normal attacks"],
        // This stat is for both.
        &["normal Ki Blasts", "Charged Ki Blasts"],
        &["Strike Skills"],
        &["Ki Blast Skills"],
    ];
    for (amount, names) in attack.into_iter().zip(names) {
        for name in names.iter().filter(|_| amount.abs() >= NOTHING) {
            add(amount, name);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect(condition: i32, value: f32) -> SoulEffect {
        let mut values = [-1.0; 6];
        values[0] = value;
        SoulEffect {
            kind: 0,
            condition,
            times: -1,
            stacks: false,
            frames: None,
            values,
            chance: None,
            amounts: [0.0; 6],
            target: target::OWN,
            start_vfx: None,
            lasting_vfx: None,
            icon: 6,
            bonus: StatBonus::ZERO,
            assist: 0.0,
        }
    }

    fn all_attacks(share: f32) -> StatBonus {
        let mut bonus = StatBonus::ZERO;
        bonus.attack.basic_melee = share;
        bonus.attack.basic_ki_blast = share;
        bonus.attack.strike_super = share;
        bonus.attack.ki_blast_super = share;
        bonus
    }

    fn text(effects: Vec<SoulEffect>) -> Option<String> {
        let soul = SuperSoul {
            id: 0,
            name: String::new(),
            effects,
        };
        describe(&soul, &|sort, number| {
            let name = match (sort, number) {
                (SkillSort::Super, 1) => "One",
                (SkillSort::Super, 2) => "Two",
                (SkillSort::Awoken, 40) => "Form (Male)",
                (SkillSort::Awoken, 41) => "Form (Female)",
                _ => return None,
            };
            Some(name.to_owned())
        })
    }

    #[test]
    fn stats_are_in_percent() {
        let strong = SoulEffect {
            bonus: all_attacks(0.075),
            ..effect(condition::ALWAYS, -1.0)
        };
        let weak = SoulEffect {
            bonus: all_attacks(-0.1),
            frames: Some(600.0),
            target: target::OPPONENT,
            ..effect(condition::HEALTH_BELOW, 25.0)
        };
        assert_eq!(
            text(vec![weak, strong]).unwrap(),
            "[Always]\nBoosts strength of all attacks. (7.5%)\n\n\
             [When health is below 25%]\n\
             Temporarily reduces the strength of the opponent's attacks. (10%)"
        );
    }

    #[test]
    fn effects_under_one_condition_stand_together() {
        let used = |value| SoulEffect {
            times: 1,
            ..effect(condition::SUPER_USED, value)
        };
        let ki = |value| SoulEffect {
            kind: kind::KI_SHARE,
            amounts: [0.02, 0.0, 0.0, 0.0, 0.0, 0.0],
            // Six frames of it.
            frames: Some(6.0),
            ..used(value)
        };
        let strong = |value| SoulEffect {
            bonus: all_attacks(0.05),
            ..used(value)
        };
        assert_eq!(
            text(vec![ki(1.0), strong(1.0)]).unwrap(),
            "[Once only when using One]\n\
             Restores Ki. (12%)\nBoosts strength of all attacks. (5%)"
        );
        // The same for more skills than a condition has room for.
        assert_eq!(
            text(vec![strong(1.0), strong(2.0)]).unwrap(),
            "[Once only when using One or Two]\nBoosts strength of all attacks. (5%)"
        );
    }

    #[test]
    fn a_form_of_both_genders_is_named_once() {
        let mut form = effect(condition::AWOKEN_SKILL, 40.0);
        form.values[1] = 41.0;
        form.bonus = all_attacks(0.2);
        assert_eq!(
            text(vec![form]).unwrap(),
            "[When using Form]\nBoosts strength of all attacks. (20%)"
        );
    }

    #[test]
    fn what_works_above_and_below_some_health_always_works() {
        let half = |condition| SoulEffect {
            bonus: all_attacks(0.1),
            ..effect(condition, 50.0)
        };
        let both = vec![half(condition::HEALTH_ABOVE), half(condition::HEALTH_BELOW)];
        assert_eq!(
            text(both).unwrap(),
            "[Always]\nBoosts strength of all attacks. (10%)"
        );
    }

    #[test]
    fn unknown_effects_are_not_described() {
        assert_eq!(text(Vec::new()).unwrap(), "No special effects.");
        let odd = SoulEffect {
            kind: 9999,
            ..effect(condition::ALWAYS, -1.0)
        };
        assert_eq!(text(vec![odd]), None);
        let odd = SoulEffect {
            bonus: all_attacks(0.1),
            ..effect(9999, -1.0)
        };
        assert_eq!(text(vec![odd]), None);
        // A skill without a name.
        let odd = SoulEffect {
            bonus: all_attacks(0.1),
            ..effect(condition::SUPER_USED, 77.0)
        };
        assert_eq!(text(vec![odd]), None);
    }
}
