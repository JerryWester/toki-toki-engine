#!/usr/bin/env bash
# Runs the updater against a local copy of the release, as a player would: with
# an old game beside it, and then once more when there is nothing to do.
# Usage: try-updater.sh FOLDER UPDATER GAME
set -euo pipefail
files=$1 updater=$2 game=$3

site=$(mktemp -d)
player=$(mktemp -d)
cp "$files"/* "$site"
(cd "$site" && sha256sum -- * > SHA256SUMS)
python=$(command -v python3 || command -v python)
"$python" -m http.server 8123 --bind 127.0.0.1 --directory "$site" &
server=$!
trap 'kill $server' EXIT
sleep 2
export TOKI_UPDATE_URL=http://127.0.0.1:8123

# Bytes at the end make it another version of itself that still runs.
cp "$files/$updater" "$player/$updater"
echo old >> "$player/$updater"
chmod +x "$player/$updater"
echo old > "$player/$game"
echo mine > "$player/settings.txt"

"$player/$updater" --no-start | tee "$player/first.txt"
test "$(grep -c 'was updated' "$player/first.txt")" = 2
cmp "$player/$updater" "$files/$updater"
cmp "$player/$game" "$files/${updater/updater/desktop}"
test -x "$player/$game"
"$player/$updater" --no-start | tee "$player/second.txt"
test "$(grep -c 'is up to date' "$player/second.txt")" = 2
test "$(cat "$player/settings.txt")" = mine
if ls "$player" | grep -E '\.(new|old)$'; then exit 1; fi
