# Quick match

Battle, Online, Quick Match finds an opponent through a small server. The
battle itself goes directly between the two players, with the rollback of
[NETCODE.md](NETCODE.md).

1. The player chooses a character and a stage, as offline but without an
   opponent.
2. The game asks the matchmaking server for somebody with the same version.
3. Both players get each other's addresses and connect directly. IPv6 comes
   first, and IPv4 is used where that does not work.
4. They swap their choices. The server's random seed decides whose stage it is.
5. After the match, **Rematch** waits up to 15 seconds for the other player to
   want one too. Then both go back to the character select and stay connected,
   so the next match does without the server. In that case, both players' own
   random numbers make the seed.
6. Without a rematch, one also goes back to the character select, but the next
   match needs the server again.

There are no homebrew options in a quick match.

## Rooms

Battle, Online, **Create Room** opens a room that others can come into, and
**Search Rooms** lists those that are open. The words and the pages are those of
the game's Player Match, for up to six players. A room has the name of its host,
which is **Player Name** in the options, under Online Settings.

The host decides about the room:

- **Team Setup** opens a page for two to six teams of any size. **Preset** at its
  top goes through 1 vs 1, 2 vs 2 and 3 vs 3, and confirming one sets the teams to
  it. The host only sets the sizes. Players choose their own team in the room.
- **Stage Selection**: with Host Pick, only the host chooses a stage. With Random,
  everybody does, and a lot decides whose it is, as in a quick match.
- **Gameplay Policy** is one of the game's seven, such as "Beginners Only". It
  changes nothing in the battle.
- **Created Characters**: Unrestricted ones may have the skills and Super Souls
  that the game gives only to the cast. The other checks stay (see below).
- **Disconnected Fighters**: whether the fighter of a player who leaves during a
  battle is removed, or played on by the computer.
- **Invite-Only Places** are kept for players with the invite code. Such a player
  takes one of these first, and one of the public places once they are gone.
- **Password** hides the room from everybody who searches without it or with
  another one. The server gets a checksum of it, and not the password.

Everybody keeps their own homebrew settings, such as those of stamina breaks. They
only count for their own fighter. A quick match has none.

Each room has an **invite code** of six letters and digits, which its host sees in
the room. Search Rooms with that code finds this room and no other one, also if it
has a password. The code is a new one for each new room.

The list shows six rooms at a time, the oldest first, and looks for new ones
every two seconds. The ping has no limit here, because somebody chose the room.
Rooms that are full or in the middle of a battle are only listed for their
invite code.

In the room, everybody presses **Ready**, which can be taken back until all others
are ready too. It takes two teams with somebody in them, and places that nobody
took are left out of the battle. Then all choose, and after the battle "Back to
Room" leads back. The next battle can begin once the host is back as well.

Somebody who leaves before a battle begins sends the others back to the room. During
a battle, it goes on as long as there are opponents. The host keeps the battle
together, so it ends early if the host leaves. If only one other
player was left then, that one goes on alone. Without its host, the room is gone.

The guests also connect directly with each other. The host knows where each of them
is and introduces them, without the server. Inputs that go directly arrive sooner than
by way of the host, so fewer guesses are wrong. Two guests who can't reach each
other play through the host, and so does a pair whose direct way fails during
a battle. Nobody has to do anything for that, and the log says which ways there are
(`room: direct way to place 2 ...`).

The server has to know rooms for quests. One from before them does not answer the
game's questions about rooms, and the game then says that the server does not answer.
Quick matches work with both. (`toki-matchmaker/src/message.rs`: messages go by their
number, so the ones that rooms had before quests keep their places as `OldHost`,
`OldList` and `OldRooms`, and the new ones come after all others.)

### Rooms for quests

Quests, Online has **Create Room** and **Search Rooms** too. There is no other way
into an online quest, and no quick match for one. The rooms work like those for
battles, with these differences:

- The host chooses the **Parallel Quest** and for how many **Players** it is: three at first,
  as in the game, and two to six.
  Everybody is on the same side, so there are no teams to choose.
- It begins once two players are in the room and all are ready. Places that nobody took stay
  empty in the quest.
- The quest has its own stage, so nobody chooses one.
- When a guest leaves, the quest goes on for the others. For the host, see above. It is lost
  once all that are left are knocked out.
- The search can be for one quest or for any.
- **Quest Scenes**: with Uninterrupted, the cutscenes in which enemies join or power up
  are left out, and the scripts don't wait for the end of a conversation. The game has
  no such setting.
- **Enemy Level Sync**: Off, as at first, leaves the enemies at the levels that the
  quest gives them, with their own computer players. On raises them to the players' level.

Offline, a page with the last two comes after the choice of the quest, with the same
settings at first. "Start Quest" is selected there, so confirming twice starts the quest.
The window of a room and the list say when one of them is on.

**The two kinds never mix.** A search says whether it is for battles or for quests
(`Sought`), and the server compares that before anything else. A room of the other
kind is neither listed nor found with its invite code.

The scripts of the quest run on every machine, as part of the sim. Each player
sees their own rank at the end, as offline, and the best one is saved on their
computer.

## Created characters

A created character goes to the other player with everything that a battle needs:
name, race, voice, body, colours, attribute points, and the clothes, Super Soul
and skills of the chosen preset. These are less than 400 bytes, since both have
the parts and skills themselves in `data.cpk`. The rest of the `.excac` file
stays on its computer: an export of the save editor holds blocks of the player's
save that nobody has identified. The other player can see the character, but
does not get a file of it.

Both games check both characters (`toki-formats/src/character_rules.rs`):

- at most 200 points in an attribute and 600 in all,
- one of the 12 bodies and 15 voices of the creator,
- clothes, an accessory, a Super Soul and skills that this race can have in the
  game, and no skill twice.

In a room with unrestricted created characters, any skill of the right kind and any
Super Soul will do. The creator has no page for those yet. They come with
imported `.excac` files, and are left out of the character everywhere else.

Whoever chooses a character that breaks a rule is told so before the search. If
the other player's game sent one anyway, there is no match. Downloadable content
is not checked, because nobody can tell what the other player owns. The looks are
not either: they change nothing in the battle.

## The cast

A character of the cast goes over with the ids of its nine skills and the number
of its Super Soul. The other game loads those, and not the skill set of the
costume. In the game a player can change these for a mentor, and the same is
planned here; then only the check has to change. For now both games ask whether the
costume comes with that Super Soul, and whether its skills are one of the game's
sets for that costume or the first one (`CharacterRules::allows_cast`).

## Run the server

```sh
cargo run --release -p toki-matchmaker
```

It listens on **UDP** port 7777, over IPv4 and IPv6, on every network of the
machine. A port or addresses with ports after the command change that, and so
does `TOKI_MATCHMAKER`, separated by commas: `toki-matchmaker 7000`, or
`toki-matchmaker 127.0.0.1:7777 [::1]:7777`. It needs no files and no database, and uses
no TCP, so a web server's reverse proxy can't pass it on: the port itself has to
be open for UDP.

With pm2:

```sh
cargo build --release -p toki-matchmaker
pm2 start target/release/toki-matchmaker --interpreter none -- 7777
```

Or without Rust on the server: the [nightly release](https://github.com/JerryWester/toki-toki-engine/releases/tag/nightly)
has `toki-matchmaker-linux-x64`, which runs on any x86-64 Linux after a
`chmod +x`.

`RUST_LOG=debug` shows more in its log. The log has no addresses of players
otherwise.

## Tell the game where it is

The game asks `127.0.0.1:7777` unless told otherwise. The row **Matchmaking
Server** in the options, under Online Settings, changes that, and the game
remembers it.
`TOKI_SERVER` goes before it. A name works as well as an IP address, and
without a port it is 7777.

To try it on one computer, start the server and two copies of the game, and
choose Quick Match in both, or a room in one and the search in the other. The window in front gets the keyboard and the
gamepad.

A server on a player's own computer is only good for that computer and its
local network: it sees the player under an address that nobody else can reach.
For players elsewhere, it belongs on a machine with a public address, with IPv6
if possible.

## Who plays whom

- **Same version.** Both need the same battle code, the same `data.cpk` and the
  same protocol. The game sends one number for all of it (`build_number`).
  The code's part is a checksum of the source files that battles depend on
  (`crates/toki-app/build.rs`), so a change to the documentation keeps nobody
  apart. If only players with other versions are searching, the window says so.
- **Ping.** Two players first try each other out. Above 80 ms they look on,
  and that limit rises by 8 ms for each second of waiting, up to 280 ms. The
  server then brings a pair together again whose ping fits by now.
- **No direct way.** Some pairs of routers let nothing through, mostly with
  IPv4. After 6 seconds both look on, and the server does not match these two
  again during the same search. There is no relay.

Players see each other's IP address, in a room those of everybody in it. Only a
relay would hide it.

## How it is built

- `crates/toki-matchmaker`: the server and its messages. `server.rs` has
  neither sockets nor a clock, so its tests decide what time it is. An address
  only counts once it has sent back a cookie, so nobody can have the server or
  other players send packets to somebody else.
- `toki_net::Search`: asks the server and finds a way to the opponent. Both send
  to every address of the other at the same time, which opens their routers.
  Player 1 picks the way.
- `toki_net::Connection`: lasts from there until one leaves. Both repeat their
  state ten times a second (round, choice, wish for a rematch), so a lost packet
  does no harm. The packets of a match carry the round, which keeps those of the
  last one out of the next.
- `toki_net::RoomSearch`: the list of rooms.
- `toki_net::Party`: the players of a room (`party.rs`). Each guest has a connection
  to the host. The host says how it stands (settings, members, teams, what
  goes on), and a guest what it wants. The host announces the room again after each
  guest, under a number that stays the same.
- `mesh.rs` in `toki-net`: the direct ways between guests. Each pair gets a secret from
  the host, tries all addresses for 6 seconds, and then keeps those that have worked
  open. A way counts while its last answer is less than 2 seconds old.
- `toki_net::RoomSession`: the battle of a room ([NETCODE.md](NETCODE.md)).
- `toki-app/src/rooms.rs`: the pages of the list and the room.
  `toki-render/src/room_list.rs` and `team_panel.rs` draw them with the game's
  `SEARCH_LIST.iggy` and `ROOM.iggy`.
- `toki-app/src/quick_match.rs`: the steps and windows in the app, and
  `room_visit.rs` those of a room. All games make all fighters from what was sent,
  also their own, so that they can't differ.

Raise `PROTOCOL` in `message.rs` when the messages to the server change, and
the one in `setup.rs` when those between two players do.

`cargo test -p toki-net --test quick_match` plays two matches in a row over real
UDP and a real server. With the game files:

```sh
TOKI_CPK=orig/data.cpk cargo test --release -p toki-app -- --ignored real_files
```

## Missing

- Two players at one computer.
- Another host in the place of one who leaves.
- The other settings of the game's rooms: battle time and items, which the engine
  does not have yet.
- A relay for pairs that can't connect, if that turns out to happen often.
- Any protection against players who change their game, besides the check of
  created characters. A modified game could also choose the stage of a rematch.
- The browser, which has no UDP sockets.
