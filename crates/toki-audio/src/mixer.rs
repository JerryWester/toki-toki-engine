//! Plays cues: what the sound library (CRI Atom) does for the game.
//!
//! [`Player`] is the side of the game. It sends commands to the [`Mixer`],
//! which the audio device asks for samples on a thread of its own.
//!
//! What the cue sheets ask of the library and this leaves out is listed in
//! `docs/PLACEHOLDERS.md`: the effects of the buses, above all.

use std::collections::HashMap;
use std::f32::consts::FRAC_PI_4;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use glam::Vec3;
use toki_formats::acb::{Order, Params, Sends, Track, TrackStep, Wave};
use toki_formats::acf::{Acf, Ducking};

use crate::bank::Bank;
use crate::compressor::Chain;
use crate::hca::Reader;

/// Categories of `CARROT_SOUND.acf`.
pub mod category {
    pub const MUSIC: u32 = 0;
    pub const BATTLE_VOICE: u32 = 3;
    pub const STORY_VOICE: u32 = 4;
    pub const IN_BATTLE_VOICE: u32 = 5;

    pub fn is_voice(category: u32) -> bool {
        matches!(category, BATTLE_VOICE | STORY_VOICE | IN_BATTLE_VOICE | 11)
    }
}

/// Distance in metres at which the curves end (`MobSound`).
const RANGE: f32 = 100.0;
/// Volumes change in steps of this many samples, with a slope in between.
const BLOCK: usize = 128;
/// Shortest fade in milliseconds. A sound cut off at once clicks.
const NO_CLICK: f32 = 5.0;

/// The ears.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    /// Unit vector to its right.
    pub right: Vec3,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            right: Vec3::X,
        }
    }
}

/// What the player of the engine sets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volumes {
    pub all: f32,
    pub music: f32,
    pub voices: f32,
    /// Everything else.
    pub effects: f32,
}

impl Default for Volumes {
    fn default() -> Self {
        Self {
            all: 1.0,
            music: 1.0,
            voices: 1.0,
            effects: 1.0,
        }
    }
}

#[derive(Debug)]
enum Command {
    Setup(Arc<Acf>),
    Play(Box<Request>),
    Move(u64, Vec3),
    /// Fades out over so many milliseconds.
    Stop(u64, f32),
    StopAll(f32),
    Listen(Listener),
    Volumes(Volumes),
    /// Whether all but the music stands still.
    Hold(bool),
}

/// How a menu plays a cue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuCue {
    pub volume: f32,
    /// In place of the cue's own, if it has none.
    pub category: Option<u32>,
}

#[derive(Debug)]
struct Request {
    id: u64,
    bank: Arc<Bank>,
    cue: u32,
    /// Without one it is heard the same everywhere.
    place: Option<Vec3>,
    /// A menu's sounds play on while the others are held.
    menu: Option<MenuCue>,
    /// Cues act only on those of the same source.
    source: u32,
    over: Arc<AtomicBool>,
}

/// Starts sounds. Without a [`Mixer`] at the other end nothing happens, and
/// every sound is over at once.
#[derive(Debug, Clone)]
pub struct Player {
    commands: Sender<Command>,
    next: Arc<AtomicU64>,
}

/// A sound that was started. It goes on when this is dropped.
#[derive(Debug, Clone)]
pub struct Handle {
    id: u64,
    commands: Sender<Command>,
    over: Arc<AtomicBool>,
}

/// Both ends for a device with this many samples per second.
pub fn mixer(rate: u32) -> (Player, Mixer) {
    let (commands, receiver) = channel();
    let player = Player {
        commands,
        next: Arc::default(),
    };
    (player, Mixer::new(rate, receiver))
}

impl Player {
    pub fn setup(&self, acf: Arc<Acf>) {
        self.send(Command::Setup(acf));
    }

    /// Plays a cue. `source` is who makes it: a cue that stops others only
    /// stops those of the same source.
    pub fn play(&self, bank: &Arc<Bank>, cue: u32, place: Option<Vec3>, source: u32) -> Handle {
        self.request(bank, cue, place, source, None)
    }

    /// Plays a cue of a menu, also while the battle's sounds are held.
    pub fn play_in_menu(&self, bank: &Arc<Bank>, cue: u32, how: MenuCue) -> Handle {
        self.request(bank, cue, None, u32::MAX, Some(how))
    }

    fn request(
        &self,
        bank: &Arc<Bank>,
        cue: u32,
        place: Option<Vec3>,
        source: u32,
        menu: Option<MenuCue>,
    ) -> Handle {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let found = bank.sheet.cue(cue);
        match found {
            Some(c) => log::debug!("{} {cue} {}", bank.sheet.name, c.name),
            None => log::debug!("{} has no cue {cue}", bank.sheet.name),
        }
        let over = Arc::new(AtomicBool::new(found.is_none()));
        if !over.load(Ordering::Relaxed) {
            let request = Request {
                id,
                bank: bank.clone(),
                cue,
                place,
                menu,
                source,
                over: over.clone(),
            };
            if self
                .commands
                .send(Command::Play(Box::new(request)))
                .is_err()
            {
                over.store(true, Ordering::Relaxed);
            }
        }
        Handle {
            id,
            commands: self.commands.clone(),
            over,
        }
    }

    /// Sounds that already play only notice when they are moved.
    pub fn listen(&self, listener: Listener) {
        self.send(Command::Listen(listener));
    }

    pub fn set_volumes(&self, volumes: Volumes) {
        self.send(Command::Volumes(volumes));
    }

    /// Stops all sounds but the music where they are, or lets them go on.
    pub fn hold(&self, held: bool) {
        self.send(Command::Hold(held));
    }

    pub fn stop_all(&self, fade: f32) {
        self.send(Command::StopAll(fade));
    }

    fn send(&self, command: Command) {
        // Without a device nobody listens.
        let _ = self.commands.send(command);
    }
}

impl Handle {
    /// Fades out over so many milliseconds.
    pub fn stop(&self, fade: f32) {
        let _ = self.commands.send(Command::Stop(self.id, fade));
    }

    pub fn move_to(&self, place: Vec3) {
        let _ = self.commands.send(Command::Move(self.id, place));
    }

    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }
}

/// Makes the samples.
pub struct Mixer {
    rate: f32,
    commands: Receiver<Command>,
    acf: Arc<Acf>,
    /// Current volume of each of [`Acf::ducking`].
    ducking: Vec<f32>,
    /// Effects of the buses.
    battle: Chain,
    hits: Chain,
    listener: Listener,
    volumes: Volumes,
    /// Whether all but the music stands still.
    is_held: bool,
    /// Sounds that stand still.
    held: Vec<Sound>,
    sounds: Vec<Sound>,
    /// By bank and cue, for the cues whose tracks take turns: the last one.
    turns: HashMap<(String, u32), usize>,
    random: u64,
    /// What keeps loud moments below the highest value a device takes.
    limit: f32,
}

/// Where a sound is, and the ears that hear it. As in the game both stay as
/// they were when it started, unless it is moved: a camera that leaves does
/// not leave the sound behind.
#[derive(Debug, Clone, Copy)]
struct Place {
    at: Vec3,
    heard_by: Listener,
}

/// A cue that plays.
struct Sound {
    /// None for one that another cue started.
    id: Option<u64>,
    bank: Arc<Bank>,
    cue: u32,
    place: Option<Place>,
    is_menu: bool,
    source: u32,
    over: Arc<AtomicBool>,
    category: Option<u32>,
    volume: f32,
    sends: Sends,
    curves: Vec<String>,
    tracks: Vec<TrackRun>,
    /// Index of an action of the cue and samples until it happens.
    actions: Vec<(usize, f64)>,
    voices: Vec<Voice>,
    /// Change of `fading` per sample once it stops.
    fade: Option<f32>,
    fading: f32,
    /// Left and right at the end of the last block.
    gains: Option<[f32; 2]>,
}

struct TrackRun {
    index: usize,
    step: usize,
    loop_start: usize,
    /// Samples until the next step.
    wait: f64,
}

/// A wave that plays.
struct Voice {
    reader: Reader,
    looped: Option<(usize, usize)>,
    volume: f32,
    /// Samples until it starts.
    delay: usize,
    /// Next sample to read, and those around the place now.
    next: usize,
    around: [[f32; 2]; 4],
    /// Place between the middle two, and how far one sample goes.
    part: f64,
    pace: f64,
    /// Fade in: volume now and its change per sample.
    attack: (f32, f32),
}

impl Mixer {
    fn new(rate: u32, commands: Receiver<Command>) -> Self {
        Self {
            rate: rate as f32,
            commands,
            acf: Arc::default(),
            ducking: Vec::new(),
            battle: Chain::default(),
            hits: Chain::default(),
            listener: Listener::default(),
            volumes: Volumes::default(),
            is_held: false,
            held: Vec::new(),
            sounds: Vec::new(),
            turns: HashMap::new(),
            random: 0x9e37_79b9_7f4a_7c15,
            limit: 1.0,
        }
    }

    /// Number of cues that play.
    pub fn playing(&self) -> usize {
        self.sounds.len() + self.held.len()
    }

    /// Fills `out` with samples, left and right in turn.
    pub fn render(&mut self, out: &mut [f32]) {
        self.sounds.append(&mut self.held);
        while let Ok(command) = self.commands.try_recv() {
            self.run(command);
        }
        // Set aside, sounds neither play nor move on. The ones that something
        // stops meanwhile still have to fade out.
        if self.is_held {
            let stands_still = |s: &mut Sound| {
                s.category != Some(category::MUSIC) && s.fade.is_none() && !s.is_menu
            };
            self.held = self.sounds.extract_if(.., stands_still).collect();
        }
        out.fill(0.0);
        for block in out.chunks_mut(2 * BLOCK) {
            self.block(block);
        }
    }

    fn run(&mut self, command: Command) {
        match command {
            Command::Setup(acf) => {
                self.ducking = vec![1.0; acf.ducking.len()];
                self.battle = Chain::new(&acf.battle, self.rate);
                self.hits = Chain::new(&acf.hits, self.rate);
                self.acf = acf;
            }
            Command::Play(r) => {
                let place = r.place.map(|at| self.place(at));
                self.start(Some(r.id), r.bank, r.cue, place, r.source, r.over);
                if let Some(s) = self.sounds.last_mut().filter(|s| s.id == Some(r.id))
                    && let Some(menu) = r.menu
                {
                    s.is_menu = true;
                    s.volume *= menu.volume;
                    s.category = s.category.or(menu.category);
                }
            }
            Command::Move(id, at) => {
                let place = self.place(at);
                if let Some(s) = self.sounds.iter_mut().find(|s| s.id == Some(id)) {
                    s.place = Some(place);
                }
            }
            Command::Stop(id, fade) => {
                for s in self.sounds.iter_mut().filter(|s| s.id == Some(id)) {
                    s.stop(fade, self.rate);
                }
            }
            Command::StopAll(fade) => {
                for s in &mut self.sounds {
                    s.stop(fade, self.rate);
                }
            }
            Command::Listen(listener) => self.listener = listener,
            Command::Volumes(volumes) => self.volumes = volumes,
            Command::Hold(held) => self.is_held = held,
        }
    }

    /// A place as it is heard now.
    fn place(&self, at: Vec3) -> Place {
        Place {
            at,
            heard_by: self.listener,
        }
    }

    fn start(
        &mut self,
        id: Option<u64>,
        bank: Arc<Bank>,
        number: u32,
        place: Option<Place>,
        source: u32,
        over: Arc<AtomicBool>,
    ) {
        let Some(cue) = bank.sheet.cue(number) else {
            over.store(true, Ordering::Relaxed);
            return;
        };
        let sequence = &cue.sequence;
        let count = sequence.tracks.len();
        let picked = match sequence.order {
            _ if count == 0 => 0..0,
            Order::Together => 0..count,
            order => {
                let all = sequence.weights.iter().map(|w| u32::from(*w)).sum::<u32>();
                let silence = u32::from(sequence.silence);
                if silence > 0 && self.random() % (all + silence) < silence {
                    over.store(true, Ordering::Relaxed);
                    return;
                }
                let key = (bank.sheet.name.clone(), number);
                let last = self.turns.get(&key).copied();
                let track = match order {
                    Order::InTurn => last.map_or(0, |l| (l + 1) % count),
                    _ => {
                        let but = last.filter(|_| order == Order::Shuffle && count > 1);
                        let random = self.random();
                        pick(&sequence.weights, count, but, random)
                    }
                };
                self.turns.insert(key, track);
                track..track + 1
            }
        };
        if let Some(limit) = sequence.params.limit.filter(|l| *l > 0) {
            // The oldest makes room.
            let same = |s: &&mut Sound| {
                s.fade.is_none() && s.cue == number && s.bank.sheet.name == bank.sheet.name
            };
            let count = self.sounds.iter_mut().filter(same).count();
            let too_many = (count + 1).saturating_sub(usize::from(limit));
            for s in self.sounds.iter_mut().filter(same).take(too_many) {
                s.stop(0.0, self.rate);
            }
        }
        let samples = |ms: u32| f64::from(ms) * f64::from(self.rate) / 1000.0;
        let params = &sequence.params;
        self.sounds.push(Sound {
            id,
            cue: number,
            place,
            is_menu: false,
            source,
            over,
            category: params.category,
            volume: bank.sheet.volume * params.volume,
            sends: params.sends,
            curves: sequence.curves.clone(),
            tracks: picked
                .map(|index| TrackRun {
                    index,
                    step: 0,
                    loop_start: 0,
                    wait: 0.0,
                })
                .collect(),
            actions: (sequence.actions.iter().enumerate())
                .map(|(i, a)| (i, samples(a.wait)))
                .collect(),
            voices: Vec::new(),
            fade: None,
            fading: 1.0,
            gains: None,
            bank,
        });
    }

    fn random(&mut self) -> u32 {
        // xorshift64
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 32) as u32
    }

    fn block(&mut self, out: &mut [f32]) {
        let len = out.len() / 2;
        self.act(len);
        self.duck(len);
        let (mut battle, mut hits) = ([0.0; 2 * BLOCK], [0.0; 2 * BLOCK]);
        for i in 0..self.sounds.len() {
            let target = self.gains(&self.sounds[i]);
            let sends = self.sounds[i].sends;
            let mut one = [0.0; 2 * BLOCK];
            let one = &mut one[..2 * len];
            self.sounds[i].render(one, target, self.rate);
            for (bus, send) in [
                (&mut *out, sends.main),
                (&mut battle[..], sends.battle),
                (&mut hits[..], sends.hits),
            ] {
                if send > 0.0 {
                    add(bus, one, send);
                }
            }
        }
        self.hits.run(&mut hits[..2 * len]);
        add(&mut battle, &hits[..2 * len], 1.0);
        self.battle.run(&mut battle[..2 * len]);
        add(out, &battle[..2 * len], 1.0);
        // After the buses, or their effects would undo part of it.
        out.iter_mut().for_each(|s| *s *= self.volumes.all);
        self.sounds.retain(|s| {
            let over = s.is_over();
            if over {
                s.over.store(true, Ordering::Relaxed);
            }
            !over
        });
        self.hold_down(out);
    }

    /// The cues that start and stop others.
    fn act(&mut self, len: usize) {
        let mut due = Vec::new();
        for s in self.sounds.iter_mut().filter(|s| s.fade.is_none()) {
            let Some(cue) = s.bank.sheet.cue(s.cue) else {
                continue;
            };
            s.actions.retain_mut(|(index, wait)| {
                if *wait >= len as f64 {
                    *wait -= len as f64;
                    return true;
                }
                due.push((cue.sequence.actions[*index].clone(), s.place, s.source));
                false
            });
        }
        for (action, place, source) in due {
            let playing = |s: &&mut Sound| {
                s.source == source && s.cue == action.cue && s.bank.sheet.name == action.sheet
            };
            if !action.plays {
                for s in self.sounds.iter_mut().filter(playing) {
                    let release = s.release();
                    s.stop(release, self.rate);
                }
                continue;
            }
            // A cue of another sheet only plays while something of that
            // sheet does. No sound of a battle needs more.
            let bank = self.sounds.iter().map(|s| &s.bank);
            let bank = bank.into_iter().find(|b| b.sheet.name == action.sheet);
            if let Some(bank) = bank.cloned() {
                self.start(None, bank, action.cue, place, source, Arc::default());
            }
        }
    }

    fn duck(&mut self, len: usize) {
        for (now, rule) in self.ducking.iter_mut().zip(&self.acf.ducking) {
            let Ducking { source, level, .. } = *rule;
            let active =
                (self.sounds.iter()).any(|s| s.fade.is_none() && s.category == Some(source));
            let (target, ms) = if active {
                (level, rule.down)
            } else {
                (1.0, rule.up)
            };
            let step = (1.0 - level) * len as f32 / (ms.max(1) as f32 * self.rate / 1000.0);
            *now += (target - *now).clamp(-step, step);
        }
    }

    /// How loud a sound is now, left and right.
    fn gains(&self, s: &Sound) -> [f32; 2] {
        let ducked: f32 = (self.ducking.iter().zip(&self.acf.ducking))
            .filter(|(_, rule)| s.category == Some(rule.target))
            .map(|(now, _)| now)
            .product();
        let chosen = match s.category {
            Some(category::MUSIC) => self.volumes.music,
            Some(c) if category::is_voice(c) => self.volumes.voices,
            _ => self.volumes.effects,
        };
        let volume = s.volume * ducked * chosen;
        let Some(place) = s.place else {
            return [volume; 2];
        };
        let to = place.at - place.heard_by.position;
        let far = (to.length() / RANGE).min(1.0);
        let faded: f32 = (s.curves.iter())
            .filter_map(|name| Some(self.acf.curve(name)?.at(far)))
            .product();
        let side = to.normalize_or_zero().dot(place.heard_by.right);
        let angle = (side.clamp(-1.0, 1.0) + 1.0) * FRAC_PI_4;
        let volume = volume * faded;
        [volume * angle.cos(), volume * angle.sin()]
    }

    /// Turns everything down while it would be too loud for the device.
    fn hold_down(&mut self, out: &mut [f32]) {
        const RECOVERY: f32 = 0.3;
        let peak = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        let from = self.limit;
        let back = (out.len() / 2) as f32 / (RECOVERY * self.rate);
        let to = (from + back).min(1.0).min(1.0 / peak.max(1.0));
        self.limit = to;
        let len = (out.len() / 2) as f32;
        for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let gain = from + (to - from) * (i + 1) as f32 / len;
            for s in frame {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
        }
    }
}

fn add(bus: &mut [f32], from: &[f32], share: f32) {
    for (to, from) in bus.iter_mut().zip(from) {
        *to += from * share;
    }
}

/// A track at random, by weight, but not `but`.
fn pick(weights: &[u16], count: usize, but: Option<usize>, random: u32) -> usize {
    let weight = |i: usize| match weights.get(i) {
        _ if Some(i) == but => 0,
        Some(w) => u64::from(*w),
        None => 1,
    };
    let total: u64 = (0..count).map(weight).sum();
    let mut left = u64::from(random) % total.max(1);
    for i in 0..count {
        match left.checked_sub(weight(i)) {
            Some(rest) => left = rest,
            None => return i,
        }
    }
    0
}

impl Sound {
    fn stop(&mut self, fade: f32, rate: f32) {
        let step = 1000.0 / (fade.max(NO_CLICK) * rate);
        // A shorter fade can still cut a longer one short.
        self.fade = Some(self.fade.map_or(step, |f| f.max(step)));
    }

    /// Milliseconds it fades out when another cue stops it.
    fn release(&self) -> f32 {
        let Some(cue) = self.bank.sheet.cue(self.cue) else {
            return 0.0;
        };
        let tracks = self.tracks.iter().filter_map(|t| {
            let track = cue.sequence.tracks.get(t.index)?;
            Some((track, track.steps.iter()))
        });
        let mut longest = cue.sequence.params.release;
        for (track, steps) in tracks {
            longest = longest.max(track.params.release);
            for step in steps {
                if let TrackStep::Play(synth) = step
                    && let Some(synth) = self.bank.sheet.synths.get(*synth)
                {
                    longest = longest.max(synth.params.release);
                }
            }
        }
        longest.unwrap_or(0) as f32
    }

    fn is_over(&self) -> bool {
        (self.tracks.is_empty() && self.voices.is_empty() && self.actions.is_empty())
            || self.fading <= 0.0
    }

    fn render(&mut self, out: &mut [f32], target: [f32; 2], rate: f32) {
        let len = out.len() / 2;
        self.advance_tracks(len, rate);
        let from = self.gains.unwrap_or(target);
        let slope: [f32; 2] = std::array::from_fn(|c| (target[c] - from[c]) / len as f32);
        self.gains = Some(target);
        let (fading, fade) = (self.fading, self.fade.unwrap_or(0.0));
        let gain = |i: usize, c: usize| {
            (from[c] + slope[c] * i as f32) * (fading - fade * i as f32).max(0.0)
        };
        self.voices.retain_mut(|voice| {
            for (i, frame) in out
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .enumerate()
                .skip(voice.delay)
            {
                let Some(sample) = voice.next_sample() else {
                    return false;
                };
                for c in 0..2 {
                    frame[c] += sample[c] * gain(i, c);
                }
            }
            voice.delay = voice.delay.saturating_sub(len);
            true
        });
        self.fading -= fade * len as f32;
    }

    fn advance_tracks(&mut self, len: usize, rate: f32) {
        if self.fade.is_some() {
            self.tracks.clear();
            return;
        }
        let Some(cue) = self.bank.sheet.cue(self.cue) else {
            return;
        };
        let (bank, voices) = (&self.bank, &mut self.voices);
        self.tracks.retain_mut(|run| {
            let Some(track) = cue.sequence.tracks.get(run.index) else {
                return false;
            };
            // A loop without a wait would never end.
            let mut steps_left = 64;
            while run.wait < len as f64 {
                let Some(step) = track.steps.get(run.step).filter(|_| steps_left > 0) else {
                    return false;
                };
                steps_left -= 1;
                run.step += 1;
                match *step {
                    TrackStep::Play(synth) => {
                        let sequence = &cue.sequence.params;
                        voices.extend(Voice::start(bank, sequence, track, synth, run.wait, rate));
                    }
                    TrackStep::Wait(ms) => run.wait += f64::from(ms) * f64::from(rate) / 1000.0,
                    TrackStep::LoopStart => run.loop_start = run.step,
                    TrackStep::LoopEnd => run.step = run.loop_start,
                }
            }
            run.wait -= len as f64;
            true
        });
    }
}

impl Voice {
    fn start(
        bank: &Bank,
        sequence: &Params,
        track: &Track,
        synth: usize,
        delay: f64,
        rate: f32,
    ) -> Option<Self> {
        let synth = bank.sheet.synths.get(synth)?;
        let index = synth.wave?;
        let hca = bank.wave(index)?;
        let Wave { looped, .. } = bank.sheet.waves[index];
        let end = hca.len;
        let attack = [sequence, &track.params, &synth.params];
        let attack = attack.iter().filter_map(|p| p.attack).max().unwrap_or(0);
        let mut voice = Self {
            pace: f64::from(hca.rate) / f64::from(rate),
            reader: Reader::new(hca.clone()),
            looped: looped
                .map(|(start, stop)| (start as usize, (stop as usize).min(end)))
                .filter(|(start, stop)| start < stop),
            volume: track.params.volume * synth.params.volume,
            delay: delay as usize,
            next: 0,
            around: [[0.0; 2]; 4],
            part: 0.0,
            attack: match attack {
                0 => (1.0, 0.0),
                ms => (0.0, 1000.0 / (ms as f32 * rate)),
            },
        };
        for _ in 0..3 {
            voice.shift();
        }
        Some(voice)
    }

    fn shift(&mut self) {
        if let Some((start, end)) = self.looped
            && self.next >= end
        {
            self.next = start;
        }
        self.around.rotate_left(1);
        self.around[3] = self.reader.sample(self.next);
        self.next += 1;
    }

    fn next_sample(&mut self) -> Option<[f32; 2]> {
        // The last two samples read are still ahead.
        if self.looped.is_none() && self.next >= self.reader.hca().len + 3 {
            return None;
        }
        let t = self.part as f32;
        let [a, b, c, d] = self.around;
        let sample = std::array::from_fn(|i| {
            // Catmull-Rom.
            let (a, b, c, d) = (a[i], b[i], c[i], d[i]);
            let cubic = 3.0 * (b - c) + d - a;
            let square = 2.0 * a - 5.0 * b + 4.0 * c - d;
            b + 0.5 * t * (c - a + t * (square + t * cubic))
        });
        self.part += self.pace;
        while self.part >= 1.0 {
            self.part -= 1.0;
            self.shift();
        }
        let (now, step) = self.attack;
        self.attack.0 = (now + step).min(1.0);
        Some(sample.map(|s: f32| s * self.volume * now))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use toki_formats::acb::{Action, Cue, CueSheet, Sequence, Synth};
    use toki_formats::acf::{Compressor, Curve};

    use super::*;
    use crate::hca::{Hca, tone};

    const RATE: u32 = 48_000;
    /// One second of samples, left and right.
    const SECOND: usize = 2 * RATE as usize;

    pub fn cue(id: u32, steps: Vec<TrackStep>) -> Cue {
        Cue {
            id,
            name: String::new(),
            sequence: Sequence {
                params: Params::default(),
                order: Order::Together,
                tracks: vec![Track {
                    params: Params::default(),
                    steps,
                }],
                weights: Vec::new(),
                silence: 0,
                curves: Vec::new(),
                actions: Vec::new(),
            },
        }
    }

    /// A bank with a tone of about a second, which every cue can play.
    pub fn bank(name: &str, cues: Vec<Cue>) -> Arc<Bank> {
        let sheet = CueSheet {
            name: name.to_owned(),
            volume: 1.0,
            cues,
            synths: vec![Synth {
                params: Params::default(),
                wave: Some(0),
            }],
            waves: vec![Wave {
                streamed: false,
                id: 0,
                looped: None,
            }],
            memory: Vec::new(),
        };
        let hca = Hca::parse(&tone(RATE, 48)).unwrap();
        Arc::new(Bank::from_parts(sheet, vec![Some(hca)]))
    }

    fn play() -> Vec<TrackStep> {
        vec![TrackStep::Play(0)]
    }

    fn render(mixer: &mut Mixer, samples: usize) -> Vec<f32> {
        let mut out = vec![0.0; samples];
        mixer.render(&mut out);
        out
    }

    /// How loud each side is.
    fn loudness(out: &[f32]) -> [f32; 2] {
        let side = |c: usize| {
            let squares = out.iter().skip(c).step_by(2).map(|s| s * s);
            (squares.sum::<f32>() / (out.len() / 2) as f32).sqrt()
        };
        [side(0), side(1)]
    }

    #[test]
    fn a_sound_plays_to_its_end() {
        let (player, mut mixer) = mixer(RATE);
        let bank = bank("A", vec![cue(3, play())]);
        let handle = player.play(&bank, 3, None, 0);
        assert!(player.play(&bank, 4, None, 0).is_over(), "no such cue");
        let out = render(&mut mixer, SECOND);
        assert!(loudness(&out)[0] > 0.01);
        assert!(!handle.is_over());
        render(&mut mixer, SECOND / 2);
        assert!(handle.is_over());
        assert_eq!(loudness(&render(&mut mixer, 256)), [0.0; 2]);
    }

    #[test]
    fn plays_at_the_rate_of_the_device() {
        let (player, mut mixer) = mixer(RATE / 2);
        let bank = bank("A", vec![cue(0, play())]);
        let handle = player.play(&bank, 0, None, 0);
        // A second has half as many samples there.
        render(&mut mixer, SECOND / 2);
        assert!(!handle.is_over());
        render(&mut mixer, SECOND / 16);
        assert!(handle.is_over());
    }

    #[test]
    fn a_stop_fades_out() {
        let (player, mut mixer) = mixer(RATE);
        let bank = bank("A", vec![cue(0, play())]);
        let handle = player.play(&bank, 0, None, 0);
        let before = loudness(&render(&mut mixer, SECOND / 10))[0];
        handle.stop(100.0);
        let fading = loudness(&render(&mut mixer, SECOND / 20))[0];
        assert!(fading < before && fading > 0.3 * before);
        assert!(!handle.is_over());
        render(&mut mixer, SECOND / 10);
        assert!(handle.is_over());
    }

    #[test]
    fn a_track_waits_and_loops() {
        let (player, mut mixer) = mixer(RATE);
        let steps = vec![
            TrackStep::Wait(100),
            TrackStep::LoopStart,
            TrackStep::Play(0),
            TrackStep::Wait(2000),
            TrackStep::LoopEnd,
        ];
        let bank = bank("A", vec![cue(0, steps)]);
        let handle = player.play(&bank, 0, None, 0);
        let heard = |mixer: &mut Mixer, ms| loudness(&render(mixer, SECOND / 1000 * ms))[0] > 0.001;
        assert!(!heard(&mut mixer, 90));
        assert!(heard(&mut mixer, 500));
        render(&mut mixer, SECOND / 10 * 7);
        assert!(!heard(&mut mixer, 700));
        assert!(heard(&mut mixer, 500));
        assert!(!handle.is_over());
    }

    #[test]
    fn the_oldest_makes_room() {
        let (player, mut mixer) = mixer(RATE);
        let mut limited = cue(0, play());
        limited.sequence.params.limit = Some(1);
        let bank = bank("A", vec![limited]);
        let first = player.play(&bank, 0, None, 0);
        let second = player.play(&bank, 0, None, 1);
        render(&mut mixer, SECOND / 10);
        assert!(first.is_over() && !second.is_over());
    }

    #[test]
    fn a_cue_stops_another_of_the_same_source() {
        let (player, mut mixer) = mixer(RATE);
        let mut stop = cue(1, Vec::new());
        stop.sequence.tracks.clear();
        stop.sequence.actions.push(Action {
            sheet: "A".to_owned(),
            cue: 0,
            plays: false,
            wait: 50,
        });
        let bank = bank("A", vec![cue(0, play()), stop]);
        let mine = player.play(&bank, 0, None, 1);
        let theirs = player.play(&bank, 0, None, 2);
        let stop = player.play(&bank, 1, None, 1);
        render(&mut mixer, SECOND / 25);
        assert!(!mine.is_over() && !stop.is_over());
        render(&mut mixer, SECOND / 20);
        assert!(mine.is_over() && stop.is_over());
        assert!(!theirs.is_over());
    }

    #[test]
    fn the_place_sets_side_and_volume() {
        let (player, mut mixer) = mixer(RATE);
        let mut acf = Acf::default();
        acf.set_curve("far", Curve::new(vec![(0.0, 1.0), (0.5, 0.0)]));
        player.setup(Arc::new(acf));
        let mut placed = cue(0, play());
        placed.sequence.curves.push("far".to_owned());
        let bank = bank("A", vec![placed]);
        player.listen(Listener {
            position: Vec3::new(0.0, 0.0, -10.0),
            right: Vec3::X,
        });
        let handle = player.play(&bank, 0, Some(Vec3::new(10.0, 0.0, -10.0)), 0);
        let [left, right] = loudness(&render(&mut mixer, SECOND / 10));
        assert!(right > 100.0 * left, "{left} {right}");
        handle.move_to(Vec3::new(0.0, 0.0, 0.0));
        render(&mut mixer, 256);
        let [left, right] = loudness(&render(&mut mixer, SECOND / 10));
        assert!((left - right).abs() < 0.01 * right);
        handle.move_to(Vec3::new(0.0, 0.0, 50.0));
        render(&mut mixer, 256);
        assert_eq!(loudness(&render(&mut mixer, SECOND / 10)), [0.0; 2]);
    }

    #[test]
    fn a_sound_stays_as_it_was_heard_until_it_moves() {
        let (player, mut mixer) = mixer(RATE);
        let bank = bank("A", vec![cue(0, play())]);
        let listen = |x| {
            player.listen(Listener {
                position: Vec3::new(x, 0.0, 0.0),
                right: Vec3::X,
            });
        };
        listen(0.0);
        let handle = player.play(&bank, 0, Some(Vec3::X), 0);
        // The camera passes it.
        listen(10.0);
        let [left, right] = loudness(&render(&mut mixer, SECOND / 10));
        assert!(right > 100.0 * left, "{left} {right}");
        handle.move_to(Vec3::X);
        render(&mut mixer, 256);
        let [left, right] = loudness(&render(&mut mixer, SECOND / 10));
        assert!(left > 100.0 * right, "{left} {right}");
    }

    #[test]
    fn a_pause_holds_all_but_the_music() {
        let (player, mut mixer) = mixer(RATE);
        let mut music = cue(0, play());
        music.sequence.params.category = Some(category::MUSIC);
        let bank = bank("A", vec![music, cue(1, play())]);
        let silent = |out: &[f32]| out.iter().all(|s| *s == 0.0);

        let hit = player.play(&bank, 1, None, 0);
        assert!(!silent(&render(&mut mixer, SECOND / 2)));
        player.hold(true);
        // Longer than the rest of the sound.
        assert!(silent(&render(&mut mixer, SECOND)));
        assert!(!hit.is_over());
        player.play(&bank, 0, None, 0);
        assert!(!silent(&render(&mut mixer, SECOND / 2)));
        render(&mut mixer, 2 * SECOND);
        assert_eq!(mixer.playing(), 1);
        // A menu can be heard too.
        let press = player.play_in_menu(
            &bank,
            1,
            MenuCue {
                volume: 0.5,
                category: None,
            },
        );
        assert!(!silent(&render(&mut mixer, SECOND / 2)));
        render(&mut mixer, SECOND);
        assert!(press.is_over() && !hit.is_over());

        player.hold(false);
        assert!(!silent(&render(&mut mixer, SECOND / 4)));
        render(&mut mixer, SECOND);
        assert!(hit.is_over());

        // One that is stopped meanwhile does not come back.
        let hit = player.play(&bank, 1, None, 0);
        render(&mut mixer, SECOND / 4);
        player.hold(true);
        render(&mut mixer, SECOND / 4);
        hit.stop(10.0);
        render(&mut mixer, SECOND / 4);
        assert!(hit.is_over());
    }

    #[test]
    fn a_voice_turns_the_music_down() {
        let (player, mut mixer) = mixer(RATE);
        let mut acf = Acf::default();
        acf.ducking.push(Ducking {
            source: 5,
            target: 0,
            level: 0.5,
            down: 10,
            up: 10,
        });
        player.setup(Arc::new(acf));
        let (mut music, mut voice) = (cue(0, play()), cue(1, Vec::new()));
        music.sequence.params.category = Some(0);
        voice.sequence.params.category = Some(5);
        voice.sequence.tracks[0].steps = vec![TrackStep::Wait(200)];
        let bank = bank("A", vec![music, voice]);
        player.play(&bank, 0, None, 0);
        let alone = loudness(&render(&mut mixer, SECOND / 10))[0];
        player.play(&bank, 1, None, 0);
        render(&mut mixer, SECOND / 50);
        let under = loudness(&render(&mut mixer, SECOND / 10))[0];
        assert!((under / alone - 0.5).abs() < 0.02, "{under} {alone}");
        render(&mut mixer, SECOND / 5);
        let after = loudness(&render(&mut mixer, SECOND / 10))[0];
        assert!((after / alone - 1.0).abs() < 0.02);
    }

    #[test]
    fn many_sounds_stay_within_range() {
        let (player, mut mixer) = mixer(RATE);
        let bank = bank("A", vec![cue(0, play())]);
        for _ in 0..60 {
            player.play(&bank, 0, None, 0);
        }
        let out = render(&mut mixer, SECOND / 2);
        let peak = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!((0.5..=1.0).contains(&peak), "{peak}");
    }

    #[test]
    fn picks_by_weight() {
        let mut count = [0; 3];
        for i in 0..400 {
            count[pick(&[1, 0, 3], 3, None, i)] += 1;
        }
        assert_eq!(count, [100, 0, 300]);
        for i in 0..50 {
            assert_ne!(pick(&[1, 1], 2, Some(1), i), 1);
        }
    }

    #[test]
    fn a_cue_can_stay_silent() {
        let (player, mut mixer) = mixer(RATE);
        let mut hurt = cue(0, play());
        hurt.sequence.order = Order::Shuffle;
        hurt.sequence.weights = vec![35];
        hurt.sequence.silence = 65;
        let bank = bank("A", vec![hurt]);
        for _ in 0..1000 {
            player.play(&bank, 0, None, 0);
        }
        render(&mut mixer, 2);
        let heard = mixer.playing();
        assert!((290..410).contains(&heard), "{heard}");
    }

    #[test]
    fn battle_sounds_go_through_their_bus() {
        let (player, mut mixer) = mixer(RATE);
        let mut acf = Acf::default();
        acf.battle.push(Compressor {
            threshold: 1.0,
            ratio: 2.0,
            attack: 10.0,
            release: 10.0,
            gain: 3.0,
            by_peak: false,
        });
        player.setup(Arc::new(acf));
        let mut other = cue(1, play());
        other.sequence.params.sends = Sends {
            main: 0.0,
            battle: 0.5,
            hits: 0.5,
        };
        let bank = bank("A", vec![cue(0, play()), other]);
        let handle = player.play(&bank, 0, None, 0);
        let plain = loudness(&render(&mut mixer, SECOND / 10))[0];
        handle.stop(0.0);
        render(&mut mixer, SECOND / 10);
        player.play(&bank, 1, None, 0);
        let bus = loudness(&render(&mut mixer, SECOND / 10))[0];
        assert!((bus / plain - 3.0).abs() < 0.1, "{plain} {bus}");
    }
}
