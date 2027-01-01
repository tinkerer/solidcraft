#!/usr/bin/env python3
"""Write games/foundry-front/game.json: the skirmish map, the prefabs and the input map.

    python3 games/tools/foundry_front_game.py            # write it
    python3 games/tools/foundry_front_game.py --check    # fail if game.json is stale

The game itself is Rust (crates/game-foundry): the Command object runs the `foundry_front`
behaviour and the camera runs `foundry_camera`. This script lays out the map and gives every
unit and building its `ff_unit` component. A unit prefab carries its bill of materials: the
assembly tree in games/foundry-front/erp/<unit>.json (from its CAD design, see
foundry_front_erp.py), which the game turns into its ERP catalog at load.
"""

import argparse
import json
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
GAME = os.path.join(os.path.dirname(HERE), "foundry-front")
OUT = os.path.join(GAME, "game.json")

PLAYER, ENEMY = "#2f7bf5", "#e0453a"


def quat_z(yaw):
    return [0.0, 0.0, round(math.sin(yaw / 2), 9), round(math.cos(yaw / 2), 9)]


def quat_x(a):
    return [round(math.sin(a / 2), 9), 0.0, 0.0, round(math.cos(a / 2), 9)]


def tf(pos, yaw=0.0, scale=None):
    t = {"translation": [round(v, 4) for v in pos], "rotation": quat_z(yaw)}
    if scale is not None:
        t["scale"] = [scale, scale, scale]
    return t


def cad(design):
    return {"type": "cad_model", "design": f"models/{design}.sc"}


def unit(data):
    return {"type": "custom", "kind": "ff_unit", "data": data}


def erp(name):
    with open(os.path.join(GAME, "erp", f"{name}.json")) as f:
        return json.load(f)


# Stats per kind (the Rust side has the same defaults; these are what the game uses).
STATS = {
    "harvester": {"hp": 400, "radius": 5.0, "speed": 9.0, "capacity_kg": 6000, "load_kg_per_s": 1500},
    "tank": {"hp": 260, "radius": 4.5, "speed": 11.0, "range": 38.0, "damage": 30.0, "reload": 1.6},
    "factory": {"hp": 2400, "radius": 15.0},
    "refinery": {"hp": 1400, "radius": 12.5},
    "power_plant": {"hp": 900, "radius": 15.0, "power_mw": 14.0},
    "node": {"radius": 6.0, "ore_kg": 250000},
}

# Where the pennant stands on each design (metres, the design's own frame).
PENNANT_AT = {
    "harvester": ([-3.0, 1.0, 3.0], 1.0),
    "tank": ([-2.2, 0.9, 1.9], 1.0),
    "factory": ([-11.0, -7.0, 9.0], 3.0),
    "refinery": ([-9.0, -6.0, 6.0], 3.0),
    "power_plant": ([-12.0, -8.0, 8.0], 3.0),
}

# Flat colours for the player's flat renderer until game materials are wired in (the CAD
# appearance is the design's own; these pick a colour per object).
COLOUR = {
    "harvester": "#d99a2b",
    "tank": "#6b7a45",
    "factory": "#8d9096",
    "refinery": "#7d8fa3",
    "power_plant": "#b9b2a5",
    "node": "#38c7a8",
}


def paint(colour):
    return {"type": "material", "id": colour}


DESIGN = {"harvester": "harvester", "tank": "light-tank", "factory": "factory", "refinery": "refinery", "power_plant": "power-plant", "node": "resource-node"}


def prefabs():
    out = []
    for kind, pname, tree in (("harvester", "Harvester", "harvester"), ("tank", "Light tank", "light-tank")):
        at, s = PENNANT_AT[kind]
        data = {"side": "player", "kind": kind, **STATS[kind], "erp": erp(tree)}
        out.append(
            {
                "name": pname,
                "objects": [
                    {"id": 1, "name": pname, "tags": ["unit", kind], "components": [cad(DESIGN[kind]), paint(COLOUR[kind]), unit(data)]},
                    {
                        "id": 2,
                        "name": "Pennant",
                        "parent": 1,
                        "transform": {"translation": at, "scale": [s, s, s]},
                        "components": [cad("pennant"), {"type": "material", "id": PLAYER}],
                    },
                ],
            }
        )
    out.append({"name": "Selection ring", "objects": [{"id": 1, "name": "Selection ring", "components": [cad("ring"), {"type": "material", "id": "#f4e04d"}]}]})
    out.append({"name": "Shell", "objects": [{"id": 1, "name": "Shell", "tags": ["shell"], "components": [cad("shell"), paint("#ffb347")]}]})
    return out


RULES = {
    "start_stock_kg": {"mat-aluminum": 3000, "mat-glass": 300, "mat-rubber": 1200, "mat-steel": 12000},
    "assay_permille": {"mat-aluminum": 180, "mat-glass": 20, "mat-rubber": 80, "mat-steel": 720},
    "material_cost_per_kg": {"mat-aluminum": 3, "mat-glass": 2, "mat-rubber": 2, "mat-steel": 1},
    "credits": 100000,
    "fab_machines": 3,
    "asm_machines": 2,
    "fab_mw": 4.0,
    "asm_mw": 3.0,
    "fab_ms_per_kg": 1,
    "fab_setup_ms": 500,
    "asm_ms_per_component": 600,
    "asm_setup_ms": 1000,
    "scrap_permille": 100,
    "autoplay": False,
    "attack_wave": 4,
    "ai_harvesters": 2,
    "ai_period": 2.0,
    "hud_every": 6,
}

CAMERA_TILT = math.radians(35)  # from straight down, looking north (+Y)
CAMERA_TARGET = [-140.0, 0.0]
CAMERA_HALF_HEIGHT = 55.0
STAND_OFF = 400.0


def scene(name, autoplay=False):
    objs = []
    nid = [0]

    def add(o):
        nid[0] += 1
        o["id"] = nid[0]
        objs.append(o)
        return nid[0]

    fwd = [0.0, math.sin(CAMERA_TILT), -math.cos(CAMERA_TILT)]
    eye = [CAMERA_TARGET[0] - fwd[0] * STAND_OFF, CAMERA_TARGET[1] - fwd[1] * STAND_OFF, -fwd[2] * STAND_OFF]
    add(
        {
            "name": "Command camera",
            "tags": ["rts_camera"],
            "transform": {"translation": [round(v, 4) for v in eye], "rotation": quat_x(CAMERA_TILT)},
            "components": [
                {
                    "type": "camera",
                    "projection": {"orthographic": {"half_height": CAMERA_HALF_HEIGHT}},
                    "near": 1.0,
                    "far": 1500.0,
                    "priority": 10,
                    "clear_color": [0.42, 0.55, 0.68, 1.0],
                },
                {
                    "type": "behaviour",
                    "source": "script",
                    "language": "rust",
                    "entry": "foundry_camera",
                    "properties": {"pan_speed": 60.0, "edge": 0.02, "zoom_min": 25.0, "zoom_max": 170.0, "bounds": [-230, -150, 230, 150]},
                },
            ],
        }
    )
    add(
        {
            "name": "Sun",
            "transform": {"rotation": [0.3535534, 0.1464466, 0.3535534, 0.8535534]},
            "components": [{"type": "light", "kind": "directional", "intensity": 10000.0, "shadows": False}],
        }
    )
    rules = dict(RULES)
    rules["autoplay"] = autoplay
    add(
        {
            "name": "Command",
            "components": [
                {"type": "behaviour", "source": "script", "language": "rust", "entry": "foundry_front", "properties": rules},
                {"type": "custom", "kind": "hud", "data": {"text": "Foundry Front", "box": None}},
            ],
        }
    )
    add({"name": "Ground", "components": [cad("ground"), paint("#56653f")]})

    def place(kind, side, pos, yaw=0.0, scale=None, name=None):
        data = {"side": side, "kind": kind, **STATS[kind]}
        comps = [cad(DESIGN[kind]), paint(COLOUR[kind]), unit(data)]
        oid = add({"name": name or f"{side.title()} {kind.replace('_', ' ')}", "tags": [side, kind], "transform": tf(pos, yaw, scale), "components": comps})
        if kind in PENNANT_AT:
            at, s = PENNANT_AT[kind]
            add(
                {
                    "name": "Pennant",
                    "parent": oid,
                    "transform": {"translation": at, "scale": [s, s, s]},
                    "components": [cad("pennant"), {"type": "material", "id": PLAYER if side == "player" else ENEMY}],
                }
            )
        return oid

    for side, sx in (("player", -1), ("enemy", 1)):
        yaw = 0.0 if side == "player" else math.pi
        place("factory", side, [sx * 165, 0, 0], yaw)
        place("refinery", side, [sx * 170, -sx * 55, 0], yaw)
        place("power_plant", side, [sx * 200, sx * 55, 0], yaw)
        place("harvester", side, [sx * 128, -sx * 42, 0], yaw)
        place("tank", side, [sx * 128, -8, 0], yaw)
        place("tank", side, [sx * 128, 8, 0], yaw)
    for i, (x, y) in enumerate([(-95, -75), (-95, 75), (0, -100), (0, 100), (95, 75), (95, -75)], start=1):
        place("node", "neutral", [x, y, 0], 0.7 * i, 2.5, name=f"Resource node {i}")
    return {"name": name, "settings": {"fixed_dt": 1.0 / 60.0, "ambient": [0.32, 0.33, 0.36]}, "objects": objs}


def game():
    def act(name, pos, neg=None):
        a = {"name": name, "positive": pos}
        if neg:
            a["negative"] = neg
        return a

    return {
        "format": "solidcraft-game/1",
        "name": "Foundry Front",
        "version": "0.1.0",
        "start_scene": "skirmish",
        "input": {
            "actions": [
                act("select", ["mouse:left"]),
                act("order", ["mouse:right"]),
                act("add_select", ["key:LeftShift", "key:RightShift"]),
                act("build_tank", ["key:T"]),
                act("build_harvester", ["key:H"]),
                act("pan_x", ["key:D", "key:Right"], ["key:A", "key:Left"]),
                act("pan_y", ["key:W", "key:Up"], ["key:S", "key:Down"]),
                act("zoom", ["key:E", "key:Equal"], ["key:Q", "key:Minus"]),
                act("zoom_in_step", ["mouse:wheel_up"]),
                act("zoom_out_step", ["mouse:wheel_down"]),
            ]
        },
        "prefabs": prefabs(),
        "scenes": [scene("skirmish"), scene("demo", autoplay=True)],
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    text = json.dumps(game(), indent=1) + "\n"
    if a.check:
        with open(OUT) as f:
            if f.read() != text:
                sys.exit("games/foundry-front/game.json is stale: run python3 games/tools/foundry_front_game.py")
        print("game.json is current")
        return
    with open(OUT, "w") as f:
        f.write(text)
    print(f"wrote {os.path.relpath(OUT)} ({len(text)} bytes)")


if __name__ == "__main__":
    main()
