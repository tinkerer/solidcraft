#!/usr/bin/env python3
"""Play Brickyard headlessly in the standalone player and check the rules react.

    python3 games/tools/brickyard_check.py --player solidcraft-player --bundle game.scgame

The bundle comes from `solidcraft-cli game build games/brickyard --target web`. The player must
run TypeScript and Logic Graph behaviours (its report lists "scripts" and "logic graphs"). Each
case holds keys for a few frames and checks the events and the HUD text in the JSON report.
Exits 1 on the first failing case.
"""

import argparse
import json
import subprocess
import sys

# (name, player arguments, check(report) -> problem or None)
CASES = [
    (
        "title: the first press starts a game and does not serve",
        ["--frames", "300", "--hold", "key:Space@5..6"],
        lambda r: None
        if r["events"].get("message:ball_served", 0) == 0 and r["hud"].startswith("Score 0   Lives 3   Level 1")
        else "expected no serve and a fresh game",
    ),
    (
        "title: the second press serves; a glass brick breaks and the unmoved paddle loses a ball",
        ["--frames", "300", "--hold", "key:Space@5..6", "--hold", "key:Space@20..21"],
        lambda r: None
        if r["events"].get("message:ball_served", 0) == 1
        and r["events"].get("message:brick_broken", 0) >= 1
        and r["events"].get("message:ball_lost", 0) == 1
        and "Lives 2" in r["hud"]
        and not r["hud"].startswith("Score 0 ")
        else "expected a serve, a broken brick, a lost ball and a score",
    ),
    (
        "level 3: three lost balls end the game; the next press starts again at level 1",
        ["--frames", "3000", "--scene", "level3"]
        + [a for f in (5, 400, 900, 1500) for a in ("--hold", "key:Space@%d..%d" % (f, f + 1))],
        lambda r: None
        if r["events"].get("message:game_over", 0) == 1 and r["hud"].startswith("Score 0   Lives 3   Level 1")
        else "expected game_over and a new game",
    ),
    (
        "A slides the paddle to the left limit",
        ["--frames", "120", "--scene", "level1", "--hold", "key:A@5..100"],
        lambda r: None
        if any(o["name"] == "Paddle" and abs(o["translation"][0] + 0.34) < 1e-6 for o in r["final_objects"])
        else "expected the paddle at x = -0.34",
    ),
]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--player", default="solidcraft-player")
    ap.add_argument("--bundle", required=True)
    args = ap.parse_args()
    failed = 0
    for name, extra, check in CASES:
        out = subprocess.run(
            [args.player, args.bundle, "--headless", *extra], capture_output=True, text=True, timeout=900
        )
        try:
            report = json.loads(out.stdout)
        except json.JSONDecodeError:
            print("FAIL", name, "- no JSON report:", out.stderr[-400:])
            return 1
        problem = None
        systems = report.get("systems", [])
        if "scripts" not in systems or "logic graphs" not in systems:
            problem = "the player runs no scripts or Logic Graphs: %s" % systems
        elif report.get("errors"):
            problem = "behaviour errors: %s" % report["errors"][:3]
        else:
            problem = check(report)
        if problem:
            print("FAIL", name, "-", problem, "| events", report.get("events"), "| hud", repr(report.get("hud")))
            failed += 1
        else:
            print("ok  ", name, "| hud", repr(report.get("hud")))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
