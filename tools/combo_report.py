#!/usr/bin/env python3
"""Sums up the files that toki-combo-sweep writes: combo_report.py SWEEP.tsv... > report.md"""
import re
import sys
from collections import OrderedDict

STAGES = {"BFsei": "flat", "BFtok": "high"}


def runs(s):
    return [c for n, c in re.findall(r"(\d*)(\D)", s) for _ in range(int(n or 1))]


def name(presses):
    return re.sub(r"(.)\1+", lambda m: f"{len(m[0])}{m[1]}", "".join(presses))


def where(stages, played):
    if len(played) > 1 and stages == played:
        return "both stages"
    return " and ".join(f"{STAGES.get(s, s)} stage" for s in sorted(stages))


def main():
    who, fails, waits, parts, unplayed = OrderedDict(), OrderedDict(), OrderedDict(), OrderedDict(), []
    played = set()
    for path in sys.argv[1:]:
        for line in open(path, encoding="utf-8"):
            row = line.rstrip("\n").split("\t")
            code, label, stage, _, string, verdict, faults, delays, hits, _ = row
            if code == "code":
                continue
            who[code] = f"{label} ({code})"
            if verdict == "NOT-PLAYED":
                unplayed.append(f"{who[code]}: {faults}")
                continue
            played.add(stage)
            if verdict == "FAIL":
                kind, at, action = re.search(r"(MISS|DROP|NO-HITBOX)\D*(\d+) \(., action ([\d>]+)", faults).groups()
                key = "misses" if kind != "DROP" else "comes after the target got free"
                cut = name(runs(string)[: int(at)])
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

    print(f"# Combo sweep\n\n{len(who)} characters played, {len(fails)} with strings that fail.")
    print("Strings are written up to the attack that fails. L is light, H is heavy.\n\n## Strings that fail with any timing\n")
    for code, kinds in sorted(fails.items(), key=lambda x: who[x[0]]):
        print(f"**{who[code]}**\n")
        for (kind, action), strings in kinds.items():
            print(f"- The last attack (action {action}) {kind}: {listing(strings)}")
        print()
    print("## Strings that fail when the last button is pressed as early as possible\n")
    for code, strings in sorted(waits.items(), key=lambda x: who[x[0]]):
        flat = {s: v[0] for s, v in strings.items()}
        print(f"- **{who[code]}** (wait up to {max(v[1] for v in strings.values())} frames longer): {listing(flat)}")
    print("\n## Attacks of several hits that lose some of them, in strings that otherwise work\n")
    for code, actions in sorted(parts.items(), key=lambda x: who[x[0]]):
        for action, (counts, strings) in actions.items():
            print(f"- **{who[code]}**, action {action} (hits {counts}): {listing(strings)}")
    if unplayed:
        print("\n## Not played\n")
        print("\n".join(f"- {u}" for u in unplayed))


main()
