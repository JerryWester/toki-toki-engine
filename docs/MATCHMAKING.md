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

`RUST_LOG=debug` shows more in its log. The log has no addresses of players
otherwise.

## Tell the game where it is

The game asks `127.0.0.1:7777` unless told otherwise. The row **Matchmaking
Server** in the options, under Online Settings, changes that, and the game
remembers it.
`TOKI_SERVER` goes before it. A name works as well as an IP address, and
without a port it is 7777.

To try it on one computer, start the server and two copies of the game, and
choose Quick Match in both. The window in front gets the keyboard and the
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

Players see each other's IP address. Only a relay would hide it.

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
- `toki-app/src/quick_match.rs`: the steps and windows in the app. Both games make
  both fighters from what was sent, also their own, so that they can't differ.

Raise `PROTOCOL` in `message.rs` when the messages to the server change, and
the one in `setup.rs` when those between two players do.

`cargo test -p toki-net --test quick_match` plays two matches in a row over real
UDP and a real server. With the game files:

```sh
TOKI_CPK=orig/data.cpk cargo test --release -p toki-app -- --ignored real_files
```

## Missing

- A relay for pairs that can't connect, if that turns out to happen often.
- Any protection against players who change their game, besides the check of
  created characters. A modified game could also choose the stage of a rematch.
- The browser, which has no UDP sockets.
