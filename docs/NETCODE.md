# Online play

Online battles use rollback netcode. Each machine runs the whole battle, sends
only its own player's inputs, and guesses those of the others. When a guess was
wrong, it goes back to the last correct tick and plays the ticks since again.
That needs a deterministic sim; the rules are in [DETERMINISM.md](DETERMINISM.md).

This is not how Xenoverse 2 does it (one machine hosts the battle there).

## Try it

For a match against whoever is searching, see
[MATCHMAKING.md](MATCHMAKING.md). This page is about the battle itself and the
direct connection.

In the mode select, choose Battle, Online, Direct Connection. One of you is
player 1 and the other is player 2, and each enters the other's address. An
empty address means a second window on the same computer. Then both choose a
character, which can be a created one, and a stage. The rest goes as in a quick
match without the server ([MATCHMAKING.md](MATCHMAKING.md)), but with the
homebrew options that each has turned on. If the other player leaves or starts
the game again, the next choice waits for them to come back.

Environment variables skip the menus. Then it is always Goku against Vegeta, and
the other side has to use them too:

On one machine, open two terminals. The first window is player 1, the second
player 2:

```powershell
$env:TOKI_PLAYER = "1"; cargo run -p toki-app --bin toki-desktop
$env:TOKI_PLAYER = "2"; cargo run -p toki-app --bin toki-desktop
```

The window in front gets the keyboard and the gamepad. The battle stands still
until both have loaded the stage. The window title shows the ping, and the log
shows when a player connects, leaves or desyncs.

| Variable | Meaning | Default |
| --- | --- | --- |
| `TOKI_PLAYER` | `1` or `2`. Turns online play on | offline |
| `TOKI_PEER` | The other machine: `ip` or `ip:port` | this machine |
| `TOKI_PORT` | UDP port to listen on | 7001 for player 1, 7002 for player 2 |
| `TOKI_INPUT_DELAY` | Frames from press to effect, 0 to 10 | 2 |

Between two machines, set `TOKI_PEER` on both. There is no NAT traversal: over
the internet, forward each machine's UDP port or use a VPN such as Tailscale.
Both players need the same `TOKI_STAGE`, the same build and the same
`data.cpk`. Stages cannot be switched during an online battle.

## How it is built

The session logic is [GGRS](https://github.com/gschup/ggrs), a Rust version of
GGPO. `crates/toki-net` connects it to the sim:

- **`Transport`** moves packets between the two players and may lose or reorder
  them. `UdpTransport` is the native one.
- **`Lobby`** swaps the match setup first. The sim reads things that are not in
  the inputs, so both machines need them: both players' button layouts and
  flick option, the stage, and a random seed made from both sides' numbers. It
  refuses a player with another stage, the same player number, or a build whose
  sim behaves differently (it compares a checksum of two seconds of scripted
  fighting).
- **`Session::advance`** replaces `BattleWorld::step`. It returns `Waiting`
  without a new tick when the other player is more than 8 ticks behind.
- The player who is ahead runs 10% slower until both are level
  (`Session::tick_scale`).
- Every 10 ticks, the machines compare a checksum of a tick that both know all
  inputs for. A mismatch is a desync, and is logged as an error.

The battles of rooms, for two to six players, have a `RoomLobby` and a
`RoomSession` (`room_session.rs`) that work the same way but don't use GGRS. With
three or more, GGRS stops with an error if somebody leaves and the others had not
all heard the same last inputs. Here every input goes to the host, who passes it on and
says after which tick a player is gone. From that tick on, the inputs of that fighter
say so (`PlayerInput::departed`), so all machines remove the fighter or hand it to the
computer in the same tick, and a replay has it too. If the host is gone, a guest
fights on only if nobody else is left.

Guests with a direct way to each other (`mesh.rs`, see [MATCHMAKING.md](MATCHMAKING.md))
send their own inputs there as well, and whatever arrives first counts. The host
still passes on everything, so nothing has to be switched over when a direct way
fails. A guest can then have inputs of somebody who left that the host never got. So
a tick only counts as settled once the host has its inputs too
(`RoomSession::settled`), and until then it can be taken back.

A quest is one of these battles with all players in one team. Its scripts, clock and
enemies are part of `BattleWorld`, so they roll back like everything else, and only
the players' inputs are sent.

The camera yaw is part of the input only because the stick is relative to it.
The session drops it while the stick is neutral, or a turning camera would make
every prediction wrong.

Rolling back 8 ticks costs about 0.2 ms in a release build with the demo
characters.

## Rules for new sim features

- A per-player option that changes the sim (like the flick assist) goes into
  `toki_net::Controls` and its wire format in `setup.rs`. Raise `PROTOCOL`
  there, and `VERSION` in `replay.rs`, which saves the same controls. An option
  that is left out works offline and desyncs online.
- `BattleWorld::player_index` is part of the synced state, so it is 0 on both
  machines. Code that asks "which fighter is mine" for drawing uses
  `BattleWorld::seen_by`.
- After a rollback, things that already happened can turn out not to have.
  Sound, effects and hit messages must allow for that. `toki-audio`'s
  `BattleSound` remembers how far the sounds of the last actions have played.

## Tests

`cargo test -p toki-net` plays scripted fights between two sessions, over a
link with delay, reordering and 20% loss, and over real UDP. `tests/rooms.rs`
does so with four players of whom some leave, with and without direct ways. The result must be
bit-identical to the same inputs played offline.

## Missing

- **Web.** The browser needs a WebRTC transport (`matchbox_socket`) and a
  signaling server where the two players find each other.
- **Different game files.** With the environment variables, two players with
  different (modded) `data.cpk` files connect and then desync; the lobby does not
  compare the files. The menus do.
- Rejoining after a disconnect, spectators.
