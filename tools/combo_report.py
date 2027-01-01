#!/usr/bin/env python3
"""Sums up the files that toki-combo-sweep writes: combo_report.py SWEEP.tsv... > report.md"""
import re
import sys
from collections import OrderedDict
from pathlib import Path

STAGES = {"BFsei": "flat", "BFtok": "high"}
# The combos that players use most. The game would hardly drop these.
MAIN = ["9L", "5H", "5L3H", "L2H", "HLHLH"]
KNOWN = Path(__file__).with_name("combo_known_misses.tsv")


def runs(s):
    s = s.strip("*")
    return [c for n, c in re.findall(r"(\d*)(\D)", s) for _ in range(int(n or 1))]


def name(presses):
    return re.sub(r"(.)\1+", lambda m: f"{len(m[0])}{m[1]}", "".join(presses))


def is_main(string):
    return any(runs(m)[: len(runs(string))] == runs(string) for m in MAIN)


def known_misses():
    rows = [line.split("\t") for line in KNOWN.read_text(encoding="utf-8").splitlines() if line[:1] != "#"]
    return [(code, action, stages.split(","), "".join(runs(ending)), why) for code, action, stages, ending, why in rows]


def where(stages, played):
    if len(played) > 1 and stages == played:
        return "both stages"
    return " and ".join(f"{STAGES.get(s, s)} stage" for s in sorted(stages))


def main():
    who, fails, waits, parts, unplayed = OrderedDict(), OrderedDict(), OrderedDict(), OrderedDict(), []
    played, known, chance, near = set(), OrderedDict(), OrderedDict(), OrderedDict()
    misses = known_misses()
    for path in sys.argv[1:]:
        for line in open(path, encoding="utf-8"):
            row = line.rstrip("\n").split("\t")
            code, label, stage, _, string, verdict, faults, delays, hits, _, start = row
            if code == "code":
                continue
            who[code] = f"{label} ({code})"
            if verdict == "NOT-PLAYED":
                unplayed.append(f"{who[code]}: {faults}")
                continue
            played.add(stage)
            near.setdefault(code, OrderedDict()).setdefault((float(start), runs(string)[0]), set()).add(stage)
            if verdict in ("FAIL", "chance"):
                kind, at, action = re.search(r"(MISS|DROP|NO-HITBOX)\D*(\d+) \(., action ([\d>]+)", faults).groups()
                key = "misses" if kind != "DROP" else "comes after the target got free"
                cut = name(runs(string)[: int(at)])
                as_known = [
                    why
                    for who_, action_, stages, ending, why in misses
                    if who_ in (code, code.split("-")[0])
                    and action_ == action.split(">")[-1]
                    and STAGES.get(stage) in stages
                    and "".join(runs(cut)).endswith(ending)
                ]
                if as_known:
                    e = known.setdefault(code, OrderedDict()).setdefault(as_known[0], OrderedDict())
                elif verdict == "chance":
                    e = chance.setdefault(code, OrderedDict()).setdefault((key, action), OrderedDict())
                else:
                    e = fails.setdefault(code, OrderedDict()).setdefault((key, action), OrderedDict())
                e.setdefault(cut, set()).add(stage)
            elif verdict == "timing":
                for i, d in enumerate(delays.split(",")):
                    if d != "0":
                        cut = name(runs(string)[: i + 1])
                        old = waits.setdefault(code, OrderedDict()).setdefault(cut, [set(), 0])
                        old[0].add(stage)
                        old[1] = max(old[1], int(d))
                        break
            if verdict == "ok":
                for i, attack in enumerate(re.findall(r"\[([^\]]*)\]", hits)):
                    for action in attack.split(">"):
                        number, _, counts = action.partition(":")
                        swings = [c for c in counts.split("+") if "shots" not in c]
                        if "0" in swings and any(c not in "0-" for c in swings):
                            e = parts.setdefault(code, OrderedDict()).setdefault(number, [counts, OrderedDict()])
                            e[1].setdefault(name(runs(string)[: i + 1]), set()).add(stage)

    def order(strings):
        return sorted(strings, key=lambda s: (len(runs(s)), s))

    def listing(strings):
        groups = OrderedDict()
        for s in order(strings):
            groups.setdefault(where(strings[s], played), []).append(s)
        return "; ".join(f"{', '.join(v)} ({k})" for k, v in groups.items())

    def section(title, about, table, wanted):
        print(f"## {title}\n\n{about}\n")
        for code, kinds in sorted(table.items(), key=lambda x: who[x[0]]):
            kinds = {k: {s: v for s, v in strings.items() if wanted(s)} for k, strings in kinds.items()}
            lines = [(k, strings) for k, strings in kinds.items() if strings]
            if lines:
                print(f"**{who[code]}**\n")
            for (kind, action), strings in lines:
                print(f"- The last attack (action {action}) {kind}: {listing(strings)}")
            if lines:
                print()

    cuts = {code: [s for strings in kinds.values() for s in strings] for code, kinds in fails.items()}
    main_ones = [code for code, strings in cuts.items() if any(is_main(s) for s in strings)]
    print(f"# Combo sweep\n\n{len(who)} characters played, {len(fails)} with strings that fail.")
    print(f"For {len(main_ones)} of them that includes a main combo.")
    print("Strings are written up to the attack that fails. L is light, H is heavy.\n")
    combos = ", ".join(MAIN)
    about = f"These fail with any timing on the way through {combos}, so they are more likely to be mistakes of the engine."
    section("Main combos that fail", about, fails, is_main)
    section("Other strings that fail", "Also with any timing.", fails, lambda s: not is_main(s))
    about = "They fail or work by how the target happens to stagger or fall. Main combos are in bold."
    bold = {
        code: {k: {f"**{s}**" if is_main(s) else s: v for s, v in strings.items()} for k, strings in kinds.items()}
        for code, kinds in chance.items()
    }
    section("Strings that fail by chance", about, bold, lambda s: True)
    print("## Strings that fail when the last button is pressed as early as possible\n")
    for code, strings in sorted(waits.items(), key=lambda x: who[x[0]]):
        flat = {s: v[0] for s, v in strings.items()}
        print(f"- **{who[code]}** (wait up to {max(v[1] for v in strings.values())} frames longer): {listing(flat)}")
    print("\n## Attacks of several hits that lose some of them, in strings that otherwise work\n")
    for code, actions in sorted(parts.items(), key=lambda x: who[x[0]]):
        for action, (counts, strings) in actions.items():
            print(f"- **{who[code]}**, action {action} (hits {counts}): {listing(strings)}")
    print("\n## Misses that the real game has too\n\nThese are in `tools/combo_known_misses.tsv`, and not counted above.\n")
    for code, reasons in sorted(known.items(), key=lambda x: who[x[0]]):
        for why, strings in reasons.items():
            print(f"- **{who[code]}**: {listing(strings)}: {why}")
    usual = max(d for starts in near.values() for d, _ in starts)
    closer = [
        f"- **{who[code]}**: {'light' if button == 'L' else 'heavy'} from {d:g} m ({where(stages, played)})"
        for code, starts in sorted(near.items(), key=lambda x: who[x[0]])
        for (d, button), stages in starts.items()
        if d < usual
    ]
    if closer:
        print(f"\n## First attacks that do not reach from {usual:g} m\n\nTheir strings started closer.\n")
        print("\n".join(closer))
    if unplayed:
        print("\n## Not played\n")
        print("\n".join(f"- {u}" for u in unplayed))


main()
