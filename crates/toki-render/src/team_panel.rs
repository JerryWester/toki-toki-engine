//! Who fights in which team, shown beside the page that sets it: the list of
//! members of the game's online room (`ROOM.iggy`), which has six places. The
//! game only has it for two teams. The window, the plates with names and the
//! one behind the title come from another movie, so the page draws them
//! ([`crate::options`]).

use std::sync::Arc;

use toki_formats::iggy::{Matrix, Tint};

use crate::movie::{Drawing, MovieArt, Player};
use crate::options::OnlineRoom;

/// Fighters that there are places for.
pub const PLACES: usize = 6;
/// How much higher the movie is than in the game, to leave the description
/// below it free.
pub(crate) const RISE: f32 = 30.0;
const PLACE: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, -RISE];

const WINDOW: &str = "join";
const CONTENTS: &str = "join.contents";
/// `SetMode`: the frame with a heading over each of two teams.
const TWO_TEAMS: usize = 3;
/// Where the names begin on a plate. The game has icons of the connection and
/// of a ready player before them.
const NAME: [f32; 2] = [-68.0, 0.0];
/// The same in a room, after the mark of who is ready.
const MEMBER_NAME: [f32; 2] = [20.0, 0.0];
/// The plates: their left end, the middle of the first, and from one to the
/// next. The empty ones have their own corner.
const PLATE: [f32; 2] = [172.0, 177.0];
const STEP: f32 = 41.0;
const EMPTY_PLATE: [f32; 2] = [73.0, -32.0];
/// A heading's place against the first plate under it, and the room it takes.
const HEADING: [f32; 2] = [177.4, -46.0];
const HEADING_ROOM: f32 = 30.0;
/// What there is between more than two teams, together, and where they begin.
const MANY_ROOM: f32 = 60.0;
const MANY_FIRST: f32 = 150.0;

/// The middle of each fighter's plate, then those of the empty places.
pub(crate) fn plates(teams: &[usize]) -> Vec<f32> {
    let gaps = teams.len().saturating_sub(1).max(1) as f32;
    let (first, gap) = match teams.len() {
        0..=2 => (PLATE[1], HEADING_ROOM),
        _ => (MANY_FIRST, MANY_ROOM / gaps),
    };
    let teams = teams.iter().enumerate();
    let teams = teams.flat_map(|(team, &size)| std::iter::repeat_n(team, size));
    let mut last = 0;
    let taken: Vec<_> = teams.collect();
    let empty = std::iter::repeat_n(usize::MAX, PLACES.saturating_sub(taken.len()));
    let mut plates = Vec::new();
    for (place, team) in taken.iter().copied().chain(empty).enumerate() {
        if team != usize::MAX {
            last = team;
        }
        plates.push(first + place as f32 * STEP + last as f32 * gap);
    }
    plates
}

/// Somebody in an online room.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub is_host: bool,
    pub is_ready: bool,
    /// The player at this machine.
    pub is_you: bool,
}

pub(crate) struct TeamPanel {
    player: Player,
    teams: Vec<usize>,
    /// What is shown of a room.
    room: Option<OnlineRoom>,
}

impl TeamPanel {
    pub fn new(art: Arc<MovieArt>) -> Self {
        let mut player = Player::new(art);
        for other in ["_CMN_M_mc_menulist_root", "timer"] {
            player.show(other, false);
        }
        player.stop_at(CONTENTS, TWO_TEAMS);
        for hidden in ["sys_win", "rule", "timelimit", "tag"] {
            player.show(&format!("{CONTENTS}.{hidden}"), false);
        }
        for place in 1..=PLACES {
            let plate = format!("{CONTENTS}.btn_{place}.btnact");
            for hidden in [
                "_CMN_M_ante_root",
                "icn_voice",
                "icn_host",
                "ready",
                "vs",
                "sys_QP",
                "sys_TP",
                "sys_BP",
            ] {
                player.show(&format!("{plate}.{hidden}"), false);
            }
        }
        player.play(WINDOW, "start");
        Self {
            player,
            teams: Vec::new(),
            room: None,
        }
    }

    /// Shows who is in an online room, with the parts that the game has for it.
    pub fn change_room(&mut self, room: &OnlineRoom) {
        if self.room.as_ref() == Some(room) {
            return;
        }
        let OnlineRoom::Members {
            title,
            rules,
            teams,
            members,
        } = room
        else {
            return;
        };
        self.room = Some(room.clone());
        self.change(teams);
        let places: usize = teams.iter().sum();
        let count = members.iter().flatten().count();
        // By the places: the teams, and that of the player.
        let team_of: Vec<_> = (teams.iter().enumerate())
            .flat_map(|(team, &size)| std::iter::repeat_n(team, size))
            .collect();
        let is_you = |member: &Option<Member>| member.as_ref().is_some_and(|m| m.is_you);
        let own = (members.iter().position(is_you)).and_then(|at| team_of.get(at).copied());
        let player = &mut self.player;
        player.write(&format!("{CONTENTS}.title.sys"), title);
        player.show(&format!("{CONTENTS}.rule"), true);
        player.write(&format!("{CONTENTS}.rule.sys"), rules);
        player.write(&format!("{CONTENTS}.sanka.sys_entry"), "Participants");
        player.write(
            &format!("{CONTENTS}.sanka.sys_nmb"),
            &format!("{count} / {places}"),
        );
        if teams.len() == 2 {
            for team in 0..2 {
                let name = match own == Some(team) {
                    true => "Your Team",
                    false => "Enemy Team",
                };
                player.write(&format!("{CONTENTS}.sys_grp{}.sys", team + 1), name);
            }
        }
        for (i, y) in plates(teams).into_iter().enumerate() {
            let member = members.get(i).and_then(Option::as_ref);
            // Nobody can come to the places after these.
            let empty = format!("{CONTENTS}.blank_{}", i + 1);
            player.show(&empty, member.is_none() && i < places);
            player.put(&empty, [EMPTY_PLATE[0], y + EMPTY_PLATE[1]]);
            let button = format!("{CONTENTS}.btn_{}", i + 1);
            player.show(&button, member.is_some());
            let Some(member) = member else {
                continue;
            };
            let plate = format!("{button}.btnact");
            player.stop_on(&plate, if member.is_you { "on" } else { "off" });
            player.show(&format!("{plate}.icn_you"), member.is_you);
            let is_ally = team_of.get(i).copied() == own;
            for (text, is_shown) in [("sys_plt", is_ally), ("sys_plt_red", !is_ally)] {
                player.show(&format!("{plate}.{text}"), is_shown);
                player.put(&format!("{plate}.{text}"), MEMBER_NAME);
                player.write(&format!("{plate}.{text}.sys_ID"), &member.name);
            }
            player.show(&format!("{plate}.icn_host"), member.is_host);
            let mark = format!("{plate}.ready");
            player.show(&mark, member.is_ready);
            if member.is_ready {
                player.keep(&mark, "start");
            }
        }
    }

    /// For teams of these sizes, of which the first is the player's.
    pub fn change(&mut self, teams: &[usize]) {
        if self.teams == teams {
            return;
        }
        self.teams = teams.to_vec();
        let player = &mut self.player;
        let sizes: Vec<_> = teams.iter().map(usize::to_string).collect();
        player.write(&format!("{CONTENTS}.title.sys"), &sizes.join(" vs "));
        let count: usize = teams.iter().sum();
        player.write(&format!("{CONTENTS}.sanka.sys_entry"), "Fighters");
        player.write(
            &format!("{CONTENTS}.sanka.sys_nmb"),
            &format!("{count} / {PLACES}"),
        );

        let plates = plates(teams);
        let has_headings = teams.len() == 2;
        let first = [0, teams.first().copied().unwrap_or(0)];
        for (i, name) in ["Your Team", "Enemy Team"].into_iter().enumerate() {
            let path = format!("{CONTENTS}.sys_grp{}", i + 1);
            player.show(&path, has_headings);
            if let Some(plate) = plates.get(first[i]).filter(|_| has_headings) {
                player.put(&path, [HEADING[0], plate + HEADING[1]]);
                player.write(&format!("{path}.sys"), name);
            }
        }

        let members = teams.iter().enumerate();
        let mut members = members.flat_map(|(team, &size)| std::iter::repeat_n(team, size));
        for (i, &y) in plates.iter().enumerate().take(PLACES) {
            let member = members.next();
            let empty = format!("{CONTENTS}.blank_{}", i + 1);
            player.show(&empty, member.is_none());
            player.put(&empty, [EMPTY_PLATE[0], y + EMPTY_PLATE[1]]);
            let button = format!("{CONTENTS}.btn_{}", i + 1);
            player.show(&button, member.is_some());
            player.put(&button, [PLATE[0], y]);
            let Some(team) = member else {
                continue;
            };
            let plate = format!("{button}.btnact");
            player.stop_on(&plate, if i == 0 { "on" } else { "off" });
            player.show(&format!("{plate}.icn_you"), i == 0);
            // `ContentSetName`: opponents' names are red.
            let name = match i {
                0 => "Player 1".to_owned(),
                _ => format!("COM {i}"),
            };
            for (text, is_shown) in [("sys_plt", team == 0), ("sys_plt_red", team != 0)] {
                player.show(&format!("{plate}.{text}"), is_shown);
                player.put(&format!("{plate}.{text}"), NAME);
                player.write(&format!("{plate}.{text}.sys_ID"), &name);
            }
            // Two teams have headings, and one alone (a quest's) needs no name.
            for part in ["plt", "sys_P"] {
                player.show(&format!("{plate}.{part}"), teams.len() > 2);
            }
            let team = format!("Team {}", team + 1);
            player.write(&format!("{plate}.sys_P.sys_nmb"), &team);
        }
    }

    /// One 60th of a second.
    pub fn step(&mut self) {
        self.player.step();
    }

    pub fn draw(&self, size: (u32, u32), to: &mut Drawing) {
        self.player.draw(PLACE, Tint::NONE, size, to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_teams_have_the_places_of_the_game() {
        let wanted = [177.0, 218.0, 289.0, 330.0, 371.0, 412.0];
        assert_eq!(plates(&[2, 4]), wanted);
        // The places nobody has follow the last team.
        assert_eq!(plates(&[2, 1]), wanted);
    }

    #[test]
    fn many_teams_are_apart_and_end_at_the_same_place() {
        for teams in [&[2, 2, 2][..], &[1, 1, 1, 3], &[1; 6]] {
            let plates = plates(teams);
            assert_eq!(plates.len(), PLACES);
            assert!((plates[5] - 415.0).abs() < 0.01);
            assert!(plates[teams[0]] - plates[teams[0] - 1] >= STEP + 12.0);
        }
    }
}
