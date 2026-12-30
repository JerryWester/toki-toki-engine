//! Port of `XG::Game::Battle::MobStatsB0`: fighter HP, Ki, stamina,
//! stamina-break timers, passive regeneration, attack/defense modifiers,
//! and combo tracking.
//!
//! Sources in `dbxv2_slop_decomp`:
//! - `MobStatsB0.h` / `MobStatsB0.cpp`
//! - `MobStateUtil::CalcDamage` (`MobStateUtil.cpp`)
//! - `Mob::Damage` (`0x1400c7500` / `Mob.cpp`), `Mob::vf79` (`0x1400c9910`)
//! - `Mob::StartStaminaBreak` (`0x1400d8f50`)
//! - `Mob::Func0EA5A0` (`0x1400ea5a0`, per-frame Ki & stamina regen / break fill)

use toki_formats::chara_stats::{Assist, BattleSetting, CharaStats, HitRates};

use crate::checksum::{Checksum, StateHasher};

/// One bar of Ki or Stamina in XV2 units (100 = 1 bar).
pub const GAUGE_BAR: f32 = 100.0;

/// Health and damage on screen are ten times the game's own values, so one bar
/// (1000) reads as 10,000 (`HudCockpit` 0x1401b99cc, gauge 0x1401e8e60).
pub const HEALTH_SHOWN: f32 = 10.0;

// Stand-ins for a fighter whose stats are not loaded (`Fighter::set_stats`).

/// Default maximum HP: far more than a real fighter has, so that long tests
/// don't end in a KO.
pub const DEFAULT_MAX_HEALTH: f32 = 20_000.0;

/// Default maximum Ki (5 bars = 500).
pub const DEFAULT_MAX_KI: f32 = 500.0;

/// Default starting Ki (3 bars = 300, matching existing starter defaults).
pub const DEFAULT_START_KI: f32 = 300.0;

/// Default maximum stamina (5 bars = 500).
pub const DEFAULT_MAX_STAMINA: f32 = 500.0;

/// Baseline stamina used by `Mob::StartStaminaBreak` to scale break length.
const BASE_STAMINA_FOR_BREAK: f32 = 300.0;
/// Stand-ins for `setting.stg`.
const DEFAULT_BREAK_SETTING: BattleSetting = BattleSetting {
    slow: -0.2,
    candy_seconds: 5.0,
    poison: 0.15,
    max_stamina: 1000.0,
    sleep_hit: 177,
    break_rate: 2.0,
};

/// Default base stamina-break duration in seconds (`MobStatsB0::m_factor2fc`).
pub const DEFAULT_BREAK_SECONDS: f32 = 4.0;

/// What every level gives for reviving (`level_character_parameter.lcp`).
const DEFAULT_REVIVE_ENERGY: f32 = 1440.0;
const DEFAULT_REVIVE_HEALTH: f32 = 30.0;
const DEFAULT_REVIVE_SPEED: f32 = 3.0;

/// Default passive stamina regeneration per 60 Hz frame (`MobStatsB0`).
/// - Moving / attacking (`m_factor0c4`): ~27 stamina/s
/// - Air idle (`m_factor0c8`): ~45 stamina/s
/// - Ground idle (`m_factor0cc`): ~81 stamina/s
pub const DEFAULT_STAMINA_REGEN_MOVE: f32 = 0.45;
pub const DEFAULT_STAMINA_REGEN_AIR_IDLE: f32 = 0.75;
pub const DEFAULT_STAMINA_REGEN_GROUND_IDLE: f32 = 1.35;

/// Fighter combat statistics and mutable battle gauges (`Mob +0x0b0`).
#[derive(Debug, Clone, PartialEq)]
pub struct MobStats {
    /// Recoverable HP (`m_recoverable058`), earned from hits with `recover_rate > 0`.
    pub recoverable_hp: f32,
    /// In percent: a quest doesn't let the health go below it (`Mob` +0x1d1c).
    pub kept_health: f32,
    /// Remaining stamina-break duration in 60 Hz frames (`m_breakTime2f8`).
    /// `> 0.0` means the fighter is stamina-broken (cannot guard or vanish).
    pub stamina_break_frames: f32,
    /// Its time runs down slower by this share (0x140064e60).
    pub stamina_break_extra: f32,
    /// Initial stamina-break duration in 60 Hz frames (`m_breakTotal2fc`),
    /// used to linearly refill the stamina gauge while broken.
    pub stamina_break_total: f32,
    /// Base stamina-break duration in seconds (`m_factor2fc`).
    pub break_base_seconds: f32,
    /// How much longer it lasts for a fighter with more stamina.
    pub break_setting: BattleSetting,
    /// Passive stamina regen per frame while moving (`m_factor0c4`).
    pub stamina_regen_move: f32,
    /// Passive stamina regen per frame while hovering idle (`m_factor0c8`).
    pub stamina_regen_air_idle: f32,
    /// Passive stamina regen per frame while standing idle (`m_factor0cc`).
    pub stamina_regen_ground_idle: f32,
    /// Basic / melee attack stat (`MobHitRecord::m_attack84`, 100 = 1.0x raw).
    pub attack_melee: f32,
    /// Ki blast / shot attack stat (100 = 1.0x raw).
    pub attack_ki: f32,
    /// Flat defense subtracted in `CalcDamage` (`Mob::vf30`).
    pub defense: f32,
    /// Scale the damage of its hits (`m_factor088`..`094`) and of the hits it
    /// takes (`m_factor098`..`0a4`).
    pub attack_scale: HitRates,
    pub defense_scale: HitRates,
    /// Outgoing/incoming stamina damage multipliers (`m_factor0d0` / `m_factor0d4`).
    pub stamina_attack_scale: f32,
    pub stamina_defense_scale: f32,
    /// Ki gain multiplier (`m_factor074`).
    pub ki_gain_rate: f32,
    /// Current hit-combo count taken without returning to neutral (`m_comboCount1e8c`).
    pub combo_count: u32,
    /// Cumulative damage taken during the current combo (`m_comboDamage1e50`).
    pub combo_damage: f32,
    /// Damage of the single most recent hit (`m_lastDamage1e4c`).
    pub last_damage: f32,
    /// Fighter index of the most recent attacker (`m_link1e20[0]`).
    pub last_attacker: Option<usize>,
    /// Whether this fighter has been KO'd (`Mob::vf62`, HP depleted).
    pub ko: bool,
    /// The share of an action's own speed the fighter moves at on the ground
    /// and in the air (`m_factor128`, `m_factor12c`), and in the boost dash
    /// (`m_factor13c`, and `m_factor140` for its actions 13 to 20).
    pub ground_speed: f32,
    pub air_speed: f32,
    pub boost_speed: f32,
    pub boost_start_speed: f32,
    /// How long buffs last on it, as a share of their own time.
    pub buff_time: f32,
    /// The gauge that has to fill up before a fighter that is out gets up
    /// again (`m_stamina338`, `Mob::GetBoostedFactor`), the percentage of the
    /// health that it then has, and what it gives to such a gauge in a frame.
    pub revival: f32,
    pub revive_energy: f32,
    pub revive_health: f32,
    pub revive_speed: f32,
    /// What it gives to an ally that it assists.
    pub assist: Option<Assist>,
}

impl Default for MobStats {
    fn default() -> Self {
        Self {
            recoverable_hp: 0.0,
            kept_health: 0.0,
            stamina_break_frames: 0.0,
            stamina_break_extra: 0.0,
            stamina_break_total: 0.0,
            break_base_seconds: DEFAULT_BREAK_SECONDS,
            break_setting: DEFAULT_BREAK_SETTING,
            stamina_regen_move: DEFAULT_STAMINA_REGEN_MOVE,
            stamina_regen_air_idle: DEFAULT_STAMINA_REGEN_AIR_IDLE,
            stamina_regen_ground_idle: DEFAULT_STAMINA_REGEN_GROUND_IDLE,
            attack_melee: 100.0,
            attack_ki: 100.0,
            defense: 0.0,
            attack_scale: HitRates::ONE,
            defense_scale: HitRates::ONE,
            stamina_attack_scale: 1.0,
            stamina_defense_scale: 1.0,
            ki_gain_rate: 1.0,
            combo_count: 0,
            combo_damage: 0.0,
            last_damage: 0.0,
            last_attacker: None,
            ko: false,
            ground_speed: 1.0,
            air_speed: 1.0,
            boost_speed: 1.0,
            boost_start_speed: 1.0,
            buff_time: 1.0,
            revival: 0.0,
            revive_energy: DEFAULT_REVIVE_ENERGY,
            revive_health: DEFAULT_REVIVE_HEALTH,
            revive_speed: DEFAULT_REVIVE_SPEED,
            assist: None,
        }
    }
}

/// `MobStateUtil::CalcDamage`: `max(0, attack * 0.01 * amount - defense)`.
pub fn calc_damage(attack: f32, amount: f32, defense: f32) -> f32 {
    let dmg = attack * 0.01 * amount - defense;
    if dmg > 0.0 { dmg } else { 0.0 }
}

impl MobStats {
    /// `SpecParamSystem::SetupStats` (0x140295890), all but the gauges.
    pub fn set_chara(&mut self, stats: &CharaStats, setting: &BattleSetting) {
        self.break_setting = *setting;
        self.break_base_seconds = stats.stamina_break;
        self.stamina_regen_move = stats.stamina_recovery_move;
        self.stamina_regen_air_idle = stats.stamina_recovery_air;
        self.stamina_regen_ground_idle = stats.stamina_recovery_ground;
        self.attack_scale = stats.attack;
        self.defense_scale = stats.defence;
        self.stamina_attack_scale = stats.stamina_attack;
        self.stamina_defense_scale = stats.stamina_defence;
        self.ki_gain_rate = stats.ki_gain;
        self.ground_speed = stats.ground_speed;
        self.air_speed = stats.air_speed;
        self.boost_speed = stats.boost_speed;
        self.boost_start_speed = stats.boost_start_speed;
        self.buff_time = stats.buff_time;
        self.revive_energy = stats.revive_energy;
        self.revive_health = stats.revive_health;
        self.revive_speed = stats.revive_speed;
        self.assist = stats.assist;
    }

    /// The revival gauge is full (`+0x2310`).
    pub fn is_revived(&self) -> bool {
        self.ko && self.revival > 0.0 && self.revival >= self.revive_energy
    }

    /// `Mob::Func0CFFE0` / `Mob::HasBreak`: whether the fighter is currently stamina-broken.
    pub fn is_stamina_broken(&self) -> bool {
        self.stamina_break_frames > 0.0
    }

    /// `Mob::IsStaminaBreakStarting` (`0x1400d01d0`), a misnomer: the stamina
    /// is broken for less than the fighter's own time.
    pub(crate) fn breaks_briefly(&self) -> bool {
        self.is_stamina_broken() && self.break_base_seconds * 60.0 > self.stamina_break_total
    }

    /// `Mob::StartStaminaBreak` (`0x1400d8f50`): starts a stamina break.
    /// `seconds <= 0.0` uses `self.break_base_seconds`; fighters with higher
    /// `max_stamina` stay broken longer.
    pub fn start_stamina_break(&mut self, seconds: f32, stamina: &mut f32, max_stamina: f32) {
        let mut secs = if seconds <= 0.0 {
            self.break_base_seconds
        } else {
            seconds
        };
        let span = self.break_setting.max_stamina - BASE_STAMINA_FOR_BREAK;
        if span > 0.0 {
            let slope = (secs * self.break_setting.break_rate - secs) / span;
            secs += (max_stamina - BASE_STAMINA_FOR_BREAK) * slope;
        }
        let frames = (secs * 60.0).max(1.0);
        self.stamina_break_total = frames;
        self.stamina_break_frames = frames;
        *stamina = 0.0;
    }

    /// `Mob::Damage` (`0x1400c7500`): subtracts HP, updates recoverable HP,
    /// and sets `ko` if HP hits `0.0`. Returns `true` if HP reached `0.0`.
    pub fn apply_damage(
        &mut self,
        health: &mut f32,
        max_health: f32,
        amount: f32,
        recover_rate: f32,
        clear_recoverable: bool,
    ) -> bool {
        let dmg = amount.max(0.0);
        *health -= dmg;
        let least = max_health * 0.01 * self.kept_health;
        if self.kept_health > 0.0 && *health <= least {
            *health = least;
            self.recoverable_hp = 0.0;
            return false;
        }
        if clear_recoverable {
            self.recoverable_hp = 0.0;
        }
        if *health <= 0.0 {
            *health = 0.0;
            self.recoverable_hp = 0.0;
            self.ko = true;
            true
        } else {
            self.recoverable_hp += dmg * recover_rate;
            false
        }
    }

    /// `Mob::Damage` with `keepAlive` set (`0x1400c6ae0`): takes health off
    /// like [`Self::apply_damage`], but never the last of it.
    pub fn apply_damage_without_ko(
        &mut self,
        health: &mut f32,
        max_health: f32,
        amount: f32,
        clear_recoverable: bool,
    ) {
        /// What the game leaves a fighter that would be knocked out.
        const HEALTH_LEFT: f32 = 0.1;
        if self.ko {
            return;
        }
        if amount >= *health && self.kept_health <= 0.0 {
            *health = HEALTH_LEFT;
            self.recoverable_hp = 0.0;
        } else {
            self.apply_damage(health, max_health, amount, 0.0, clear_recoverable);
        }
    }

    /// `Mob::Heal` (`0x1400c0e00`): restores HP unless KO'd.
    pub fn heal(&mut self, health: &mut f32, max_health: f32, amount: f32) {
        if self.ko || amount < 0.0 {
            return;
        }
        *health = (*health + amount).clamp(0.0, max_health);
        if *health + self.recoverable_hp > max_health {
            self.recoverable_hp = (max_health - *health).max(0.0);
        }
    }

    /// `Mob::vf79` (`0x1400c9910`): drains stamina. Returns `true` if stamina
    /// reached `0.0` (`Mob::vf32(-1) != 0`).
    pub fn drain_stamina(&mut self, stamina: &mut f32, amount: f32) -> bool {
        let cost = amount.max(0.0);
        *stamina = (*stamina - cost).max(0.0);
        *stamina <= 0.0
    }

    /// Adds Ki clamped to `[0, max_ki]`.
    pub fn add_ki(ki: &mut f32, max_ki: f32, amount: f32) {
        *ki = (*ki + amount).clamp(0.0, max_ki);
    }

    /// Resets per-combo counters (`Mob::ResetDamageState`).
    pub fn reset_combo(&mut self) {
        self.combo_count = 0;
        self.combo_damage = 0.0;
        self.last_damage = 0.0;
    }

    /// Advances stamina-break countdown/refill or passive stamina regeneration
    /// by `frames` (1.0 per 60 Hz tick), matching `Mob::Func0EA5A0` and
    /// `Mob::Update` (`mob_decomp.cpp:9433` & `10140..10220`).
    pub fn tick_stamina(
        &mut self,
        stamina: &mut f32,
        max_stamina: f32,
        frames: f32,
        can_regen: bool,
        airborne: bool,
        is_idle: bool,
    ) {
        if !self.is_stamina_broken() {
            self.stamina_break_extra = 0.0;
        }
        if self.stamina_break_frames > 0.0 {
            let frames = frames / (1.0 + self.stamina_break_extra).max(0.01);
            self.stamina_break_frames = (self.stamina_break_frames - frames).max(0.0);
            if self.stamina_break_frames <= 0.0 {
                self.stamina_break_frames = 0.0;
                self.stamina_break_total = 0.0;
                *stamina = max_stamina;
            } else {
                let share = if self.stamina_break_total > 0.0 {
                    (self.stamina_break_frames / self.stamina_break_total).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                *stamina = ((1.0 - share) * max_stamina).clamp(0.0, max_stamina);
            }
        } else if can_regen {
            let rate = if is_idle {
                if airborne {
                    self.stamina_regen_air_idle
                } else {
                    self.stamina_regen_ground_idle
                }
            } else {
                self.stamina_regen_move
            };
            *stamina = (*stamina + rate.max(0.0) * frames).min(max_stamina);
        }
    }
}

impl Checksum for MobStats {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            recoverable_hp,
            kept_health,
            stamina_break_frames,
            stamina_break_extra,
            stamina_break_total,
            break_base_seconds,
            break_setting,
            stamina_regen_move,
            stamina_regen_air_idle,
            stamina_regen_ground_idle,
            attack_melee,
            attack_ki,
            defense,
            attack_scale,
            defense_scale,
            stamina_attack_scale,
            stamina_defense_scale,
            ki_gain_rate,
            combo_count,
            combo_damage,
            last_damage,
            last_attacker,
            ko,
            ground_speed,
            air_speed,
            boost_speed,
            boost_start_speed,
            buff_time,
            revival,
            revive_energy,
            revive_health,
            revive_speed,
            // Never changes in a battle.
            assist: _,
            // Set for the whole battle, and only counts together with `Form`.
        } = self;
        // Recordings made before buffs existed still match.
        if *buff_time != 1.0 {
            buff_time.checksum(h);
        }
        if *kept_health > 0.0 {
            kept_health.checksum(h);
        }
        if *ko {
            revival.checksum(h);
        }
        revive_energy.checksum(h);
        revive_health.checksum(h);
        revive_speed.checksum(h);
        ground_speed.checksum(h);
        air_speed.checksum(h);
        boost_speed.checksum(h);
        boost_start_speed.checksum(h);
        recoverable_hp.checksum(h);
        stamina_break_frames.checksum(h);
        stamina_break_extra.checksum(h);
        stamina_break_total.checksum(h);
        break_base_seconds.checksum(h);
        let BattleSetting {
            max_stamina,
            break_rate,
            // `Statuses` keeps and hashes what it makes of them.
            slow: _,
            candy_seconds: _,
            poison: _,
            sleep_hit: _,
        } = break_setting;
        max_stamina.checksum(h);
        break_rate.checksum(h);
        stamina_regen_move.checksum(h);
        stamina_regen_air_idle.checksum(h);
        stamina_regen_ground_idle.checksum(h);
        attack_melee.checksum(h);
        attack_ki.checksum(h);
        defense.checksum(h);
        for scale in [attack_scale, defense_scale] {
            let HitRates {
                basic_melee,
                basic_ki_blast,
                strike_super,
                ki_blast_super,
            } = scale;
            basic_melee.checksum(h);
            basic_ki_blast.checksum(h);
            strike_super.checksum(h);
            ki_blast_super.checksum(h);
        }
        stamina_attack_scale.checksum(h);
        stamina_defense_scale.checksum(h);
        ki_gain_rate.checksum(h);
        combo_count.checksum(h);
        combo_damage.checksum(h);
        last_damage.checksum(h);
        last_attacker.checksum(h);
        ko.checksum(h);
    }
}
