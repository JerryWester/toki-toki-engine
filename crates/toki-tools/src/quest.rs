//! `toki-cpk quest`: a quest's files in plain words.
//!
//! What the numbers of the scripts mean is from `Game/Quest/QuestCommands.h`
//! in the decomp, with the corrections noted at the entries.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;

use toki_formats::cpk::CpkReader;
use toki_formats::msg::MsgFile;
use toki_formats::quest::{
    Args, Cast, Command, EndRule, PARALLEL, QuestCharacter, QuestRecord, QuestTable, Script, Talks,
    cast_kind, episode_name, file_path, parse_casts, parse_places, side, table_path,
};
use toki_sim::QuestPlan;
use toki_sim::quest_outline::Outline;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Kind and wording. `{i0}` is the first argument as a number, `{f0}` as a
/// fraction, `{c0}` as a cast, `{t0}` as a text, `{b0}` picks "at least" (0) or
/// "at most", `{o0}` "off" (0) or "on".
type Wording = &'static [(i16, &'static str)];

const CONDITIONS: Wording = &[
    (0, "never"),
    (1, "always"),
    (2, "every opponent on stage {i0} is out"),
    // "Cast arrived" in the decomp; the exe asks whether it was beaten.
    // With a second argument of 1, up to 3 s later.
    (3, "{c0} is out"),
    (4, "{f0} s have passed in this state"),
    (5, "the cutscene is loaded"),
    (6, "the cutscene is over"),
    (7, "the fade ({i0}) is over"),
    (8, "the battle has lasted {b0} {f1} s"),
    (9, "{c1} has {b0} {f2}% health"),
    (10, "{t0} was beaten {i1} times"),
    (11, "{c0} is on stage {i1}"),
    (12, "chance of {i0}%, drawn once per quest"),
    (13, "{t0} was beaten {i1} times"),
    (14, "at least {i0} enemies are out"),
    (15, "another event has run"),
    (16, "the player has {b0} {f1}% health"),
    (17, "team {i1} has {b0} {f2}% health"),
    (18, "{c0} has beaten {i1}"),
    (19, "the dialog is closed"),
    (20, "flag {i0} is {o1}"),
    (21, "the player's race is {i0} and sex {i1}"),
    (22, "{b0} {i1} players are in the room"),
    (23, "{i2} of side {i1} are on stage {i0}"),
    (24, "{c0} uses skill {i1}/{i2}"),
    (25, "{c0} was hit by skill {i1}/{i2}"),
    (26, "{c0} was beaten by skill {i1}/{i2}"),
    (27, "conversation {i0} is over"),
    (28, "at least {i0} of side {i1} were beaten on stage {i2}"),
    (29, "always"),
    (30, "a player targets {c0}"),
    (31, "always"),
    (32, "{c0} is not out"),
    (33, "{c0} is down"),
    (34, "no cutscene plays"),
    (35, "{c0} targets a player"),
    (36, "at least {i2} of item {i0}/{i1}"),
    (37, "the team of {c0} has a dragon ball"),
    (38, "at least {i0} objects"),
    (39, "always"),
    (40, "the characters are loaded"),
    (41, "the choice of conversation {i0} was made"),
    (42, "event {i2} of state {i1} in script {i0} has run"),
    (43, "player {i0} is there"),
    (48, "{b0} {f1} s are left"),
    (49, "{c0} was revived"),
    (50, "{c0} is on the screen"),
    (55, "{c0} is in status {i1}"),
    (56, "stock line {i0} is over"),
    (57, "{c0} has lost {i1} health"),
    (59, "the partner is character {i0}"),
    (64, "{c0} being out is {o1}"),
    (73, "value {i0} is {i1}"),
];

const ACTIONS: Wording = &[
    (1, "put things on each new stage"),
    (2, "fade in over {f0} s"),
    (3, "fade out over {f0} s"),
    (4, "play music {i0}/{i1}"),
    (5, "stop the music"),
    (6, "load cutscene {t0}"),
    (7, "{c0} is in the cutscene"),
    (8, "start the cutscene"),
    (9, "end the cutscene"),
    (10, "{c0} stands idle again"),
    (11, "{c0} makes face {i1}"),
    (12, "{c0} is taken out"),
    (13, "move someone to {t0}"),
    (14, "{c0} fighting: {o1}"),
    (15, "{c0} gets {f1}% health"),
    (16, "{c0} is taken out"),
    (17, "move someone to {t0}"),
    (18, "{c0} fighting: {o1}"),
    // "Lock gates" in the decomp, which it does too.
    (19, "END THE QUEST"),
    (20, "show the HUD"),
    (21, "let the clock run"),
    (22, "players may act: {o0}"),
    (23, "go to state {i0}"),
    (25, "gate from stage {i0} to {i1}: {o2}"),
    (26, "say conversation {i0}, priority {i1}, on stage {i2}"),
    (27, "{c0} joins at point {i1}, saying {i2}, scene {i3}"),
    (28, "{c0} speaks conversation {i2} in scene {i1}"),
    (29, "end the mission with result {i0}"),
    (30, "show the theme"),
    // "Skin" in the decomp, which is the AI's mode.
    (31, "{c0} fights with AI {i1}"),
    (33, "title {i0} (0 success, 1 ultimate finish)"),
    // Left out of the decomp.
    (34, "turn flag {i0} {o1}"),
    (35, "wait for the players, then START"),
    (36, "change the clock ({i0}) by {f1} s"),
    (37, "{c1} keeps at least {f2}% health: {o0}"),
    (38, "stop all talk"),
    (41, "{c0} has goal {i1}"),
    (42, "{c0} fights {c1}"),
    (43, "{c0} in the battle: {o1}"),
    // 4-7 how hard its attacks hit, 8-11 how much gets through to it.
    (39, "stat {i1} of {c0} becomes {i2}%"),
    (44, "{c0} and {c1} join at point {i2}, saying {i3}"),
    (45, "{c0}, {c1} and {c2} join at point {i3}, saying {i4}"),
    (46, "{c0} leaves, saying {i2}, scene {i3}"),
    (47, "{c0} says conversation {i1} when spoken to"),
    (49, "{c0} powers up, saying {i1}, scene {i2}"),
    (50, "stage {i0} is marked: {o1}"),
    (54, "{c0} turns into {c1} at point {i2}"),
    (55, "get {c0} ready"),
    (57, "wait {f0} s"),
    (58, "go to stage {i0}"),
    (59, "play cutscene {i0}"),
    (60, "{c0} loses {f1}% health"),
    (61, "{c0} remarks {i1} {i2} {i3}"),
    (62, "{c0} may use skill {i1}: {o2}"),
    (64, "add pair {i0}, {i1}"),
    (65, "put dragon ball {i1} at {i0}"),
    (69, "go to state {i0}"),
    (70, "leave out the chat of {c1}, {c2} and {c3}"),
    (71, "tutorial page {i0}"),
    (82, "{c4} says conversation {i0}"),
    (83, "{c0} turns into {c1} at point {i2}"),
    (84, "a mentor may come to stage {i0}"),
    (85, "add {f1} s"),
    (100, "stock line {i0}"),
    (105, "show the map object {t0}"),
    (120, "value {i0}: calculate {i1} with {i3}"),
    (148, "{c0} transforms ({i1})"),
];

struct Names<'a> {
    casts: &'a [Cast],
    characters: &'a BTreeMap<i32, QuestCharacter>,
}

impl Names<'_> {
    fn cast(&self, id: i32) -> String {
        let cast = self.casts.iter().find(|c| c.id == id);
        match cast.map(|c| (c.kind, self.characters.get(&c.character))) {
            Some((cast_kind::PLAYER, _)) => format!("player seat {id}"),
            Some((_, Some(character))) => format!("{} ({id})", character.code),
            _ => format!("cast {id}"),
        }
    }

    fn words(&self, command: &Command, wordings: Wording) -> String {
        let args = &command.args;
        let Some((_, wording)) = wordings.iter().find(|(kind, _)| *kind == command.kind) else {
            let text = (0..args.0.len()).find_map(|i| args.text(i));
            return format!(
                "[{}] {:?} {}",
                command.kind,
                args.0,
                text.unwrap_or_default()
            );
        };
        let mut words = String::new();
        let mut rest = *wording;
        while let Some((before, after)) = rest.split_once('{') {
            words += before;
            let (place, after) = after.split_once('}').expect("a wording closes its braces");
            words += &self.argument(place, args);
            rest = after;
        }
        words + rest
    }

    fn argument(&self, place: &str, args: &Args) -> String {
        let (kind, index) = place.split_at(1);
        let index = index.parse().expect("a wording numbers its arguments");
        let value = args.int(index);
        match kind {
            "f" => args.float(index).to_string(),
            "c" => self.cast(value),
            "t" => args.text(index).unwrap_or_else(|| "?".into()),
            "b" if value == 0 => "at least".into(),
            "b" => "at most".into(),
            "o" if value == 0 => "off".into(),
            "o" => "on".into(),
            _ => value.to_string(),
        }
    }

    fn rule(&self, rule: &EndRule, wins: bool) -> String {
        match (wins, rule.kind) {
            (false, 0) => "the time is up".into(),
            (false, 1) => "all players are down".into(),
            (false, 2) => format!("{} is down", self.cast(rule.cast)),
            (true, 3) => "the script ends the quest".into(),
            (_, kind) => format!("rule {kind} on {}", self.cast(rule.cast)),
        }
    }
}

/// Prints a quest, or checks and counts all of them without a name.
/// `read_text` reads from the archive that has the game's texts.
pub fn report<R: std::io::Read + std::io::Seek>(
    cpk: &mut CpkReader<R>,
    mut read_text: impl FnMut(&str) -> Option<Vec<u8>>,
    name: Option<&str>,
) -> Result<()> {
    let kind = name.and_then(|n| n.get(..3)).unwrap_or(PARALLEL);
    let kind = kind.to_lowercase();
    let table = QuestTable::parse(&cpk.read(&table_path(&kind))?)?;
    let mut texts = |file: String| -> Option<MsgFile> {
        MsgFile::parse(&read_text(&format!("data/msg/{file}_en.msg"))?).ok()
    };
    let titles = texts("qe_title".into());
    let Some(name) = name else {
        return check_all(cpk, &kind, &table, titles.as_ref());
    };
    let quest = (table.quest(name)).ok_or_else(|| format!("no quest {name}"))?;
    let lines = texts(format!("qe_{}", episode_name(quest.episode)));
    let title = |name: &str| titles.as_ref()?.get(name);
    let casts = parse_casts(&cpk.read(&file_path(&kind, name, name, "qml"))?)?;
    let names = Names {
        casts: &casts,
        characters: &table.characters,
    };

    println!(
        "{}: {}",
        quest.name,
        quest.texts.first().and_then(|t| title(t)).unwrap_or("?")
    );
    for text in quest.texts.iter().skip(1) {
        println!("  {text}: {:?}", title(text).unwrap_or("?"));
    }
    println!(
        "stage {}, {} s, rank points {:?}",
        quest.stage, quest.time_limit, quest.ranks
    );
    let rules = |rules: &[EndRule], wins| -> Vec<String> {
        rules.iter().map(|r| names.rule(r, wins)).collect()
    };
    println!("won when {}", rules(&quest.win, true).join(" or "));
    println!("lost when {}", rules(&quest.lose, false).join(" or "));

    println!("\nCast");
    for cast in &casts {
        print_cast(cast, &names);
    }
    println!("\nPlaces");
    for place in parse_places(&cpk.read(&file_path(&kind, name, name, "qsl"))?)? {
        println!(
            "  stage {}, {}: kind {}, {}",
            place.stage,
            place.name,
            place.kind,
            names.cast(place.cast.into())
        );
    }
    println!("\nConversations");
    let talks = Talks::parse(&cpk.read(&file_path(&kind, name, name, "qbt"))?)?;
    for (i, talk) in talks.normal.iter().enumerate() {
        for line in talk {
            let text = line.text.as_deref().unwrap_or("-");
            let said = lines.as_ref().and_then(|l| l.get(text)).unwrap_or("?");
            println!("  {i}: character {} \"{said}\" ({text})", line.speaker);
        }
    }
    let mut scripts = Vec::new();
    for script in &quest.scripts {
        scripts.push(Script::parse(
            &cpk.read(&file_path(&kind, name, script, "qed"))?,
        )?);
    }
    println!("\nIn short");
    for (number, line) in Outline::new(&scripts, &casts).lines(|cast| names.cast(cast)) {
        let number = number.map_or("  ".to_owned(), |n| format!("{n}."));
        println!("  {number} {line}");
    }
    for (script, events) in quest.scripts.iter().zip(&scripts) {
        println!("\nScript {script}");
        for (state, events) in &events.states {
            println!("  State {state}");
            for event in events {
                let all = |list: &[Command], w| -> Vec<String> {
                    list.iter().map(|c| names.words(c, w)).collect()
                };
                println!(
                    "    {}, when {}:",
                    event.id,
                    all(&event.conditions, CONDITIONS).join(" and ")
                );
                for action in all(&event.actions, ACTIONS) {
                    println!("      {action}");
                }
            }
        }
    }
    Ok(())
}

fn print_cast(cast: &Cast, names: &Names) {
    let side = match cast.side {
        side::ALLIES => "ally",
        side::ENEMIES => "enemy",
        _ => "no side",
    };
    print!(
        "  {}: {side}, stage {}, {}",
        names.cast(cast.id),
        cast.stage,
        if cast.is_on {
            "from the start"
        } else {
            "waits"
        }
    );
    if let Some(c) = (names.characters.get(&cast.character)).filter(|_| cast.kind == cast_kind::CPU)
    {
        let stats = &c.stats;
        print!(", costume {}, level {}, AI {}", c.costume, c.level, c.ai);
        print!(", skills {:?}", c.skills.map(|s| s.unwrap_or(-1)));
        let single = [
            ("health", stats.health),
            ("scale", stats.scale),
            ("ki", stats.ki),
            ("stamina", stats.stamina),
            ("stamina attack", stats.stamina_attack),
            ("stamina damage taken", stats.stamina_damage_taken),
            ("speed", stats.move_speed),
            ("boost speed", stats.boost_speed),
        ];
        for (name, value) in single {
            if let Some(value) = value {
                print!(", {name} {value}");
            }
        }
        for (name, four) in [
            ("attack", stats.attack),
            ("damage taken", stats.damage_taken),
        ] {
            if four.iter().any(Option::is_some) {
                print!(", {name} {:?}", four.map(|v| v.unwrap_or(-1.0)));
            }
        }
    }
    println!();
}

/// Reads every quest of a kind and counts the commands without a wording.
fn check_all<R: std::io::Read + std::io::Seek>(
    cpk: &mut CpkReader<R>,
    kind: &str,
    table: &QuestTable,
    titles: Option<&MsgFile>,
) -> Result<()> {
    let mut unnamed: BTreeMap<(&str, i16), usize> = BTreeMap::new();
    let mut commands = 0;
    let mut read = 0;
    for quest in &table.quests {
        match read_all(cpk, kind, quest) {
            Ok(scripts) => {
                read += 1;
                let title = (quest.texts.first())
                    .and_then(|t| titles?.get(t))
                    .unwrap_or("?");
                println!(
                    "{:10} stage {:3} {title}{}",
                    quest.name,
                    quest.stage,
                    needs(cpk, kind, table, quest, &scripts)?
                );
                let events = scripts.iter().flat_map(|s| s.states.values().flatten());
                for event in events {
                    let lists = [
                        ("condition", &event.conditions, CONDITIONS),
                        ("action", &event.actions, ACTIONS),
                    ];
                    for (what, list, wordings) in lists {
                        for command in list {
                            commands += 1;
                            if !wordings.iter().any(|(kind, _)| *kind == command.kind) {
                                *unnamed.entry((what, command.kind)).or_default() += 1;
                            }
                        }
                    }
                }
            }
            Err(e) => println!("{:10} {e}", quest.name),
        }
    }
    println!(
        "{read} of {} quests read, {commands} commands",
        table.quests.len()
    );
    println!("without a wording: {unnamed:?}");
    Ok(())
}

/// What there is to a quest, for finding those that are easy to support.
fn needs<R: std::io::Read + std::io::Seek>(
    cpk: &mut CpkReader<R>,
    kind: &str,
    table: &QuestTable,
    quest: &QuestRecord,
    scripts: &[Script],
) -> Result<String> {
    let name = &quest.name;
    let casts = parse_casts(&cpk.read(&file_path(kind, name, name, "qml"))?)?;
    let fighters = casts.iter().filter(|c| c.kind == cast_kind::CPU);
    let codes = fighters.filter_map(|c| {
        let character = table.characters.get(&c.character)?;
        let side = if c.side == side::ALLIES { "+" } else { "" };
        Some(format!("{side}{}:{}", character.code, c.stage))
    });
    let places = parse_places(&cpk.read(&file_path(kind, name, name, "qsl"))?)?;
    let stages: BTreeSet<_> = (places.iter().map(|p| p.stage))
        .chain([quest.stage])
        .collect();
    let rules = |rules: &[EndRule]| rules.iter().map(|r| r.kind).collect::<Vec<_>>();
    let (win, lose) = (rules(&quest.win), rules(&quest.lose));
    let plan = QuestPlan {
        scripts: scripts.to_vec(),
        ..QuestPlan::default()
    };
    let (conditions, actions) = plan.unsupported();
    Ok(format!(
        "\n    id {}, stages {stages:?}, win {win:?}, lose {lose:?}, {}; missing {conditions:?} {actions:?}",
        quest.id,
        codes.collect::<Vec<_>>().join(" "),
    ))
}

fn read_all<R: std::io::Read + std::io::Seek>(
    cpk: &mut CpkReader<R>,
    kind: &str,
    quest: &QuestRecord,
) -> Result<Vec<Script>> {
    let name = &quest.name;
    parse_casts(&cpk.read(&file_path(kind, name, name, "qml"))?)?;
    parse_places(&cpk.read(&file_path(kind, name, name, "qsl"))?)?;
    Talks::parse(&cpk.read(&file_path(kind, name, name, "qbt"))?)?;
    let mut scripts = Vec::new();
    for script in &quest.scripts {
        scripts.push(Script::parse(
            &cpk.read(&file_path(kind, name, script, "qed"))?,
        )?);
    }
    Ok(scripts)
}
