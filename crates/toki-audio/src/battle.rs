//! Listens to a battle: watches the simulation from outside, tick by tick, and
//! plays what the game would.
//!
//! The simulation knows nothing of this, so sounds cannot make two machines
//! disagree. A rollback can run ticks again, with other events in them. What
//! was heard already is remembered, so nothing plays twice.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use glam::Vec3;
use toki_formats::aur::aura_type;
use toki_formats::bac::{BacSound, BacTypeItems};
use toki_formats::bdm::BdmSubEntry;
use toki_formats::collision::layer;
use toki_sim::mob_action::{MobAction, Trigger};
use toki_sim::{BattleWorld, Fighter, MobStateId, ShotSound, SoundCue};

use crate::bank::Bank;
use crate::lips::MouthMix;
use crate::mixer::{Handle, Listener, MenuCue, Player, category};
use crate::mob_sound::{MobSound, RELEASE, Scene, kind};
use crate::plan::BattleBanks;
use crate::talk::{QuestTalker, Talker};

/// Cues of the battle bank that the engine's code asks for (`MobShareState*`).
mod cue {
    pub const JUST_GUARD: i32 = 0x35;
    pub const KNOCKED_FAR: u32 = 0x36;
    pub const GUARD_BREAK: i32 = 0x44;
    pub const CLASH: i32 = 0x4d;
    pub const RISE: i32 = 0x57;
    pub const FALL: i32 = 0x58;
    pub const STRAFE: u32 = 0x59;
    pub const STRAFE_TURN: i32 = 0x5a;
    pub const LAND: i32 = 0x5b;
    pub const BOOST_TRAIL: u32 = 0x5f;
    /// Of the aura (0x140f6d970): the start with the loop after it, and the end.
    pub const BOOST: u32 = 0x64;
    pub const BOOST_END: u32 = 0x65;
    pub const LOCK_ON: u32 = 125;
    /// An enemy starts to aim at the player.
    pub const LOCKED_ONTO: u32 = 126;
}

/// The wind, in the bank of every stage.
const STAGE_WIND: u32 = 0;
/// Milliseconds the sounds of the last battle take to fade out.
const LEAVE: f32 = 300.0;
/// The same for the music of the online menus, as for that of the character
/// select.
const LOBBY_FADE: f32 = 500.0;
/// How many ticks back a rollback can change what happened.
const ROLLBACK_TICKS: u64 = 16;
/// Actions kept in mind, for a rollback that goes back to one of them.
const ACTIONS: usize = 4;
/// `BoostDash`: ticks between two sounds of the trail, and from which speed on.
const TRAIL_TICKS: i32 = 20;
const TRAIL_SPEED: f32 = 1.5;
/// Sources of sounds that no fighter makes.
const NOBODY: u32 = u32::MAX;

/// BAC type 0x0b flags that are not for [`MobSound::play`].
mod bac_flag {
    pub const FOLLOW: u16 = 0x2;
    /// One at random of those that start together.
    pub const RANDOM: u16 = 0x4;
    pub const CHARGING: u16 = 0x20;
    pub const STOP_ALL_100: u16 = 0x200;
    pub const STOP_100: u16 = 0x400;
}

/// How far the sounds of an action have been played.
#[derive(Debug, Clone, Copy)]
struct Heard {
    starts: u32,
    action: i32,
    replays: i32,
    frame: i32,
}

#[derive(Debug)]
struct Watched {
    sound: MobSound,
    /// The stage of the awoken skill whose character it is ([`BattleBanks::forms`]).
    form: Option<i16>,
    actions: VecDeque<Heard>,
    /// How often the state changed, and what it is.
    state: Option<(u32, MobStateId)>,
    strafe: Option<Handle>,
    trails: Vec<Handle>,
    trail_timer: i32,
    /// Whether the boost dash has its aura, the sounds of the aura that go on
    /// until they are stopped, and those that end by themselves.
    boosting: bool,
    boosts: Vec<Handle>,
    boost_ends: Vec<Handle>,
    action: i32,
}

/// What the lock-on cursor and arrows of the player's HUD show.
#[derive(Debug, Clone)]
struct Locks {
    target: Option<usize>,
    /// The enemies that are locked on to the player.
    aimed_by: Vec<usize>,
}

impl Locks {
    fn of(world: &BattleWorld, player: usize) -> Self {
        let team = world.fighters.get(player).map(|f| f.team);
        let aims = |i: &usize| {
            Some(world.fighters[*i].team) != team && world.lock_target_of(*i) == Some(player)
        };
        Self {
            target: world.lock_target_of(player),
            aimed_by: (0..world.fighters.len()).filter(aims).collect(),
        }
    }

    /// The sound of what newly shows. The cursor (`HudSub_02::SetCursor`) and
    /// the arrows of enemies (`SetMark`) share one sound, and the arrows come
    /// last, so of two in the same tick only theirs is heard.
    fn new_cue(&self, last: &Self) -> Option<u32> {
        if self.aimed_by.iter().any(|i| !last.aimed_by.contains(i)) {
            Some(cue::LOCKED_ONTO)
        } else if self.target.is_some() && self.target != last.target {
            Some(cue::LOCK_ON)
        } else {
            None
        }
    }
}

/// Sounds of the menus: their cues in `CAR_SYS_CMN`. The game's movies ask for
/// them by these numbers (`playSe`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuSound {
    Confirm = 0,
    Cancel = 1,
    /// Another item is selected, or a value changes.
    Move = 3,
    /// A value of the training settings changes.
    Page = 4,
    /// A window with a question opens.
    Open = 5,
    /// Goku says how loud the voices are. Not in that bank: cue 1 of
    /// [`toki_formats::sound_files::voice_sample`].
    Voice = 100,
}

pub const VOICE_SAMPLE: u32 = 1;

/// Plays the sounds of a battle.
#[derive(Debug)]
pub struct BattleSound {
    player: Player,
    banks: BattleBanks,
    fighters: HashMap<u32, Watched>,
    lock_sound: Option<Handle>,
    voice_sample: Option<Handle>,
    /// The music of the online menus, while it is wanted.
    lobby_music: Option<Handle>,
    /// As of the last tick, if there was one.
    locks: Option<Locks>,
    last_tick: Option<u64>,
    /// Hits that were heard, by hit and victim, and shots' sounds.
    hits: VecDeque<(u64, u32, usize)>,
    shots: VecDeque<(u64, ShotSound)>,
    talker: Talker,
    quest_talker: QuestTalker,
    random: u32,
}

impl BattleSound {
    pub fn new(player: Player) -> Self {
        Self {
            player,
            banks: BattleBanks::default(),
            fighters: HashMap::new(),
            lock_sound: None,
            voice_sample: None,
            lobby_music: None,
            locks: None,
            last_tick: None,
            hits: VecDeque::new(),
            shots: VecDeque::new(),
            talker: Talker::default(),
            quest_talker: QuestTalker::default(),
            random: 0x2545_f491,
        }
    }

    pub fn player(&self) -> &Player {
        &self.player
    }

    /// A battle begins: its music starts, and all other sounds end.
    pub fn begin(&mut self, banks: BattleBanks) {
        self.player.stop_all(LEAVE);
        self.player.setup(banks.acf.clone());
        self.banks = banks;
        self.lobby_music = None;
        self.forget();
        if let Some((bank, cue)) = &self.banks.music {
            self.player.play(bank, *cue, None, NOBODY);
        }
        // Stand-in: the game's own way to start this cue is not known.
        if let Some(bank) = &self.banks.stage {
            self.player.play(bank, STAGE_WIND, None, NOBODY);
        }
    }

    /// Starts the music of the online menus or fades it out. If it is that way
    /// already, nothing changes, so it goes on from one of them to the next.
    pub fn set_lobby_music(&mut self, wanted: bool) {
        match (&self.lobby_music, &self.banks.lobby_music) {
            (Some(music), _) if !wanted => {
                music.stop(LOBBY_FADE);
                self.lobby_music = None;
            }
            (None, Some((bank, cue))) if wanted => {
                self.lobby_music = Some(self.player.play(bank, *cue, None, NOBODY));
            }
            _ => {}
        }
    }

    /// The battle jumps to another moment: what plays belongs to the last one.
    /// The music goes on.
    pub fn jump(&mut self) {
        for w in self.fighters.values() {
            w.silence();
        }
        self.forget();
    }

    fn forget(&mut self) {
        let banks = self.banks.fighters.iter();
        self.fighters = banks
            .map(|(id, banks)| (*id, Watched::new(MobSound::new(*id, banks.clone()))))
            .collect();
        self.hits.clear();
        self.shots.clear();
        self.talker.stop();
        self.quest_talker.stop();
        self.last_tick = None;
        self.locks = None;
    }

    /// Plays a sound of the menus, also while the battle is paused. It is
    /// silent until the first battle is loaded.
    pub fn play_menu(&mut self, sound: MenuSound) {
        if sound == MenuSound::Voice {
            // It starts over with every step (`MenuOptionHud::OnVolumeSample`).
            if let Some(last) = self.voice_sample.take() {
                last.stop(0.0);
            }
            let how = MenuCue {
                category: Some(category::STORY_VOICE),
            };
            let bank = self.banks.voice_sample.as_ref();
            self.voice_sample = bank.map(|bank| self.player.play_in_menu(bank, VOICE_SAMPLE, how));
        } else if let Some(bank) = &self.banks.common.system {
            let how = MenuCue { category: None };
            self.player.play_in_menu(bank, sound as u32, how);
        }
    }

    /// A character says this cue of [`BattleBanks::select_voices`].
    pub fn play_select_voice(&mut self, cue: u32) {
        if let Some(bank) = &self.banks.select_voices {
            let how = MenuCue { category: None };
            self.player.play_in_menu(bank, cue, how);
        }
    }

    /// A voice of created characters is tried out. It cuts off the last one.
    pub fn play_voice(&mut self, bank: &Arc<Bank>, cue: u32) {
        if let Some(last) = self.voice_sample.take() {
            last.stop(0.0);
        }
        let how = MenuCue {
            category: Some(category::STORY_VOICE),
        };
        self.voice_sample = Some(self.player.play_in_menu(bank, cue, how));
    }

    /// How the mouths of the fighters are at the last tick, by
    /// [`Fighter::id`]: only of those that speak.
    pub fn mouths(&self) -> HashMap<u32, MouthMix> {
        let mixes = self
            .fighters
            .iter()
            .map(|(id, w)| (*id, w.sound.lips.mix()));
        mixes.filter(|(_, mix)| !mix.is_empty()).collect()
    }

    /// Where the camera is and looks, once per frame.
    pub fn listen(&self, eye: Vec3, look: Vec3) {
        // +X is to the right of +Z in the game's space.
        let right = Vec3::Y.cross(look - eye);
        self.player.listen(Listener {
            position: eye,
            right: right.normalize_or(Vec3::X),
        });
    }

    /// Takes in a tick, as `listener` at this machine hears it. `online` says
    /// that ticks may have run again since the last one. A tick that was seen already changes nothing.
    pub fn note_tick(&mut self, world: &BattleWorld, listener: usize, online: bool) {
        if self.last_tick.is_some_and(|last| world.tick <= last) {
            return;
        }
        self.last_tick = Some(world.tick);
        let (player, common) = (&self.player, &self.banks.common);
        let scene = |fighter: &Fighter| Scene {
            player,
            common,
            place: fighter.center(),
            skill_slot: fighter.mob_action.active_skill_slot(),
            ground: ground_material(world, fighter.position),
        };
        for fighter in world.fighters.iter().filter(|f| !f.is_away()) {
            let Some(w) = self.fighters.get_mut(&fighter.id) else {
                continue;
            };
            // Forms with other skills count as the first stage, the only one
            // that they have.
            let has_form_skills = fighter.mob_action.has_form_skills();
            let form = fighter.form().and_then(|f| f.chara());
            let form = form.or(has_form_skills.then_some(0));
            if w.form != form {
                w.form = form;
                let banks = match form {
                    Some(stage) => self.banks.forms.get(&(fighter.id, stage)),
                    None => self.banks.fighters.get(&fighter.id),
                };
                if let Some(banks) = banks {
                    w.sound.change_banks(banks.clone());
                }
            }
            let lender = fighter.dual_skill_owner();
            let lent = lender.and_then(|id| {
                let skills = &self.banks.fighters.get(&id)?.skills;
                let slot = usize::from(fighter.dual.skill_slot());
                Some((slot, skills.get(slot)?.clone()))
            });
            w.sound.lend_skill(lent);
            w.note_state(fighter, &scene(fighter));
            w.note_action(fighter, online, &scene(fighter), &mut self.random);
        }
        self.note_hits(world);
        self.note_shots(world);
        for fighter in &world.fighters {
            if let Some(w) = self.fighters.get_mut(&fighter.id) {
                w.update(fighter);
            }
        }
        self.note_locks(world, listener);
        if world.demo.as_ref().is_some_and(|d| d.clears_the_stage()) {
            self.fighters.values().for_each(Watched::silence);
        }
        if let Some(voices) = &self.banks.quest {
            (self.quest_talker).note_tick(world, voices, &self.player);
        }
        let mouths = (self.talker).note_tick(world, listener, &self.banks, &self.player);
        for (id, line) in mouths {
            if let Some(w) = self.fighters.get_mut(&id) {
                w.sound.lips.speak(line);
            }
        }
    }

    /// `Mob::Func0E2620`: the sound of each hit that landed.
    fn note_hits(&mut self, world: &BattleWorld) {
        let tick = world.tick;
        self.hits.retain(|(t, ..)| t + ROLLBACK_TICKS >= tick);
        for resolved in &world.resolved_hits {
            let key = (resolved.hit_id, resolved.victim);
            if self
                .hits
                .iter()
                .any(|(_, id, victim)| (*id, *victim) == key)
            {
                continue;
            }
            self.hits.push_back((tick, key.0, key.1));
            let Some(hit) = world.hits.iter().find(|h| {
                h.hit_id == resolved.hit_id
                    && h.attacker == resolved.attacker
                    && h.victim == resolved.victim
            }) else {
                continue;
            };
            let (Some(attacker), Some(victim)) = (
                world.fighters.get(hit.attacker),
                world.fighters.get(hit.victim),
            ) else {
                continue;
            };
            if resolved.next_state.is_some()
                && let Some(w) = self.fighters.get_mut(&victim.id)
            {
                w.sound.stop_all_100();
            }
            if resolved.super_armored && victim.is_countering() {
                continue;
            }
            let entry = world
                .hit_bdm(hit)
                .and_then(|bdm| bdm.find(resolved.bdm_entry_id))
                .and_then(|e| e.sub_entries.get(usize::from(hit.bdm_state)));
            let command = attacker.command.buffered_result().resolved.as_ref();
            let button = command.map(|c| c.receiver_type);
            let Some((kind, cue)) = entry.and_then(|e| hit_cue(e, button)) else {
                continue;
            };
            // Sounds of a fighter or a skill are those of the attacker.
            let by_attacker = matches!(
                kind,
                kind::FIGHTER | kind::VOICE | kind::SKILL | kind::SKILL_VOICE
            );
            let maker = if by_attacker { attacker } else { victim };
            let scene = Scene {
                player: &self.player,
                common: &self.banks.common,
                place: victim.center(),
                skill_slot: hit.skill_slot,
                ground: ground_material(world, victim.position),
            };
            if let Some(w) = self.fighters.get_mut(&maker.id) {
                w.sound.play_hit(kind, cue, &scene);
            }
        }
    }

    /// `BsaRunner::RunSound` and the sounds of a shot that meets the stage.
    fn note_shots(&mut self, world: &BattleWorld) {
        const PASS_FLAGS: u16 = 0x1000;
        const STOP: u16 = 0x2000;
        let tick = world.tick;
        self.shots.retain(|(t, _)| t + ROLLBACK_TICKS >= tick);
        for event in &world.shot_sounds {
            let before = |(t, heard): &(u64, ShotSound)| *t != tick && heard == event;
            // A shot can meet the stage tick after tick.
            let again = !matches!(event.cue, SoundCue::Stage { .. });
            if again && self.shots.iter().any(before) {
                continue;
            }
            self.shots.push_back((tick, *event));
            let Some(fighter) = world.fighters.get(event.owner) else {
                continue;
            };
            let Some(w) = self.fighters.get_mut(&fighter.id) else {
                continue;
            };
            let scene = Scene {
                player: &self.player,
                common: &self.banks.common,
                place: fighter.center(),
                skill_slot: event.skill_slot,
                ground: ground_material(world, fighter.position),
            };
            match event.cue {
                SoundCue::Item { bank, cue, flags } => {
                    let Some(kind) = shot_kind(bank) else {
                        continue;
                    };
                    if flags & STOP != 0 {
                        w.sound.stop_skill(kind, cue as u32, event.skill_slot);
                    } else {
                        let flags = if flags & PASS_FLAGS != 0 { flags } else { 0 };
                        w.sound.play(kind, cue, u32::from(flags), &scene);
                    }
                }
                SoundCue::Stage { bank, cue } => {
                    if let Some(kind) = shot_kind(bank) {
                        w.sound.play(kind, cue, 0, &scene);
                    }
                }
                SoundCue::Over => w.sound.stop_skill_slot(event.skill_slot),
            }
        }
    }

    fn note_locks(&mut self, world: &BattleWorld, listener: usize) {
        let locks = Locks::of(world, listener);
        // Those that a battle starts with are there before the HUD shows.
        let cue = self.locks.as_ref().and_then(|last| locks.new_cue(last));
        self.locks = Some(locks);
        if let (Some(cue), Some(bank)) = (cue, &self.banks.common.battle) {
            if let Some(last) = self.lock_sound.take() {
                last.stop(0.0);
            }
            self.lock_sound = Some(self.player.play(bank, cue, None, NOBODY));
        }
    }
}

/// The kind of sound for a bank number of a shot's file.
fn shot_kind(bank: u16) -> Option<i32> {
    match bank {
        0 => Some(kind::BATTLE),
        1 => Some(kind::FIGHTER),
        2 => Some(kind::GROUND),
        3 => Some(kind::SKILL),
        _ => None,
    }
}

/// `MobSound::GetHitCue` (0x140115680): kind and cue of a hit. `button` is
/// the kind of input that the attacker's last command came from.
fn hit_cue(entry: &BdmSubEntry, button: Option<i32>) -> Option<(i32, u32)> {
    let at = |i: usize| i16::from_le_bytes([entry.raw[i], entry.raw[i + 1]]);
    let (kind, own) = (at(0x0c), at(0x0e));
    if kind < 0 {
        return None;
    }
    if own >= 0 {
        return Some((i32::from(kind), own as u32));
    }
    let strong = button == Some(2);
    let cue = match entry.damage_type {
        1 if matches!(button, Some(2..=4 | 11)) => 0x3d,
        1 => 0x39,
        2 | 0x14 | 0x15 => 0x44,
        3 | 5 | 6 | 8 => 0x32 + 3 * u32::from(strong),
        7 | 0x19..=0x1c => 0x34 + u32::from(strong),
        4 | 9 => 0x33 + 2 * u32::from(strong),
        _ => return None,
    };
    Some((kind::BATTLE, cue))
}

/// What the ground is made of right at a fighter's feet.
fn ground_material(world: &BattleWorld, feet: Vec3) -> Option<u32> {
    let solid = |l: u32| layer::is_solid(l) && l != layer::INVISIBLE_WALL;
    let hits = world
        .terrain
        .ray_hits(feet + Vec3::Y, feet - Vec3::Y, solid);
    let hit = hits.first()?;
    const WALKABLE: [u32; 5] = [1, 2, 4, 5, 9];
    WALKABLE.contains(&hit.layer).then_some(hit.material)
}

fn is_strafing(action: i32) -> bool {
    (3..=6).contains(&action)
}

impl Watched {
    fn new(sound: MobSound) -> Self {
        Self {
            form: None,
            sound,
            actions: VecDeque::new(),
            state: None,
            strafe: None,
            trails: Vec::new(),
            trail_timer: 0,
            boosting: false,
            boosts: Vec::new(),
            boost_ends: Vec::new(),
            action: -1,
        }
    }

    fn silence(&self) {
        let handles = self.strafe.iter().chain(&self.trails);
        let handles = handles.chain(&self.boosts).chain(&self.boost_ends);
        handles.for_each(|h| h.stop(RELEASE));
        self.sound.silence();
    }

    fn play(&mut self, cue: i32, flags: u32, scene: &Scene) {
        self.sound.play(kind::BATTLE, cue, flags, scene);
    }

    /// What the states of a fighter sound like, and what a change of state
    /// stops (`Mob::SetupState`).
    fn note_state(&mut self, fighter: &Fighter, scene: &Scene) {
        use MobStateId::*;
        let now = (fighter.state.changes, fighter.state.id);
        let last = self.state.replace(now);
        let id = fighter.state.id;
        if last.is_some_and(|last| last != now) {
            let hurt = matches!(id, Damage | DamageAir | YorokeDamage | LockSkillDamage);
            if !hurt {
                if !matches!(id, Fw | ShootingFw) {
                    self.sound.play_hold_end(scene);
                }
                self.sound.stop_holds();
            }
            self.sound.stop_all_40();
            if id != Skill {
                self.sound.stop_all_800();
            }
            match last.map(|(_, id)| id) {
                Some(Rise) => {
                    (self.sound).stop_following(kind::BATTLE, cue::FALL as u32);
                    self.play(cue::LAND, 0, scene);
                }
                Some(Run) => {
                    self.end_strafe();
                    self.play(cue::LAND, 0, scene);
                }
                Some(BoostDash) => {
                    for trail in self.trails.drain(..) {
                        trail.stop(RELEASE);
                    }
                }
                _ => {}
            }
            if id != BoostDash {
                // Also for the aura of a move that was cut short.
                self.stop_boosts();
            }
            match id {
                JustGuard => self.play(cue::JUST_GUARD, 0, scene),
                GuardBreak => self.play(cue::GUARD_BREAK, 0, scene),
                BoostDash => self.trail_timer = 0,
                LockSkill => self.sound.stop_all_100(),
                Dokabaki => {
                    self.play(cue::CLASH, 0, scene);
                    self.sound.stop_all_100();
                }
                Run => self.action = -1,
                _ => {}
            }
        }
        if matches!(id, Down | GuardBreak | FloatDown) {
            (self.sound).end_hold(kind::BATTLE, cue::KNOCKED_FAR, scene);
        }
    }

    fn note_action(&mut self, fighter: &Fighter, online: bool, scene: &Scene, random: &mut u32) {
        let action = &fighter.mob_action;
        let id = action.action_id();
        let same = |h: &Heard| h.starts == action.starts() && h.action == id;
        let known = self.actions.iter().position(same);
        let is_new = known.is_none();
        let from = match known.map(|i| self.actions[i]) {
            // It goes on, or a rollback changed when it started.
            Some(h) if h.replays == action.replay_count() => h.frame,
            Some(h) if h.replays < action.replay_count() => action.prev_frame(),
            Some(_) => action.frame(),
            // The tick it started in may be among those that ran again.
            None if online && action.prev_frame() < (ROLLBACK_TICKS as i32) << 16 => -1,
            None => action.prev_frame(),
        };
        let heard = Heard {
            starts: action.starts(),
            action: id,
            replays: action.replay_count(),
            frame: match known.map(|i| self.actions[i]) {
                Some(h) if h.replays == action.replay_count() => h.frame.max(action.frame()),
                _ => action.frame(),
            },
        };
        match known {
            Some(i) => self.actions[i] = heard,
            None => {
                self.actions.push_front(heard);
                self.actions.truncate(ACTIONS);
            }
        }
        if is_new {
            // `Mob::PlayAction`.
            self.sound.stop_all_following();
            self.sound.stop_all_08();
        }
        self.movement(fighter, is_new, scene);
        self.boost(fighter, scene);
        if action.is_active() {
            self.run_aura(action, from, scene);
            self.run_items(action, from, scene, random);
        }
    }

    /// Sounds of flying, which the states play and not the actions.
    fn movement(&mut self, fighter: &Fighter, is_new: bool, scene: &Scene) {
        const FOLLOW: u32 = crate::mob_sound::flag::FOLLOW;
        let id = fighter.mob_action.action_id();
        let last = std::mem::replace(&mut self.action, id);
        match fighter.state.id {
            MobStateId::Rise if is_new && id == toki_sim::mob_state::cmn::RISE => {
                self.play(cue::RISE, FOLLOW, scene);
            }
            MobStateId::Fall if is_new => match id {
                toki_sim::mob_state::cmn::FALL => self.play(cue::FALL, FOLLOW, scene),
                // It lands.
                _ if last == toki_sim::mob_state::cmn::FALL => self.play(cue::LAND, 0, scene),
                _ => {}
            },
            MobStateId::Run if id != last => match (is_strafing(last), is_strafing(id)) {
                (false, true) => {
                    if self.strafe.is_none()
                        && let Some(bank) = &scene.common.battle
                    {
                        let place = Some(scene.place);
                        let sound = scene.player.play(bank, cue::STRAFE, place, fighter.id);
                        self.strafe = Some(sound);
                    }
                    self.play(cue::STRAFE_TURN, 0, scene);
                }
                (true, true) => self.play(cue::STRAFE_TURN, 0, scene),
                (true, false) => {
                    self.end_strafe();
                    self.play(cue::LAND, 0, scene);
                }
                (false, false) => {}
            },
            MobStateId::BoostDash => {
                if fighter.mob_action.anim_speed() < TRAIL_SPEED {
                    self.trail_timer = (self.trail_timer - 1).max(0);
                } else if self.trail_timer <= 0
                    && let Some(bank) = &scene.common.battle
                {
                    self.trail_timer = TRAIL_TICKS;
                    let place = Some(scene.place);
                    let trail = scene.player.play(bank, cue::BOOST_TRAIL, place, fighter.id);
                    self.trails.push(trail);
                }
            }
            _ => {}
        }
    }

    /// `MobShareStateBoostDash::OnUpdate`: the aura is there during the loop.
    fn boost(&mut self, fighter: &Fighter, scene: &Scene) {
        let boosting = fighter.has_boost_aura();
        if boosting != std::mem::replace(&mut self.boosting, boosting) {
            if boosting {
                self.start_boost(scene);
            } else {
                self.end_boost(scene);
            }
        }
    }

    /// 0x140103e40, for the boost and for its end.
    fn play_aura(&self, cue: u32, scene: &Scene) -> Option<Handle> {
        let bank = scene.common.battle.as_ref()?;
        let place = Some(scene.place);
        Some((scene.player).play(bank, cue, place, self.sound.source()))
    }

    fn start_boost(&mut self, scene: &Scene) {
        let sound = self.play_aura(cue::BOOST, scene);
        self.boosts.extend(sound);
    }

    fn end_boost(&mut self, scene: &Scene) {
        self.stop_boosts();
        let sound = self.play_aura(cue::BOOST_END, scene);
        self.boost_ends.extend(sound);
    }

    fn stop_boosts(&mut self) {
        for sound in self.boosts.drain(..) {
            sound.stop(RELEASE);
        }
    }

    /// `MobAction::vf29` and 0x140102af0: the aura of a move, such as a burst
    /// dash.
    fn run_aura(&mut self, action: &MobAction, from: i32, scene: &Scene) {
        const STOPS: u16 = 1;
        const EACH_REPLAY: u16 = 8;
        let Some(entry) = action.entry() else {
            return;
        };
        let items = entry.types.iter().filter_map(|t| match t {
            BacTypeItems::AuraEffect(items) => Some(items),
            _ => None,
        });
        for item in items.flatten() {
            let trigger = action.trigger_from(from, action.frame(), &item.hdr);
            if !matches!(trigger, Trigger::Enter | Trigger::EnterAndExit)
                || from == action.frame()
                || (action.replay_count() > 0 && item.flags & EACH_REPLAY == 0)
            {
                continue;
            }
            match usize::from(item.aura_type) {
                aura_type::BOOST_START => self.start_boost(scene),
                aura_type::BOOST_LOOP if item.flags & STOPS != 0 => self.stop_boosts(),
                aura_type::BOOST_END => self.end_boost(scene),
                _ => {}
            }
        }
    }

    fn end_strafe(&mut self) {
        if let Some(sound) = self.strafe.take() {
            sound.stop(RELEASE);
        }
    }

    /// `MobAction::vf17` (0x1400fc500): the sounds in the action's own data.
    fn run_items(&mut self, action: &MobAction, from: i32, scene: &Scene, random: &mut u32) {
        let Some(entry) = action.entry() else {
            return;
        };
        let mut choices: Vec<&BacSound> = Vec::new();
        let items = entry.types.iter().filter_map(|t| match t {
            BacTypeItems::Sound(items) => Some(items),
            _ => None,
        });
        for item in items.flatten() {
            let trigger = action.trigger_from(from, action.frame(), &item.hdr);
            if !trigger.is_active() || from == action.frame() {
                continue;
            }
            let (kind, cue) = (i32::from(item.acb_type), i32::from(item.cue_id));
            let starts = matches!(trigger, Trigger::Enter | Trigger::EnterAndExit);
            let has = |f: u16| item.flags & f != 0;
            if has(bac_flag::FOLLOW) {
                match trigger {
                    Trigger::Enter => self.sound.play(kind, cue, u32::from(item.flags), scene),
                    Trigger::Exit => self.sound.stop_following(kind, cue as u32),
                    _ => {}
                }
            } else if has(bac_flag::RANDOM) {
                choices.push(item);
            } else if has(bac_flag::CHARGING) && action.charge_time().is_none() {
            } else if has(bac_flag::STOP_ALL_100) {
                self.sound.stop_all_100();
            } else if has(bac_flag::STOP_100) {
                self.sound.stop_100(kind, cue as u32);
            } else if starts {
                self.sound.play(kind, cue, u32::from(item.flags), scene);
            }
        }
        while let Some(first) = choices.first() {
            let start = first.hdr.start_time;
            let together: Vec<_> = choices
                .extract_if(.., |c| c.hdr.start_time == start)
                .collect();
            // xorshift32. The battle's own numbers are not for sounds.
            *random ^= *random << 13;
            *random ^= *random >> 17;
            *random ^= *random << 5;
            let item = together[*random as usize % together.len()];
            let (kind, cue) = (i32::from(item.acb_type), i32::from(item.cue_id));
            self.sound.play(kind, cue, u32::from(item.flags), scene);
        }
    }

    fn update(&mut self, fighter: &Fighter) {
        self.sound.lips.advance();
        let place = fighter.center();
        self.sound.update(place);
        self.trails.retain(|t| !t.is_over());
        self.boost_ends.retain(|t| !t.is_over());
        let sounds = self.strafe.iter().chain(&self.trails);
        for sound in sounds.chain(&self.boosts).chain(&self.boost_ends) {
            sound.move_to(place);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::acb::TrackStep;
    use toki_formats::bac::{BacEntry, BacFile, BacItemHeader};
    use toki_sim::mob_action::{BacSet, slot};

    use super::*;
    use crate::mixer::tests::{bank, cue};
    use crate::mixer::{Mixer, mixer};
    use crate::mob_sound::{CommonBanks, FighterBanks};

    const CUES: u32 = 0x80;

    /// A battle in which both fighters have two actions: the first plays cue 1
    /// at its third frame, the second cue 2 at once.
    fn battle() -> (BattleWorld, BattleSound, Mixer) {
        let action = |index: usize, start_time: i16, cue_id: u16| BacEntry {
            index,
            flags: 0,
            unk06: 0,
            types: vec![BacTypeItems::Sound(vec![BacSound {
                hdr: BacItemHeader {
                    start_time,
                    duration: 1,
                    ..Default::default()
                },
                acb_type: 0,
                flags: 0,
                cue_id,
                unk0e: 0,
            }])],
        };
        let bac = BacFile {
            header_floats: [0.0; 12],
            entries: [action(0, 3, 1), action(1, 0, 2)]
                .into_iter()
                .chain((2..10).map(|i| action(i, 0, 3)))
                .collect(),
        };
        let mut set = BacSet::default();
        set.slots[slot::CHARA] = Some(bac);
        let set = Arc::new(set);
        let mut world = BattleWorld::new_training_arena();
        for fighter in &mut world.fighters {
            fighter.set_bac(set.clone());
        }
        let cues = (0..CUES).map(|id| cue(id, vec![TrackStep::Play(0)]));
        let banks = BattleBanks {
            common: CommonBanks {
                battle: Some(bank("COMMON", cues.collect())),
                ..Default::default()
            },
            fighters: (world.fighters.iter())
                .map(|f| (f.id, FighterBanks::default()))
                .collect(),
            ..Default::default()
        };
        let (player, mixer) = mixer(48_000);
        let mut sound = BattleSound::new(player);
        sound.begin(banks);
        (world, sound, mixer)
    }

    /// Runs the first fighter's action for a tick, as the simulation would.
    fn advance(world: &mut BattleWorld) {
        world.tick += 1;
        world.fighters[0].mob_action.advance();
    }

    fn playing(mixer: &mut Mixer) -> usize {
        mixer.render(&mut [0.0; 2]);
        mixer.playing()
    }

    #[test]
    fn the_lobby_music_goes_on_until_the_online_menus_are_left() {
        let (player, mut mixer) = mixer(48_000);
        let mut sound = BattleSound::new(player);
        let music = bank("MUSIC", vec![cue(23, vec![TrackStep::Play(0)])]);
        let banks = BattleBanks {
            lobby_music: Some((music, 23)),
            ..Default::default()
        };
        sound.begin(banks.clone());
        sound.set_lobby_music(false);
        assert_eq!(playing(&mut mixer), 0);
        for _ in 0..3 {
            sound.set_lobby_music(true);
            assert_eq!(playing(&mut mixer), 1);
        }
        sound.set_lobby_music(false);
        mixer.render(&mut vec![0.0; 48_000 * 2]);
        assert_eq!(playing(&mut mixer), 0);
        // After a battle it starts again.
        sound.set_lobby_music(true);
        sound.begin(banks);
        mixer.render(&mut vec![0.0; 48_000 * 2]);
        assert_eq!(playing(&mut mixer), 0);
        sound.set_lobby_music(true);
        assert_eq!(playing(&mut mixer), 1);
    }

    #[test]
    fn an_action_plays_its_sounds_once() {
        let (mut world, mut sound, mut mixer) = battle();
        assert!(world.fighters[0].mob_action.start_action(0));
        for tick in 1..10 {
            advance(&mut world);
            sound.note_tick(&world, 0, false);
            sound.note_tick(&world, 0, false);
            let heard = usize::from(world.fighters[0].mob_action.frame() >= 3 << 16);
            assert_eq!(playing(&mut mixer), heard, "tick {tick}");
        }
    }

    #[test]
    fn a_rollback_plays_nothing_twice() {
        let (mut world, mut sound, mut mixer) = battle();
        world.fighters[0].mob_action.start_action(0);
        for _ in 0..5 {
            advance(&mut world);
            sound.note_tick(&world, 0, true);
        }
        assert_eq!(playing(&mut mixer), 1);
        // It turns out that the action started three ticks later.
        world.fighters[0].mob_action = {
            let (mut late, ..) = battle();
            late.fighters[0].mob_action.start_action(0);
            advance(&mut late);
            advance(&mut late);
            late.fighters[0].mob_action.clone()
        };
        for _ in 0..5 {
            advance(&mut world);
            sound.note_tick(&world, 0, true);
        }
        assert_eq!(playing(&mut mixer), 1);
    }

    #[test]
    fn a_rollback_still_plays_what_was_missed() {
        let (mut world, mut sound, mut mixer) = battle();
        world.tick = 1;
        sound.note_tick(&world, 0, true);
        // The other player pressed a button four ticks ago.
        world.fighters[0].mob_action.start_action(1);
        for _ in 0..4 {
            advance(&mut world);
        }
        sound.note_tick(&world, 0, true);
        assert_eq!(playing(&mut mixer), 1);
    }

    #[test]
    fn a_jump_silences_the_fighters() {
        let (mut world, mut sound, mut mixer) = battle();
        world.fighters[0].state.id = MobStateId::Run;
        sound.note_tick(&world, 0, false);
        world.tick += 1;
        world.fighters[0].state.changes += 1;
        world.fighters[0].state.id = MobStateId::JustGuard;
        sound.note_tick(&world, 0, false);
        // The end of the run, and the guard.
        assert_eq!(playing(&mut mixer), 2);
        sound.jump();
        world.tick = 0;
        sound.note_tick(&world, 0, false);
        assert_eq!(playing(&mut mixer), 2, "short sounds end by themselves");
    }

    #[test]
    fn a_boost_dash_sounds_until_it_ends() {
        let (mut world, mut sound, mut mixer) = battle();
        let mut tick = |world: &mut BattleWorld, id, action| {
            world.tick += 1;
            let fighter = &mut world.fighters[0];
            fighter.state.changes += u32::from(fighter.state.id != id);
            fighter.state.id = id;
            fighter.mob_action.start_action(action);
            sound.note_tick(world, 0, false);
            let boosts = &sound.fighters[&world.fighters[0].id];
            (boosts.boosts.len(), boosts.boost_ends.len())
        };
        const LOOP: i32 = toki_sim::mob_state::cmn::BOOST_LOOP;
        const STOP: i32 = toki_sim::mob_state::cmn::BOOST_STOP;
        assert_eq!(tick(&mut world, MobStateId::BoostDash, 0), (0, 0));
        assert_eq!(tick(&mut world, MobStateId::BoostDash, LOOP), (1, 0));
        assert_eq!(tick(&mut world, MobStateId::BoostDash, STOP), (0, 1));
        // A hit cuts it short.
        tick(&mut world, MobStateId::BoostDash, LOOP);
        assert_eq!(tick(&mut world, MobStateId::Damage, 0).0, 0);
        assert!(playing(&mut mixer) > 0);
    }

    #[test]
    fn hits_sound_like_their_kind() {
        let mut entry = BdmSubEntry {
            damage_type: 3,
            ..demo_entry()
        };
        entry.raw[0x0e..0x10].copy_from_slice(&(-1i16).to_le_bytes());
        assert_eq!(hit_cue(&entry, None), Some((0, 0x32)));
        assert_eq!(hit_cue(&entry, Some(2)), Some((0, 0x35)));
        entry.damage_type = 1;
        assert_eq!(hit_cue(&entry, Some(11)), Some((0, 0x3d)));
        entry.raw[0x0c..0x10].copy_from_slice(&[10, 0, 7, 0]);
        assert_eq!(hit_cue(&entry, Some(2)), Some((10, 7)));
        entry.raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_le_bytes());
        assert_eq!(hit_cue(&entry, Some(2)), None);
    }

    #[test]
    fn lock_ons_sound_from_the_listeners_side() {
        let mut world = BattleWorld::new_training_arena();
        // What each player hears when the fighters' lock-ons change like this.
        let mut heard = |before: [Option<usize>; 2], after: [Option<usize>; 2]| {
            [0, 1].map(|listener| {
                let [last, now] = [before, after].map(|locks| {
                    for (fighter, lock) in world.fighters.iter_mut().zip(locks) {
                        fighter.lock_on = lock;
                    }
                    Locks::of(&world, listener)
                });
                now.new_cue(&last)
            })
        };
        const ON: Option<u32> = Some(cue::LOCK_ON);
        const ONTO: Option<u32> = Some(cue::LOCKED_ONTO);
        let (p1, p2, both) = ([Some(1), None], [None, Some(0)], [Some(1), Some(0)]);
        assert_eq!(heard(both, both), [None, None]);
        assert_eq!(heard(both, p1), [None, None], "letting go is silent");
        assert_eq!(heard(p2, both), [ON, ONTO]);
        assert_eq!(heard(p1, both), [ONTO, ON]);
        assert_eq!(heard([None; 2], both), [ONTO, ONTO], "the arrow comes last");
    }

    #[test]
    fn the_lock_ons_at_the_start_are_silent() {
        let (mut world, mut sound, mut mixer) = battle();
        world.tick = 1;
        sound.note_tick(&world, 0, false);
        assert!(sound.lock_sound.is_none());
        world.tick += 1;
        world.fighters[1].lock_on = None;
        sound.note_tick(&world, 0, false);
        world.tick += 1;
        world.fighters[1].lock_on = Some(0);
        sound.note_tick(&world, 0, false);
        assert!(sound.lock_sound.is_some());
        assert_eq!(playing(&mut mixer), 1);
    }

    fn demo_entry() -> BdmSubEntry {
        let mut world = BattleWorld::new_training_arena();
        let bac = world.fighters.remove(0).mob_action.bac().clone();
        let bdm = bac.chara_bdm.as_ref().expect("the demo has hits");
        let mut entry = bdm.entries[0].sub_entries[0];
        entry.raw = [0; _];
        entry
    }
}
