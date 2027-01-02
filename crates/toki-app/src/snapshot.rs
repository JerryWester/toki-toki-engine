//! `toki-battle-snap`: plays a button script (see [`script`]) with the real stage, fighters and
//! effects, and saves pictures of some of its ticks. No window opens, so it also works with
//! software Vulkan (lavapipe).
//!
//! Every tick is drawn as the game window draws it, because the effects move on with the frames.
//!
//! With a name that ends in `.wav` it saves what the battle sounds like instead, faster than it
//! would play.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::Vec3;
use toki_formats::avatar::Race;
use toki_formats::excac::Character;
use toki_formats::png;
use toki_formats::skill::{AWOKEN_SLOT, OtherSkills, SLOT_COUNT};
use toki_formats::stage_list::DEFAULT_STAGE;
use toki_net::{ListedRoom, Member, PartyState, RoomList, RoomSettings, Sought, Status};
use toki_render::Renderer;
use toki_render::display::Display;
use toki_render::graphics;
use toki_render::menu::{Hint, Page};
use toki_render::select::SelectView;
use toki_render::training_hud::TrainingDisplay;
use toki_sim::quest::Presence;
use toki_sim::{
    BattleCamera, BattleWorld, CameraOptions, CameraStick, CameraSystem, Ending,
    FIGHTER_HALF_HEIGHT, FlickAssist, HEALTH_SHOWN, MobStateId, PadLayout, TrainingSettings,
    interpolate, script,
};
use winit::keyboard::KeyCode;

use crate::catalog::Catalog;
use crate::characters::Characters;
use crate::creator::Creator;
use crate::demonstration::{self, DemonstrationLoader, Wish};
use crate::modes::{Choice, ModeMenu};
use crate::options::Settings;
use crate::pause::{Offer, PauseMenu, Press};
use crate::preview::PreviewLoader;
use crate::quest::{ChosenQuest, QuestFiles, QuestOptions};
use crate::quick_match;
use crate::rooms::{self, Conditions, RoomState};
use crate::saved_settings::SavedSettings;
use crate::select::{self, Fighter, Roster, SelectMenu};
use crate::watching::Watching;
use crate::{begin_match, set_up_battle, slow_motion_from, stage_loader, upload_bundle};

type Error = Box<dyn std::error::Error>;

const SEARCHING: &str = "Searching for an opponent.";

/// Frames after which nothing in the menu moves any more.
const SETTLED: u32 = 60;

const USAGE: &str = "usage: toki-battle-snap <data.cpk> <out.png> --script SCRIPT --ticks N[,N...]
    [--stage CODE] [--size WxH] [--training DISPLAYS] [--distance M] [--height M] [--eye X,Y,Z --look X,Y,Z] [--follow yes] [--physics no] [--graphics NAME=VALUE,...] [--menu PRESSES[,...]]
       toki-battle-snap <data.cpk> <out.wav> --script SCRIPT --ticks LAST [...]
Several ticks save out_N.png each; the sound goes up to the last. --distance puts the target that far ahead,
--training all, count, input or hidden plays in training mode with those displays.
+frames behind it, as in all+frames, shows the frame data too.
--height lifts the first fighter into the air above it. --eye and --look
place the camera from the first fighter's feet: right, up and towards the target; without them the
battle camera films. --follow yes has them go with the fighter. --physics no has hair and cloth hang still.
--graphics sets options of the graphics page by the names in settings.cfg, as in shadow_quality=high,anti_aliasing=smaa. --menu shows the pause menu after these presses: u, d, l and r for the directions,
a, b, x and y for the buttons, - for none. Several save out_menu_N.png each. With +N at the end, N frames
after the last press, while the menu still moves.
       toki-battle-snap <data.cpk> <out.png> --select PRESSES[,...] [--size WxH]
       toki-battle-snap <data.cpk> <out.png> --modes PRESSES[,...] [--size WxH]
       toki-battle-snap <data.cpk> <out.png> --rooms PAGE[,...] [--size WxH]
       toki-battle-snap <data.cpk> <out.png> --creator PRESSES[,...] [--size WxH]
shows the character and stage select instead, after these presses: as above, q and e for LB and RB, and m for the music.
--teams N,N[,N...] says how many fighters each team has, the player's first: there, and in a battle.
--quick in place of --select chooses only one character, and then shows the search for an opponent.
--rooms list,none,host,guest,quests,quest shows the pages of the online rooms with made-up players.
--modes shows the mode select and the options behind it, with presses as in --menu.
--creator shows the menu for created characters, those of the folder in TOKI_CHARACTERS, with presses as in
--menu, and q and e for LB and RB. TEXT in brackets is typed. With --ticks, there is a picture for each of these ticks
after a skill was selected, out_N_TICK.png.
       toki-battle-snap <data.cpk> <out.csv> --skills RACE
tries how each skill of a race (HUM, HUF, SYM, ...) is demonstrated in that menu, without pictures.
--fighters CODE:COSTUME,CODE:COSTUME picks who fights, CODE:COSTUME:PRESET another of its skill sets, and
FILE.excac:PRESET a created character. Without --teams, the first half fights the second. --supers N,N gives the first one these
supers, by the numbers in their file names, --ultimates N,N these ultimates and --awoken N this awoken skill.
--super-soul N gives it this Super Soul instead of its own. --match HEALTH gives the battle its beginning and end,
and the opponents that share of their health (in a quest: all enemies). The ticks then also count while time stands still after a KO.
--health SHARE has all fighters start with that share of their health.
--cpu N does so too, and has the computer play the last N fighters as in an offline battle. --ko N begins with the
fighter of that number knocked out, counted from 1.
--viewer N shows the screen of the fighter of that number, counted from 1.
--from N draws nothing before that tick, so that late pictures come soon, without the effects of before.
--quest TMQ_0101 plays this quest with the fighters as its players, of which --cpu N are the computer's. TMQ_0101+sync+on raises the enemies to the players' level, and leaves out all that interrupts.";

struct Options {
    cpk: String,
    out: String,
    script: Vec<script::Step>,
    ticks: Vec<u64>,
    from: u64,
    stage: String,
    fighters: Vec<Fighter>,
    /// The fighters are the players of this quest.
    quest: Option<ChosenQuest>,
    supers: String,
    ultimates: String,
    awoken: String,
    super_soul: Option<u16>,
    size: (u32, u32),
    distance: Option<f32>,
    height: Option<f32>,
    /// The battle is in training mode, with these displays.
    training: Option<TrainingDisplay>,
    frame_data: bool,
    /// A match, with this share of the target's health left.
    health: Option<f32>,
    /// The share of their health that all fighters start with.
    start_health: Option<f32>,
    /// A match with so many computer players.
    cpus: usize,
    /// Whose screen it is.
    viewer: usize,
    /// Who is knocked out from the start.
    out_first: Option<usize>,
    /// How many fighters are in each team, in battles and select screens.
    teams: Vec<usize>,
    view: Option<(Vec3, Vec3)>,
    /// The view goes with the first fighter.
    follow: bool,
    /// Hair and cloth swing.
    physics: bool,
    /// The options of the graphics page.
    graphics: SavedSettings,
    /// One picture for each of these.
    menus: Vec<(Vec<Press>, u32)>,
    modes: Vec<(Vec<Press>, u32)>,
    /// Pages of the online rooms ([`rooms_page`]).
    rooms: Vec<String>,
    /// The same for the menu for created characters, as they were typed.
    creators: Vec<String>,
    /// Tries the skills of all created characters of this race.
    race: Option<Race>,
    /// The select screens of a quick match.
    is_quick: bool,
    /// The same for the character and stage select.
    selects: Vec<(Vec<select::Press>, u32)>,
}

fn vec3(text: &str) -> Result<Vec3, Error> {
    let v: Vec<f32> = text.split(',').map(str::parse).collect::<Result<_, _>>()?;
    let v: [f32; 3] = v.try_into().map_err(|_| "expected X,Y,Z")?;
    Ok(v.into())
}

/// Presses in the menu, and frames after the last one.
fn presses<T>(text: &str, press: fn(char) -> Option<T>) -> Result<(Vec<T>, u32), Error> {
    let (text, frames) = match text.split_once('+') {
        Some((text, frames)) => (text, frames.parse()?),
        None => (text, SETTLED),
    };
    let press = |letter| press(letter).ok_or(format!("{letter} is not a press").into());
    let presses = text.chars().filter(|c| *c != '-').map(press);
    Ok((presses.collect::<Result<_, Error>>()?, frames))
}

fn menu_press(letter: char) -> Option<Press> {
    Some(match letter {
        'u' => Press::Up,
        'd' => Press::Down,
        'l' => Press::Left,
        'r' => Press::Right,
        'a' => Press::Confirm,
        'b' => Press::Back,
        'x' => Press::Default,
        'y' => Press::Clear,
        _ => return None,
    })
}

fn select_press(letter: char) -> Option<select::Press> {
    Some(match letter {
        'u' => select::Press::Up,
        'd' => select::Press::Down,
        'l' => select::Press::Left,
        'r' => select::Press::Right,
        'a' => select::Press::Confirm,
        'b' => select::Press::Back,
        'x' => select::Press::Skill,
        'y' => select::Press::Random,
        'q' => select::Press::Costume(-1),
        'e' => select::Press::Costume(1),
        'm' => select::Press::Music,
        _ => return None,
    })
}

fn fighter(text: &str) -> Result<Fighter, Error> {
    // A path may have a colon of its own.
    if let Some(end) = text.find(".excac") {
        let (path, preset) = text.split_at(end + ".excac".len());
        let preset = preset.strip_prefix(':').map_or(Ok(0), str::parse)?;
        let character = Character::parse(&std::fs::read(path)?)?;
        return Ok(Fighter::created(Arc::new(character), preset));
    }
    let mut parts = text.split(':');
    let code = parts.next().unwrap_or_default();
    let mut number = || parts.next().map_or(Ok(0), str::parse);
    let mut fighter = Fighter::new(code, number()?);
    fighter.preset = number()?;
    Ok(fighter)
}

/// What the menus need: the renderer with their art, and what can be chosen.
struct Menus {
    renderer: Renderer,
    roster: Arc<Roster>,
    catalog: Option<Arc<Catalog>>,
    previews: PreviewLoader,
}

fn open_menus(o: &Options) -> Result<Menus, Error> {
    let bundle = stage_loader::load_select_from_cpk(o.cpk.as_ref())?;
    let (width, height) = o.size;
    let mut renderer = pollster::block_on(Renderer::offscreen(width, height))?;
    if let Some(font) = bundle.hud_font {
        renderer.set_hud_font(font);
    }
    if let Some(art) = &bundle.menu_art {
        renderer.set_menu_art(art);
    }
    if o.creators.is_empty() {
        renderer.set_select_art(bundle.art);
    }
    if let Some(shaders) = bundle.shaders {
        renderer.set_game_shaders(shaders, bundle.saved_shaders);
        let start = std::time::Instant::now();
        renderer.warm_up_characters(&mut || None);
        log::info!("Character shaders ready after {:.1?}", start.elapsed());
    }
    renderer.set_preview_lighting(bundle.lighting);
    Ok(Menus {
        renderer,
        roster: Arc::new(bundle.roster),
        catalog: bundle.catalog,
        previews: PreviewLoader::open(o.cpk.as_ref())?,
    })
}

fn save_picture(o: &Options, i: usize, picture: &[u8]) -> Result<(), Error> {
    let stem = o.out.strip_suffix(".png").unwrap_or(&o.out);
    let path = format!("{stem}_{i}.png");
    std::fs::write(&path, png::encode(o.size.0, o.size.1, picture))?;
    log::info!("wrote {path}");
    Ok(())
}

/// Saves pictures of the menu for created characters.
fn picture_creators(o: &Options) -> Result<(), Error> {
    let Menus {
        mut renderer,
        catalog,
        mut previews,
        ..
    } = open_menus(o)?;
    let catalog = catalog.ok_or("no created characters")?;
    let (world, camera) = (BattleWorld::new_training_arena(), BattleCamera::default());
    let mut demonstrations: Option<DemonstrationLoader> = None;
    let mut display: Option<Display> = None;
    let mut seconds = 0.0;
    let mut run = |renderer: &mut Renderer, page: Option<Page>, frames: u32| {
        for _ in 0..=frames {
            renderer.set_menu(page.clone(), seconds);
            seconds += 1.0 / 60.0;
        }
    };
    for (i, presses) in o.creators.iter().enumerate() {
        let mut creator = Creator::new(catalog.clone(), Characters::of_player());
        renderer.set_preview(None);
        run(&mut renderer, None, SETTLED);
        let mut is_typed = false;
        for letter in presses.chars() {
            run(&mut renderer, Some(creator.view()), SETTLED);
            match letter {
                '[' | ']' => is_typed = letter == '[',
                _ if is_typed => {
                    creator.press_key(KeyCode::F24, false, Some(&letter.to_string()));
                }
                '-' => {}
                'q' => creator.press_key(KeyCode::KeyQ, false, None),
                'e' => creator.press_key(KeyCode::KeyE, false, None),
                _ => {
                    let press = menu_press(letter);
                    creator.press(press.ok_or(format!("{letter} is not a press"))?);
                }
            }
        }
        // The panel hides the character, and software Vulkan needs the memory.
        let has_panel = !o.ticks.is_empty() && creator.demonstrated().is_some();
        if let Some(fighter) = creator.fighter().filter(|_| !has_panel) {
            let preview = previews.load(fighter.clone())?;
            renderer.set_preview(Some((&preview.asset, preview.beside_creator())));
        }
        renderer.look_at_face(creator.is_on_face());
        // The camera takes some frames to get there.
        for _ in 0..12 {
            run(&mut renderer, Some(creator.view()), 6);
            renderer.render_picture(&world, &camera, 0)?;
        }
        if let Some(wish) = creator.demonstrated().filter(|_| !o.ticks.is_empty()) {
            let demonstrations = match &mut demonstrations {
                Some(loader) => loader,
                None => demonstrations.insert(DemonstrationLoader::open(o.cpk.as_ref())?),
            };
            let start = std::time::Instant::now();
            let loaded = demonstrations.load(wish)?;
            let read = start.elapsed();
            let display = display.get_or_insert_with(|| Display::new(&renderer));
            let mut play = display.with(&mut renderer, |renderer| loaded.upload(renderer));
            log::info!(
                "skill read in {read:.1?}, ready after {:.1?}",
                start.elapsed()
            );
            let last = o.ticks.iter().max().copied().unwrap_or_default();
            for tick in 0..=last {
                let is_wanted = o.ticks.contains(&tick);
                if is_wanted || tick % 4 == 0 {
                    display.draw(&mut renderer, &play.world, play.camera());
                }
                if is_wanted {
                    run(&mut renderer, Some(creator.view()), 1);
                    let picture = renderer.render_picture(&world, &camera, 0)?;
                    let stem = o.out.strip_suffix(".png").unwrap_or(&o.out);
                    let path = format!("{stem}_{i}_{tick}.png");
                    std::fs::write(&path, png::encode(o.size.0, o.size.1, &picture))?;
                    log::info!("wrote {path}");
                }
                play.tick();
                display.with(&mut renderer, |renderer| {
                    renderer.note_vfx_tick(&play.world)
                });
            }
            renderer.show_display(None);
            continue;
        }
        let picture = renderer.render_picture(&world, &camera, 0)?;
        save_picture(o, i, &picture)?;
    }
    Ok(())
}

/// Says for each skill of a race what its demonstration shows.
fn try_skills(o: &Options, race: Race) -> Result<(), Error> {
    const THREADS: usize = 3;
    /// Ticks that a skill can take.
    const LONGEST: u32 = 900;
    let catalog = stage_loader::load_select_from_cpk(o.cpk.as_ref())?.catalog;
    let catalog = catalog.ok_or("no created characters")?;
    let user = Fighter::created(Arc::new(catalog.fresh("Test", race)), 0);
    let user = demonstration::with_skills(&user, [-1; SLOT_COUNT]);
    let slots = [0, 4, 6, AWOKEN_SLOT].into_iter();
    let skills: Vec<_> = slots
        .flat_map(|slot| {
            catalog
                .skills(race, slot)
                .into_iter()
                .map(move |s| (slot, s))
        })
        .collect();
    let next = AtomicUsize::new(0);
    let work = || -> Result<Vec<(usize, String)>, String> {
        let mut loader = DemonstrationLoader::open(o.cpk.as_ref())?;
        let mut lines = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some((slot, skill)) = skills.get(index) else {
                return Ok(lines);
            };
            let wish = Wish {
                user: user.clone(),
                slot: *slot,
                skill: skill.id as i16,
            };
            let start = std::time::Instant::now();
            let found = match loader.load(wish) {
                Ok(loaded) => {
                    let read = start.elapsed().as_millis();
                    let way = loaded.play.way;
                    format!("{},{read},{way}", try_skill(loaded.play, LONGEST))
                }
                Err(e) => format!("failed: {e}"),
            };
            lines.push((
                index,
                format!("{slot},{},{:?},{found}\n", skill.id, skill.name),
            ));
        }
    };
    let lines = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS).map(|_| scope.spawn(work)).collect();
        let lines = threads.into_iter().map(|t| t.join().expect("no panic"));
        lines.collect::<Result<Vec<_>, _>>()
    })?;
    let mut lines = lines.concat();
    lines.sort_unstable();
    let head = "slot,id,name,start,hits,damage,first_hit,last_hit,end,form,widest,read_ms,way\n";
    let lines: String = lines.into_iter().map(|(_, line)| line).collect();
    std::fs::write(&o.out, format!("{head}{lines}"))?;
    Ok(())
}

/// The ticks of the first action of the skill, of the hits, and of the end,
/// with how far the camera went.
fn try_skill(mut play: demonstration::Play, longest: u32) -> String {
    let (mut start, mut end, mut hits, mut damage) = (None, 0, Vec::new(), 0.0);
    let (mut form, mut widest) = (None, 0.0f32);
    for tick in 0..longest {
        play.tick();
        let [user, foe] = &play.world.fighters[..] else {
            continue;
        };
        if user.mob_action.is_active() && user.mob_action.active_skill_slot() >= 0 {
            start.get_or_insert(tick);
            end = tick;
        }
        if !play.world.shots.is_empty() {
            end = tick;
        }
        for hit in play.world.resolved_hits.iter().filter(|h| h.victim == 1) {
            hits.push(tick);
            damage += hit.damage;
        }
        form = form.or(user.form().map(|form| form.kind()));
        widest = widest.max(user.position.distance(foe.position));
        // Nothing happens any more.
        if tick > end + 120 && tick > hits.last().map_or(0, |h| h + 60) && tick > 120 {
            break;
        }
    }
    let number = |tick: Option<u32>| tick.map_or(String::new(), |t| t.to_string());
    format!(
        "{},{},{damage:.0},{},{},{end},{},{widest:.0}",
        number(start),
        hits.len(),
        number(hits.first().copied()),
        number(hits.last().copied()),
        form.map_or(String::new(), |f| f.to_string()),
    )
}

/// Saves pictures of the select screens.
fn picture_selects(o: &Options) -> Result<(), Error> {
    let Menus {
        mut renderer,
        roster,
        catalog,
        mut previews,
    } = open_menus(o)?;
    let (world, camera) = (BattleWorld::new_training_arena(), BattleCamera::default());
    let mut seconds = 0.0;
    for (i, (presses, frames)) in o.selects.iter().enumerate() {
        let mut menu = SelectMenu::new(roster.clone());
        if let Some(catalog) = &catalog {
            menu.set_custom(catalog.roster(&Characters::of_player().load(), false));
        }
        menu.reopen(if o.is_quick { &[1] } else { &o.teams });
        renderer.set_preview(None);
        let mut run = |(view, page): (Option<SelectView>, Option<Page>), frames: u32| {
            for _ in 0..=frames {
                renderer.set_menu(page.clone(), seconds);
                renderer.set_select(view.as_ref(), seconds);
                seconds += 1.0 / 60.0;
            }
        };
        run((None, None), SETTLED);
        let mut view = (Some(menu.view()), None);
        for press in presses {
            run(view, SETTLED);
            view = match menu.press(*press) {
                Some(chosen) => {
                    log::info!("chose {chosen:?}");
                    match o.is_quick {
                        true => {
                            let page = quick_match::waiting(SEARCHING, Some(Hint::Leave));
                            (Some(menu.view()), Some(page))
                        }
                        false => (None, None),
                    }
                }
                None => (Some(menu.view()), menu.page()),
            };
        }
        run(view, *frames);
        if let Some(fighter) = menu.fighter() {
            let start = std::time::Instant::now();
            let preview = previews.load(fighter.clone())?;
            let read = start.elapsed();
            renderer.set_preview(Some((&preview.asset, preview.camera)));
            let ready = start.elapsed();
            log::info!("{fighter:?} read after {read:.1?}, ready after {ready:.1?}");
        }
        let picture = renderer.render_picture(&world, &camera, 0)?;
        save_picture(o, i, &picture)?;
    }
    Ok(())
}

/// Saves pictures of the mode select.
fn picture_modes(o: &Options) -> Result<(), Error> {
    let bundle = stage_loader::load_select_from_cpk(o.cpk.as_ref())?;
    let (width, height) = o.size;
    let mut renderer = pollster::block_on(Renderer::offscreen(width, height))?;
    if let Some(font) = bundle.hud_font {
        renderer.set_hud_font(font);
    }
    if let Some(art) = &bundle.menu_art {
        renderer.set_menu_art(art);
    }
    renderer.set_select_art(bundle.art);
    let (world, camera) = (BattleWorld::new_training_arena(), BattleCamera::default());
    let view = |menu: &ModeMenu, options: &Option<PauseMenu>| {
        (options.as_ref()).map_or_else(|| menu.view(), PauseMenu::view)
    };
    let mut seconds = 0.0;
    for (i, (presses, frames)) in o.modes.iter().enumerate() {
        let mut menu = ModeMenu::new(bundle.quests.clone());
        let mut options: Option<PauseMenu> = None;
        let mut run = |page: Option<Page>, frames: u32| {
            for _ in 0..=frames {
                renderer.set_menu(page.clone(), seconds);
                seconds += 1.0 / 60.0;
            }
        };
        run(None, SETTLED);
        for press in presses {
            run(Some(view(&menu, &options)), SETTLED);
            options = match &mut options {
                Some(open) => match open.press(*press) {
                    Some(_) => None,
                    None => options,
                },
                None => (menu.press(*press) == Some(Choice::Options))
                    .then(|| PauseMenu::only_options(&Settings::default())),
            };
        }
        run(Some(view(&menu, &options)), *frames);
        let picture = renderer.render_picture(&world, &camera, 0)?;
        save_picture(o, i, &picture)?;
    }
    for (i, name) in o.rooms.iter().enumerate() {
        for page in [None, rooms_page(name)] {
            for _ in 0..=SETTLED {
                renderer.set_menu(page.clone(), seconds);
                seconds += 1.0 / 60.0;
            }
        }
        let picture = renderer.render_picture(&world, &camera, 0)?;
        save_picture(o, o.modes.len() + i, &picture)?;
    }
    Ok(())
}

/// A page of the online rooms with made-up players: the `list` of rooms, or
/// `none`, or a room with only its `host`, or with a `guest` who is ready. For
/// quests, there are `quests` and the room of a `quest`.
fn rooms_page(name: &str) -> Option<Page> {
    let hosts = [
        "Trunks",
        "Zo\u{eb}",
        "Elder Kai",
        "Player",
        "Hercule",
        "Pan",
    ];
    let are_quests = name.starts_with("quest");
    let rooms = hosts.iter().zip([1, 0, 3, 2, 6, 5]).enumerate();
    let rooms = rooms.map(|(i, (host, policy))| ListedRoom {
        id: i as u64,
        name: (*host).to_owned(),
        settings: RoomSettings {
            quest: are_quests.then_some([3, 184][i % 2]),
            teams: match are_quests {
                true => [3, 0, 0, 0, 0, 0],
                false => [[1, 1, 0, 0, 0, 0], [2, 2, 0, 0, 0, 0], [1; 6]][i % 3],
            },
            policy,
            is_unrestricted: i % 3 == 1,
            is_uninterrupted: i % 3 > 0,
            is_level_synced: i % 2 > 0,
            ..RoomSettings::default()
        },
        members: 1 + (i % 3) as u8,
    });
    let found = RoomList {
        first: 6,
        total: 14,
        rooms: rooms.collect(),
        only_other_builds: false,
    };
    let member = |name: &str, team, is_ready| {
        Some(Member {
            name: name.to_owned(),
            team,
            is_ready,
            has_chosen: false,
        })
    };
    let state = |teams, members, place: usize| {
        let settings = RoomSettings {
            quest: are_quests.then_some(3),
            teams,
            policy: 1,
            is_unrestricted: place == 0,
            is_uninterrupted: true,
            is_level_synced: true,
            ..RoomSettings::default()
        };
        RoomState {
            settings,
            code: (place == 0).then_some(615_283_019),
            has_password: false,
            room: Some(PartyState::new(settings, members)),
            place,
            is_ready: place > 0,
            status: Status::Waiting,
        }
    };
    let all = Conditions {
        sought: match are_quests {
            true => Sought::AnyQuest,
            false => Sought::Battles,
        },
        ..Conditions::default()
    };
    Some(Page::Options(Box::new(match name {
        "quest" => {
            let members = vec![member("Trunks", 0, true), member("Goku", 0, false)];
            rooms::room_page(&state([3, 0, 0, 0, 0, 0], members, 0), 0)
        }
        "list" | "quests" => rooms::list_page(&all, Some(&found), Status::Waiting, 1),
        "none" => rooms::list_page(&all, Some(&RoomList::default()), Status::Waiting, 0),
        "host" => {
            let members = vec![member("Trunks", 0, false)];
            rooms::room_page(&state([2, 2, 0, 0, 0, 0], members, 0), 2)
        }
        "guest" => {
            let members = vec![
                member("Trunks", 0, true),
                member("Goku", 1, true),
                member("Pan", 2, false),
                member("Zo\u{eb}", 0, false),
            ];
            rooms::room_page(&state([2, 1, 2, 0, 0, 0], members, 1), 0)
        }
        _ => return None,
    })))
}

/// Shows the menu after these presses, so many frames after the last one.
fn show_menu(renderer: &mut Renderer, presses: &[Press], frames: u32, seconds: &mut f32) {
    let offer = Offer {
        can_restart: true,
        is_training: true,
        ..Default::default()
    };
    let mut menu = PauseMenu::new(offer, &Settings::default());
    let mut run = |page: Option<Page>, frames: u32| {
        for _ in 0..=frames {
            renderer.set_menu(page.clone(), *seconds);
            *seconds += 1.0 / 60.0;
        }
    };
    run(None, SETTLED);
    let mut page = Some(menu.view());
    for press in presses {
        run(page, SETTLED);
        page = match menu.tap_pad(*press) {
            Some(_) => None,
            None => Some(menu.view()),
        };
    }
    run(page, frames);
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, Error> {
    let mut files = Vec::new();
    let (mut eye, mut look) = (None, None);
    let mut o = Options {
        cpk: String::new(),
        out: String::new(),
        script: Vec::new(),
        ticks: Vec::new(),
        from: 0,
        stage: DEFAULT_STAGE.to_owned(),
        fighters: stage_loader::default_fighters(),
        quest: None,
        supers: String::new(),
        ultimates: String::new(),
        awoken: String::new(),
        super_soul: None,
        size: (1280, 720),
        distance: None,
        height: None,
        training: None,
        frame_data: false,
        health: None,
        start_health: None,
        cpus: 0,
        viewer: 0,
        out_first: None,
        teams: Vec::new(),
        view: None,
        follow: false,
        physics: true,
        graphics: SavedSettings::default(),
        menus: Vec::new(),
        modes: Vec::new(),
        rooms: Vec::new(),
        creators: Vec::new(),
        race: None,
        is_quick: false,
        selects: Vec::new(),
    };
    while let Some(arg) = args.next() {
        if !arg.starts_with("--") {
            files.push(arg);
            continue;
        }
        let value = args.next().ok_or(USAGE)?;
        match arg.as_str() {
            "--script" => o.script = script::parse(&value).map_err(|w| format!("{w}?"))?,
            "--ticks" => o.ticks = value.split(',').map(str::parse).collect::<Result<_, _>>()?,
            "--from" => o.from = value.parse()?,
            "--stage" => o.stage = value,
            "--size" => {
                let (w, h) = value.split_once('x').ok_or(USAGE)?;
                o.size = (w.parse()?, h.parse()?);
            }
            "--training" => {
                // The frames of attacks show with "+frames" behind it.
                let (value, frames) = match value.strip_suffix("+frames") {
                    Some(value) => (value, true),
                    None => (value.as_str(), false),
                };
                o.frame_data = frames;
                let names = ["all", "count", "input", "hidden"];
                let index = names.iter().position(|name| *name == value);
                let index = index.ok_or("--training all|count|input|hidden[+frames]")?;
                o.training = Some(TrainingDisplay::ALL[index]);
            }
            "--distance" => o.distance = Some(value.parse()?),
            "--height" => o.height = Some(value.parse()?),
            "--cpu" => o.cpus = value.parse()?,
            "--viewer" => o.viewer = value.parse::<usize>()?.saturating_sub(1),
            "--ko" => o.out_first = value.parse::<usize>()?.checked_sub(1),
            "--teams" => {
                o.teams = value.split(',').map(str::parse).collect::<Result<_, _>>()?;
            }
            "--quest" => {
                let mut words = value.split('+');
                let name = words.next().unwrap_or_default().to_owned();
                let mut options = QuestOptions::default();
                for word in words {
                    match word {
                        "sync" => options.is_level_synced = true,
                        "on" => options.is_uninterrupted = true,
                        _ => return Err(format!("quests have no option {word}").into()),
                    }
                }
                o.quest = Some(ChosenQuest { name, options });
            }
            "--health" => o.start_health = Some(value.parse()?),
            "--match" => o.health = Some(value.parse()?),
            "--supers" => o.supers = value,
            "--ultimates" => o.ultimates = value,
            "--awoken" => o.awoken = value,
            "--super-soul" => o.super_soul = Some(value.parse()?),
            "--fighters" => {
                o.fighters = value.split(',').map(fighter).collect::<Result<_, _>>()?;
            }
            "--menu" => {
                let menu = |text| presses(text, menu_press);
                o.menus = value.split(',').map(menu).collect::<Result<_, _>>()?;
            }
            "--rooms" => {
                o.rooms = value.split(',').map(str::to_owned).collect();
                if let Some(wrong) = o.rooms.iter().find(|name| rooms_page(name).is_none()) {
                    return Err(format!("no page of the rooms is called {wrong}").into());
                }
            }
            "--modes" => {
                let menu = |text| presses(text, menu_press);
                o.modes = value.split(',').map(menu).collect::<Result<_, _>>()?;
            }
            "--skills" => {
                let race = Race::from_code(&value);
                o.race = Some(race.ok_or("no such race")?);
            }
            "--creator" => o.creators = value.split(',').map(str::to_owned).collect(),
            "--select" | "--quick" => {
                o.is_quick = arg == "--quick";
                let menu = |text| presses(text, select_press);
                o.selects = value.split(',').map(menu).collect::<Result<_, _>>()?;
            }
            "--physics" => o.physics = value != "no",
            "--graphics" => {
                o.graphics = SavedSettings::parse(&value.replace(',', "\n"));
                let errors = (o.graphics).apply(&mut Default::default(), &mut Default::default());
                if !errors.is_empty() {
                    return Err(errors.join("; ").into());
                }
                graphics::init_enhanced(o.graphics.enhanced_graphics().unwrap_or(true));
            }
            "--follow" => o.follow = value == "yes",
            "--eye" => eye = Some(vec3(&value)?),
            "--look" => look = Some(vec3(&value)?),
            _ => return Err(USAGE.into()),
        }
    }
    o.view = eye.zip(look);
    if o.teams.is_empty() {
        o.teams = match o.quest {
            Some(_) => vec![o.fighters.len()],
            None => vec![o.fighters.len() / 2; 2],
        };
    }
    if o.selects.is_empty() && o.teams.iter().sum::<usize>() != o.fighters.len() {
        return Err("--teams has to name every fighter".into());
    }
    [o.cpk, o.out] = files.try_into().map_err(|_| USAGE)?;
    let menus = [
        o.selects.is_empty(),
        o.modes.is_empty() && o.rooms.is_empty(),
        o.creators.is_empty(),
    ];
    if o.race.is_some() {
        return Ok(o);
    }
    let has_pictures = !(o.ticks.is_empty() && menus == [true; 3]);
    if !has_pictures || o.view.is_none() && (eye.is_some() || look.is_some()) {
        return Err(USAGE.into());
    }
    Ok(o)
}

fn first_opponent(world: &BattleWorld) -> usize {
    let own = world.fighters[0].team;
    let mut teams = world.fighters.iter().map(|f| f.team);
    teams.position(|team| team != own).unwrap_or(0)
}

/// Puts the target `distance` metres before the first fighter, on the ground there.
fn place_target(world: &mut BattleWorld, distance: f32) {
    let ahead = world.fighters[0].facing.with_y(0.0).normalize_or(Vec3::Z);
    let target = first_opponent(world);
    let body = world.fighters[target].body;
    let feet = world.fighters[0].position + ahead * distance - Vec3::Y * FIGHTER_HALF_HEIGHT;
    let height = world.terrain.spawn_height(feet, body);
    let target = &mut world.fighters[target];
    target.position = feet.with_y(height + FIGHTER_HALF_HEIGHT);
    target.facing = -ahead;
}

/// Says which form each fighter is in now, if that has changed since `forms`.
fn log_forms(world: &BattleWorld, forms: &mut Vec<Option<(i16, Option<u32>)>>) {
    let now = world.fighters.iter();
    let now = now.map(|f| f.form().map(|form| (form.kind(), form.part_set())));
    let now: Vec<_> = now.collect();
    if now != *forms {
        log::info!("tick {}: forms (kind, part set) {now:?}", world.tick);
        *forms = now;
    }
}

/// Says what the fighters do during a DUAL ultimate, if that has changed since
/// `states`.
fn log_duals(world: &BattleWorld, states: &mut Vec<(MobStateId, i32)>) {
    if world.duals.is_empty() && states.is_empty() {
        return;
    }
    let now = world.fighters.iter();
    let now: Vec<_> = now
        .map(|f| (f.state.id, f.mob_action.action_id()))
        .collect();
    if now != *states {
        log::info!("tick {}: DUAL (state, action) {now:?}", world.tick);
        *states = now;
    }
    if world.duals.is_empty() {
        let health = world.fighters.iter().map(|f| f.health);
        log::info!(
            "the DUAL ultimate is over: {:?}",
            health.collect::<Vec<_>>()
        );
        states.clear();
    }
}

/// Once a second, what the fighters do that a computer plays.
fn log_cpus(world: &BattleWorld) {
    if !world.tick.is_multiple_of(60) {
        return;
    }
    for f in &world.fighters {
        let Some(ai) = &f.ai else { continue };
        log::info!(
            "tick {}: {} in mode {}, order {}, {} at {:.1}, health {:.0}, ki {:.0}",
            world.tick,
            f.name,
            ai.mode(),
            ai.order(),
            f.state.id.name(),
            f.position,
            f.health * HEALTH_SHOWN,
            f.ki,
        );
    }
}

/// What a quest shows and says, whenever that changes.
fn log_quest(world: &BattleWorld, files: Option<&QuestFiles>, last: &mut String) {
    let Some(quest) = &world.quest else { return };
    let here = world.fighters.iter().map(|f| match f.presence {
        Presence::Here => &*f.name,
        Presence::Beaten => "(beaten)",
        Presence::Away => "-",
    });
    let now = format!(
        "title {:?}, conversation {:?}, scene {:?}, end {:?}, HUD {}, controls {}, {}",
        quest.title().map(|t| t.what),
        quest.spoken_line().map(|s| (s.talk, s.line)),
        quest.scene().map(|s| s.what),
        quest.outcome().map(|o| o.what),
        quest.shows_hud(),
        quest.has_controls(),
        here.collect::<Vec<_>>().join(" "),
    );
    if now != *last {
        log::info!(
            "tick {}, {:.1} s left: {now}",
            world.tick,
            quest.seconds_left()
        );
        *last = now;
        let player = world.player_index;
        if let Some(result) = files.and_then(|files| files.result(world, player)) {
            log::info!("{:?}, {:#?}", quest.tally(player), result);
        }
    }
}

/// Samples per second of the sound it saves.
const SOUND_RATE: u32 = 48_000;

/// Saves the sound of the battle up to the last of the ticks.
fn record(
    o: &Options,
    bundle: &stage_loader::BattleBundle,
    mut world: BattleWorld,
    mut cameras: CameraSystem,
) -> Result<(), Error> {
    let (player, mut mixer) = toki_audio::mixer::mixer(SOUND_RATE);
    player.set_volumes(crate::sound::volumes_from_env(Default::default(), |name| {
        std::env::var(name).ok()
    }));
    let mut sound = toki_audio::battle::BattleSound::new(player);
    sound.begin(bundle.sounds.clone());
    let last = o.ticks.iter().copied().max().unwrap_or(0);
    let mut samples = Vec::new();
    let (mut forms, mut duals, mut quest) = (Vec::new(), Vec::new(), String::new());
    let mut ticks = 0;
    let mut tick_samples = vec![0.0; SOUND_RATE as usize / 60 * 2];
    let steps = o
        .script
        .iter()
        .flat_map(|s| (0..s.frames).map(move |i| (s, i == 0)));
    for (step, first) in steps {
        if ticks >= last {
            break;
        }
        ticks += 1;
        let before = world.tick;
        if first {
            step.begin(&mut world);
        }
        let input = step.input(&world);
        step.tick(&mut world, input);
        if world.tick != before {
            log_cpus(&world);
            log_forms(&world, &mut forms);
            log_duals(&world, &mut duals);
            log_quest(&world, bundle.quest.as_ref(), &mut quest);
            cameras.update(&world, &CameraStick::default());
        }
        let mut camera = BattleCamera::default();
        camera.show(&cameras.pose());
        log::debug!("tick {}", world.tick);
        sound.note_tick(&world, world.player_index, false);
        sound.listen(camera.eye, camera.target);
        mixer.render(&mut tick_samples);
        samples.extend(tick_samples.iter().map(|s| (s * 32767.0) as i16));
    }
    std::fs::write(&o.out, wav(&samples))?;
    let form = world.fighters[0].form().map(|f| f.kind());
    log::info!("wrote {}: {ticks} ticks, form {form:?}", o.out);
    Ok(())
}

/// A stereo file with 16 bits per sample.
fn wav(samples: &[i16]) -> Vec<u8> {
    let len = samples.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + len as usize);
    file.extend(b"RIFF");
    file.extend((36 + len).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // Plain samples, two channels.
    file.extend(1u16.to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend(SOUND_RATE.to_le_bytes());
    file.extend((SOUND_RATE * 4).to_le_bytes());
    file.extend(4u16.to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend(len.to_le_bytes());
    file.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    file
}

pub fn run(args: impl Iterator<Item = String>) -> Result<(), Error> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
    )
    .init();
    let o = options(args)?;
    if !o.selects.is_empty() {
        return picture_selects(&o);
    }
    if !o.modes.is_empty() || !o.rooms.is_empty() {
        return picture_modes(&o);
    }
    if !o.creators.is_empty() {
        return picture_creators(&o);
    }
    if let Some(race) = o.race {
        return try_skills(&o, race);
    }
    let mut o = o;
    if let Some(player) = o.fighters.first_mut() {
        player.others = OtherSkills::parse(&o.supers, &o.ultimates, &o.awoken)?;
        player.super_soul = o.super_soul;
    }
    let bundle = stage_loader::load_battle_from_cpk(
        o.cpk.as_ref(),
        &o.stage,
        &o.fighters,
        o.teams.clone(),
        None,
        o.quest.as_ref(),
    )?;

    let mut world = BattleWorld::new_battle(&bundle.sides());
    let (camera_params, camera_stage) = set_up_battle(&mut world, &bundle, 0);
    // Scripts name the game's buttons, for all fighters.
    for fighter in &mut world.fighters {
        fighter.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
    }
    if let Some(distance) = o.distance {
        place_target(&mut world, distance);
    }
    if let Some(height) = o.height {
        let fighter = &mut world.fighters[0];
        fighter.airborne = true;
        fighter.position.y += height;
    }
    if let Some(health) = o.start_health {
        for fighter in &mut world.fighters {
            fighter.health *= health;
        }
    }
    if let Some(health) = o.health.filter(|_| bundle.quest.is_none()) {
        let first = first_opponent(&world);
        for opponent in world.fighters.iter_mut().skip(first) {
            opponent.health *= health;
        }
        world.begin_demo(Ending::Full);
    }
    if let Some(quest) = &bundle.quest {
        let voices = bundle.sounds.quest.as_deref();
        quest.begin(&mut world, &bundle.stage, bundle.player_count(), voices);
        let player = world.fighters[0].team;
        for enemy in world.fighters.iter_mut().filter(|f| f.team != player) {
            // Who joins later gets all of it.
            enemy.max_health *= o.health.unwrap_or(1.0);
            enemy.health = enemy.max_health;
        }
        // The players can be the computer's too.
        for index in (0..bundle.player_count()).rev().take(o.cpus) {
            world.set_ai(index, Some(crate::OPPONENT));
        }
    } else if o.cpus > 0 {
        begin_match(&mut world, |index| index + o.cpus >= o.fighters.len());
    }
    if let Some(fighter) = o.out_first.and_then(|out| world.fighters.get_mut(out)) {
        fighter.knock_out();
    }
    let mut cameras = CameraSystem::new(CameraOptions::default());
    cameras.set_stage(camera_params, Arc::new(camera_stage));
    cameras.set_scenes(bundle.camera_scenes());
    cameras.reset(&world);
    if o.training.is_some() {
        world.set_training(TrainingSettings::default());
    }

    if o.out.ends_with(".wav") {
        return record(&o, &bundle, world, cameras);
    }

    let (width, height) = o.size;
    let mut renderer = pollster::block_on(Renderer::offscreen(width, height))?;
    upload_bundle(&mut renderer, &bundle, &mut || None);
    // After the upload, as when they are changed during a battle.
    renderer.set_graphics(o.graphics.graphics());
    renderer.set_physics(o.physics);
    renderer.set_training_display(o.training.unwrap_or_default(), o.frame_data);
    // Nobody hears it, but the voices move the mouths.
    let (player, mut mixer) = toki_audio::mixer::mixer(SOUND_RATE);
    let mut sound = toki_audio::battle::BattleSound::new(player);
    sound.begin(bundle.sounds.clone());
    let mut tick_samples = vec![0.0; SOUND_RATE as usize / 60 * 2];
    let mut menus: Vec<_> = o.menus.iter().map(Some).collect();
    if menus.is_empty() {
        menus.push(None);
    }
    let mut menu_seconds = 0.0;

    let mut feet = world.fighters[0].position - Vec3::Y * FIGHTER_HALF_HEIGHT;
    let ahead = world.fighters[0].facing.with_y(0.0).normalize_or(Vec3::Z);
    let right = Vec3::Y.cross(ahead);
    let mut camera = BattleCamera::default();
    let viewer = o.viewer.min(world.fighters.len() - 1);
    let last = o.ticks.iter().copied().max().unwrap_or(0);
    let mut ticks = 0;
    let mut slow_from = None;
    let mut watching = Watching::default();
    let (mut forms, mut duals, mut quest) = (Vec::new(), Vec::new(), String::new());
    for step in &o.script {
        step.begin(&mut world);
        for _ in 0..step.frames {
            if ticks >= last {
                return Ok(());
            }
            let input = step.input(&world);
            let (before, from) = (world.tick, slow_motion_from(&world, &cameras));
            ticks += 1;
            step.tick(&mut world, input);
            sound.note_tick(&world, world.player_index, false);
            mixer.render(&mut tick_samples);
            let mouths = sound.mouths();
            log::debug!("tick {}: mouths {mouths:?}", world.tick);
            renderer.set_mouths(&mouths);
            if world.tick != before {
                log_cpus(&world);
                log_forms(&world, &mut forms);
                log_duals(&world, &mut duals);
                log_quest(&world, bundle.quest.as_ref(), &mut quest);
                watching.update(&world, viewer);
                let subject = watching.subject(viewer);
                cameras.update(&world.seen_by(subject), &CameraStick::default());
                slow_from = from;
            }
            if world.quest.as_ref().is_some_and(|quest| quest.is_over()) {
                if let Some(screen) = renderer.quest_result() {
                    screen.run(1.0 / 60.0);
                } else if let Some(files) = &bundle.quest
                    && let Some(result) = files.result(&world, world.player_index)
                {
                    renderer.show_quest_result(Some(result.view()));
                }
            }
            if ticks < o.from {
                continue;
            }
            camera.show(&cameras.pose());
            let slowed = slow_from.as_deref().and_then(|(before, pose)| {
                let shown = world.in_slow_motion(before)?;
                let share = 1.0 - shown.ticks_behind();
                camera.show(&interpolate(pose, &cameras.pose(), share));
                Some(shown)
            });
            let shown = slowed.as_ref().unwrap_or(&world);
            let subject = watching.subject(viewer);
            camera.follow(&cameras, &world, subject);
            if o.follow {
                feet = world.fighters[0].feet();
            }
            if let Some((eye, look)) = o.view {
                let place = |p: Vec3| feet + right * p.x + Vec3::Y * p.y + ahead * p.z;
                camera.eye = place(eye);
                camera.target = place(look);
                camera.up = Vec3::Y;
                camera.roll = 0.0;
                camera.split = None;
            }
            // The frames in between only move the effects on. Those can catch up
            // on four ticks at once.
            renderer.note_vfx_tick(&world);
            let wanted = o.ticks.contains(&ticks);
            if !wanted && ticks % 4 != 0 {
                continue;
            }
            let shrink = if wanted { 1 } else { 16 };
            renderer.resize(width.div_ceil(shrink), height.div_ceil(shrink));
            if !wanted {
                renderer.render_picture(shown, &camera, viewer)?;
                continue;
            }
            let stem = o.out.strip_suffix(".png").unwrap_or(&o.out);
            let tick = match o.ticks[..] {
                [_] => String::new(),
                _ => format!("_{ticks}"),
            };
            for (i, menu) in menus.iter().enumerate() {
                if let Some((presses, frames)) = menu {
                    show_menu(&mut renderer, presses, *frames, &mut menu_seconds);
                }
                let picture = renderer.render_picture(shown, &camera, viewer)?;
                let menu = match menus[..] {
                    [_] => String::new(),
                    _ => format!("_menu_{i}"),
                };
                let path = format!("{stem}{tick}{menu}.png");
                std::fs::write(&path, png::encode(width, height, &picture))?;
                log::info!("wrote {path}");
            }
            let form = world.fighters[0].form().map(|f| f.kind());
            log::info!("tick {ticks}: {} shots, form {form:?}", world.shots.len());
        }
    }
    Err(format!("the script ends before tick {last}").into())
}
