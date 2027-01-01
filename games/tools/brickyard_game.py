#!/usr/bin/env python3
"""Write Brickyard's game files: game.json, the Logic Graphs and the game materials.

    python3 games/tools/brickyard_game.py          # rewrite games/brickyard/{game.json,graphs,materials}
    python3 games/tools/brickyard_game.py --check  # fail if the files on disk differ from what it writes

The CAD comes from games/tools/brickyard.py (games/brickyard/models); the TypeScript rules are
written by hand in games/brickyard/scripts. Everything is in metres (the designs are in mm and
game-core divides by 1000 when it places them). +Z is up, the arena lies on the XY plane and the
paddle plays along its open -Y side.
"""

import argparse
import json
import math
import os
import sys

ROOT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "brickyard")

# ---------------------------------------------------------------------------------------------
# Numbers the scripts and graphs share (keep in step with scripts/ball.ts and scripts/rules.ts).
ARENA_HALF_X = 0.4  # inside of the side walls
ARENA_TOP_Y = 0.5  # inside of the back wall
PADDLE_Y = -0.42
PADDLE_HALF = 0.06
BALL_R = 0.008
BRICK_HALF = [0.03, 0.012]
COLS = 10
COL_STEP = 0.068
ROW_STEP = 0.034
TOP_ROW_Y = 0.40

# Brick kinds: the CAD design decides the material (Concrete, Steel, Glass), which decides how
# it looks (the game material of the same CAD material) and how many hits it takes.
BRICKS = {
    "c": {"prefab": "Clay brick", "design": "models/brick.sc", "material": "clay-brick", "hits": 2, "points": 20, "shards": 0, "sound": "clay"},
    "s": {"prefab": "Steel brick", "design": "models/brick-steel.sc", "material": "steel-brick", "hits": 3, "points": 50, "shards": 0, "sound": "steel"},
    "g": {"prefab": "Glass brick", "design": "models/brick-glass.sc", "material": "glass-brick", "hits": 1, "points": 10, "shards": 5, "sound": "glass"},
}

# Sounds: procedural descriptions (crates/game-audio synth kinds), written to sounds/*.synth.json.
# No recorded samples: each is made from these numbers when the game loads. A brick's material
# decides how it sounds when the ball strikes it (`<sound>-hit`) and when it breaks
# (`<sound>-break`): fired clay thuds, steel rings, glass clinks and then shatters.
SOUNDS = {
    "wall": {"synth": "click", "freq": 1700, "seconds": 0.025, "gain": 0.45},
    "paddle": {"synth": "impact", "hardness": 0.75, "size": 0.12, "ring": 0.18, "gain": 0.7},
    "clay-hit": {"synth": "impact", "hardness": 0.25, "size": 0.07, "ring": 0.05, "gain": 0.7},
    "clay-break": {"synth": "impact", "hardness": 0.15, "size": 0.35, "ring": 0.02, "seed": 3, "gain": 0.85},
    "steel-hit": {"synth": "impact", "hardness": 0.95, "size": 0.07, "ring": 0.75, "gain": 0.6},
    "steel-break": {"synth": "impact", "hardness": 1.0, "size": 0.12, "ring": 1.0, "seed": 5, "gain": 0.8},
    "glass-hit": {"synth": "impact", "hardness": 1.0, "size": 0.03, "ring": 0.45, "gain": 0.55},
    "glass-break": {"synth": "shatter", "size": 0.06, "shards": 28, "seconds": 0.9, "gain": 0.8},
    "serve": {"synth": "tone", "freq": 880, "seconds": 0.07, "wave": 3, "gain": 0.4},
    "lost": {"synth": "tone", "freq": 196, "seconds": 0.45, "wave": 2, "release": 0.3, "gain": 0.45},
    "level": {"synth": "tone", "freq": 1320, "seconds": 0.25, "wave": 0, "release": 0.2, "gain": 0.45},
}


def sound(name):
    return f"sounds/{name}.synth.json"


# Level layouts, top row first; "." is a gap.
LAYOUTS = {
    1: [
        "gggggggggg",
        "cccccccccc",
        "cccccccccc",
        "gggggggggg",
    ],
    2: [
        "gsgsgsgsgs",
        "cccccccccc",
        "c.gggggg.c",
        "cccccccccc",
        "sgsgsgsgsg",
    ],
    3: [
        "ssssssssss",
        "sggggggggs",
        "sgccccccgs",
        "sgc.ss.cgs",
        "sgccccccgs",
        "sggggggggs",
    ],
}

SEGMENTS = {  # seven-segment bars: offset in the digit (metres, before the digit's scale) and turn
    "a": ([0.0, 0.04], 0.0),
    "b": ([0.02, 0.02], math.pi / 2),
    "c": ([0.02, -0.02], math.pi / 2),
    "d": ([0.0, -0.04], 0.0),
    "e": ([-0.02, -0.02], math.pi / 2),
    "f": ([-0.02, 0.02], math.pi / 2),
    "g": ([0.0, 0.0], 0.0),
}
DIGIT_SEGMENTS = ["abcdef", "bc", "abdeg", "abcdg", "bcfg", "acdfg", "acdefg", "abc", "abcdefg", "abcdfg"]


def rnd(v):
    if isinstance(v, list):
        return [rnd(x) for x in v]
    return round(v, 6)


def quat_z(angle):
    return rnd([0.0, 0.0, math.sin(angle / 2), math.cos(angle / 2)])


def quat_axis(axis, angle):
    n = math.sqrt(sum(a * a for a in axis))
    s = math.sin(angle / 2) / n
    return rnd([axis[0] * s, axis[1] * s, axis[2] * s, math.cos(angle / 2)])


def tf(t=(0, 0, 0), rot=None, scale=None):
    out = {"translation": rnd(list(t))}
    if rot is not None:
        out["rotation"] = rot
    if scale is not None:
        out["scale"] = rnd([scale] * 3 if isinstance(scale, (int, float)) else list(scale))
    return out


def cad(design):
    return {"type": "cad_model", "design": design}


def mat(mid):
    return {"type": "material", "id": mid}


def ts(entry, **props):
    return {"type": "behaviour", "source": "script", "language": "type_script", "entry": f"scripts/{entry}.ts", "properties": props}


def graph(name, **props):
    return {"type": "behaviour", "source": "graph", "graph": name, "properties": props}


def link(prefab, objects=None):
    data = {"prefab": prefab}
    if objects is not None:
        data["objects"] = objects
    return {"type": "custom", "kind": "prefab_instance", "data": data}


def brick_components(kind):
    b = BRICKS[kind]
    return [
        cad(b["design"]),
        mat(b["material"]),
        {"type": "collider", "shape": {"shape": "from_cad"}},
        {"type": "rigid_body", "kind": "static"},
        # Heard from where the brick sits, panned across the table.
        {"type": "audio_source", "clip": sound(b["sound"] + "-hit"), "spatial": True, "min_distance": 1.5, "max_distance": 20.0},
        graph("brick", hits=b["hits"], points=b["points"], shards=b["shards"], struck=0, break_sound=sound(b["sound"] + "-break")),
    ]


def brick_positions(level):
    rows = LAYOUTS[level]
    for r, row in enumerate(rows):
        for c, k in enumerate(row):
            if k == ".":
                continue
            yield k, [(c - (COLS - 1) / 2) * COL_STEP, TOP_ROW_Y - r * ROW_STEP, 0.0], r, c


# ---------------------------------------------------------------------------------------------
# Prefabs


def prefabs():
    out = []
    for k, b in BRICKS.items():
        out.append({"name": b["prefab"], "objects": [{"id": 1, "name": b["prefab"], "tags": ["brick", b["material"]], "components": brick_components(k)}]})
    out.append(
        {
            "name": "Paddle",
            "objects": [
                {
                    "id": 1,
                    "name": "Paddle",
                    "tags": ["paddle"],
                    "components": [
                        cad("models/paddle.sc"),
                        mat("paddle-aluminium"),
                        {"type": "collider", "shape": {"shape": "from_cad"}},
                        {"type": "rigid_body", "kind": "kinematic"},
                        graph("paddle", speed=0.9, limit=ARENA_HALF_X - PADDLE_HALF, pointer_span=1.4),
                    ],
                }
            ],
        }
    )
    out.append(
        {
            "name": "Ball",
            "objects": [
                {
                    "id": 1,
                    "name": "Ball",
                    "tags": ["ball"],
                    "components": [
                        cad("models/ball.sc"),
                        mat("ball-bearing"),
                        {"type": "collider", "shape": {"shape": "sphere", "radius": BALL_R}, "restitution": 1.0, "friction": 0.0},
                        {"type": "rigid_body", "kind": "kinematic"},
                        {"type": "audio_source", "clip": sound("wall"), "spatial": True, "min_distance": 1.5, "max_distance": 20.0},
                        ts("ball", speed=0.6, radius=BALL_R, wall_sound=sound("wall"), paddle_sound=sound("paddle"), serve_sound=sound("serve")),
                    ],
                }
            ],
        }
    )
    out.append(
        {
            "name": "Glass shard",
            "objects": [
                {
                    "id": 1,
                    "name": "Glass shard",
                    "tags": ["shard"],
                    "components": [cad("models/glass-shard.sc"), mat("glass-shard"), ts("shard", life=0.9)],
                }
            ],
        }
    )
    for level in LAYOUTS:
        objs = [{"id": 1, "name": f"Layout {level}", "tags": ["layout"]}]
        for i, (k, pos, r, c) in enumerate(brick_positions(level)):
            objs.append(
                {
                    "id": i + 2,
                    "name": f"{BRICKS[k]['prefab']} {r + 1}-{c + 1}",
                    "parent": 1,
                    "transform": tf(pos),
                    "components": [link(BRICKS[k]["prefab"])],
                }
            )
        out.append({"name": f"Layout {level}", "objects": objs})
    return out


# ---------------------------------------------------------------------------------------------
# Scenes


class SceneBuilder:
    def __init__(self, name):
        self.name = name
        self.objects = []
        self.next = 1

    def add(self, name, transform=None, components=(), tags=(), parent=None, prefab=None):
        oid = self.next
        self.next += 1
        o = {"id": oid, "name": name}
        if parent is not None:
            o["parent"] = parent
        if transform is not None:
            o["transform"] = transform
        if tags:
            o["tags"] = list(tags)
        if prefab is not None:
            o["prefab"] = prefab
        o["components"] = list(components)
        self.objects.append(o)
        return oid

    def instance(self, prefab_name, name, transform, components, tags, parent=None):
        """A one-object prefab placed in the scene, linked to its prefab."""
        oid = self.next
        return self.add(name, transform, [link(prefab_name, {"1": oid})] + components, tags, parent, prefab_name)

    def digit(self, label, at, scale, lit="", tags=("digit",)):
        """A seven-segment digit of CAD bars; the rules light its segments by material."""
        root = self.add(f"{label}", tf(at, scale=scale), tags=list(tags))
        for seg, (off, turn) in SEGMENTS.items():
            self.add(
                f"{label} {seg}",
                tf([off[0], off[1], 0.0], quat_z(turn) if turn else None),
                [cad("models/segment.sc"), mat("segment-lit" if seg in lit else "segment-dark")],
                ["segment"],
                parent=root,
            )
        return root

    def to_json(self):
        return {"name": self.name, "settings": {"gravity": [0.0, 0.0, -9.81], "fixed_dt": rnd(1 / 60), "ambient": [0.28, 0.28, 0.32]}, "objects": self.objects}


def base_scene(name, rules_props, score_lit=True):
    s = SceneBuilder(name)
    # The camera looks down the table from behind the paddle, tilted 0.656 rad about X.
    s.add(
        "Camera",
        tf([0.0, -0.75, 1.0], quat_axis([1, 0, 0], 0.656)),
        [{"type": "camera", "projection": {"perspective": {"fov_y": 0.9}}, "near": 0.05, "far": 50.0, "priority": 1, "clear_color": [0.06, 0.07, 0.09, 1.0]}],
    )
    s.add("Sun", tf([0.0, 0.0, 2.0], quat_axis([1, 0.4, 0], 0.5)), [{"type": "light", "kind": "directional", "intensity": 20000.0, "shadows": True}])
    s.add("Arena", tf(), [cad("models/arena.sc"), mat("concrete-floor"), {"type": "collider", "shape": {"shape": "from_cad"}}, {"type": "rigid_body", "kind": "static"}], ["arena"])
    s.instance("Paddle", "Paddle", tf([0.0, PADDLE_Y, 0.0]), prefab_components("Paddle"), ["paddle"])
    s.instance("Ball", "Ball", tf([0.0, PADDLE_Y + 0.03, BALL_R + 0.002]), prefab_components("Ball"), ["ball"])
    s.add("Rules", tf(), [ts("rules", **rules_props)], ["rules"])
    # Score (four digits, left), lives (three balls, right) and level (one digit, right).
    for i in range(4):
        s.digit(f"Score {i}", [-0.56 - i * 0.12, 0.1, 0.0], 2.0, DIGIT_SEGMENTS[0] if score_lit else "")
    for i in range(3):
        s.add(f"Life {i + 1}", tf([0.6 + i * 0.09, 0.1, 0.02], scale=2.5), [cad("models/ball.sc"), mat("ball-bearing")], ["life"])
    s.digit("Level 0", [0.78, 0.32, 0.0], 2.0, DIGIT_SEGMENTS[rules_props.get("level", 1)])
    return s


_PREFAB_CACHE = {}


def prefab_components(name):
    if not _PREFAB_CACHE:
        for p in prefabs():
            _PREFAB_CACHE[p["name"]] = p["objects"][0].get("components", [])
    return json.loads(json.dumps(_PREFAB_CACHE[name]))


def level_scene(level):
    s = base_scene(f"level{level}", {"level": level, "mode": "play", "lives": 3})
    root = s.add(f"Layout {level}", tf(), tags=["layout"])
    for k, pos, r, c in brick_positions(level):
        prefab = BRICKS[k]["prefab"]
        s.instance(prefab, f"{prefab} {r + 1}-{c + 1}", tf(pos), prefab_components(prefab), ["brick", BRICKS[k]["material"]], parent=root)
    return s.to_json()


def title_scene():
    s = base_scene("title", {"level": 1, "mode": "title", "lives": 3})
    # The legend: one brick of each kind, with the hits it takes written under it.
    for i, k in enumerate(["c", "s", "g"]):
        b = BRICKS[k]
        x = (i - 1) * 0.22
        s.add(f"Legend {b['prefab']}", tf([x, 0.3, 0.0], scale=1.6), [cad(b["design"]), mat(b["material"])], ["legend"])
        s.digit(f"Legend hits {i}", [x, 0.16, 0.0], 1.4, DIGIT_SEGMENTS[b["hits"]], tags=("digit", "legend"))
    return s.to_json()


def game():
    return {
        "format": "solidcraft-game/1",
        "name": "Brickyard",
        "version": "0.1.0",
        "start_scene": "title",
        "input": {
            "actions": [
                {"name": "move", "positive": ["key:Right", "key:D", "axis:pad_left_x"], "negative": ["key:Left", "key:A"]},
                {"name": "launch", "positive": ["key:Space", "mouse:left", "pad:south"]},
                {"name": "aim", "positive": ["pointer:x"]},
            ]
        },
        "prefabs": prefabs(),
        "scenes": [title_scene()] + [level_scene(n) for n in LAYOUTS],
    }


# ---------------------------------------------------------------------------------------------
# Logic Graphs (solidcraft-logic/1)


class G:
    def __init__(self, name):
        self.g = {"format": "solidcraft-logic/1", "name": name, "nodes": [], "links": [], "variables": []}
        self.n = 0

    def var(self, name, ty, default):
        self.g["variables"].append({"name": name, "type": ty, "default": default})

    def node(self, kind, x, y, comment="", **values):
        self.n += 1
        node = {"id": self.n, "kind": kind, "position": [x, y]}
        if values:
            node["values"] = values
        if comment:
            node["comment"] = comment
        self.g["nodes"].append(node)
        return self.n

    def link(self, a, ap, b, bp):
        self.g["links"].append({"from": {"node": a, "pin": ap}, "to": {"node": b, "pin": bp}})


def num(v):
    return {"number": v}


def text(v):
    return {"text": v}


def brick_graph():
    """A brick counts the hits the ball reports (its `struck` property) against its `hits`.

    At zero it breaks once: a glass brick throws `shards` pieces, then the brick tells the rules
    `brick_broken` with its points, plays its `break_sound` where it stood and removes itself.
    A hit it survives plays its own audio source (the material's hit sound).
    """
    g = G("brick")
    g.var("hits", "number", num(1))
    g.var("points", "number", num(10))
    g.var("shards", "number", num(0))
    g.var("break_sound", "text", text(sound("clay-break")))
    step = g.node("event.step", 0, 0, "Each step: has the ball reported a hit?")
    struck = g.node("object.get_property", 0, 160, name=text("struck"))
    any_hit = g.node("maths.compare", 220, 160, test=text(">"), b=num(0))
    g.link(struck, "value", any_hit, "a")
    hit = g.node("flow.branch", 220, 0)
    g.link(step, "then", hit, "in")
    g.link(any_hit, "result", hit, "condition")
    hits = g.node("variable.get", 440, 160, name=text("hits"))
    left = g.node("maths.subtract", 640, 160)
    g.link(hits, "value", left, "a")
    g.link(struck, "value", left, "b")
    set_hits = g.node("variable.set", 440, 0, "Take the hits off", name=text("hits"))
    g.link(hit, "yes", set_hits, "in")
    g.link(left, "result", set_hits, "value")
    clear = g.node("object.set_property", 660, 0, "The hits are counted", name=text("struck"), value=num(0))
    g.link(set_hits, "then", clear, "in")
    dead = g.node("maths.compare", 880, 160, test=text("<="), b=num(0))
    g.link(set_hits, "value", dead, "a")
    broken = g.node("flow.branch", 880, 0)
    g.link(clear, "then", broken, "in")
    g.link(dead, "result", broken, "condition")
    dented = g.node("message.send", 1100, 200, "Still standing: tell the rules", name=text("brick_dented"))
    g.link(broken, "no", dented, "in")
    g.link(set_hits, "value", dented, "data")
    clunk = g.node("audio.play", 1320, 200, "Its material's hit sound (the brick's audio source)")
    g.link(dented, "then", clunk, "in")
    once = g.node("flow.do_once", 1100, 0)
    g.link(broken, "yes", once, "in")
    # Glass: scatter shards around the brick's place, each turned at random.
    shards = g.node("variable.get", 1100, -200, name=text("shards"))
    repeat = g.node("flow.repeat", 1320, 0, "Glass shatters into pieces")
    g.link(once, "then", repeat, "in")
    g.link(shards, "value", repeat, "count")
    where = g.node("object.get_transform", 1320, -360)
    dx = g.node("maths.random", 1320, -200, min=num(-0.025), max=num(0.025))
    dy = g.node("maths.random", 1320, -120, min=num(-0.01), max=num(0.01))
    offset = g.node("vector.make", 1540, -200, z=num(0.012))
    g.link(dx, "result", offset, "x")
    g.link(dy, "result", offset, "y")
    at = g.node("vector.add", 1760, -280)
    g.link(where, "world_position", at, "a")
    g.link(offset, "vector", at, "b")
    turn = g.node("maths.random", 1540, -60, min=num(0), max=num(6.283))
    rot = g.node("vector.make", 1760, -60)
    g.link(turn, "result", rot, "z")
    spawn = g.node("object.spawn", 1980, 0, prefab=text("Glass shard"))
    g.link(repeat, "each", spawn, "in")
    g.link(at, "result", spawn, "position")
    g.link(rot, "vector", spawn, "rotation")
    points = g.node("variable.get", 1980, 200, name=text("points"))
    tell = g.node("message.send", 2200, 0, "Score it", name=text("brick_broken"))
    g.link(repeat, "done", tell, "in")
    g.link(points, "value", tell, "data")
    break_sound = g.node("variable.get", 2200, 200, name=text("break_sound"))
    crash = g.node("audio.play_at", 2420, 0, "Breaks: glass shatters, steel rings, clay crumbles")
    g.link(tell, "then", crash, "in")
    g.link(break_sound, "value", crash, "clip")
    g.link(where, "world_position", crash, "position")
    gone = g.node("object.despawn", 2640, 0)
    g.link(crash, "then", gone, "in")
    return g.g


def paddle_graph():
    """The paddle slides along X by the `move` action (arrows, A/D, stick) or follows the pointer
    (`aim`), and stays inside the arena (`limit`)."""
    g = G("paddle")
    g.var("speed", "number", num(0.9))
    g.var("limit", "number", num(0.34))
    g.var("pointer_span", "number", num(1.4))
    g.var("last_pointer", "number", num(-1))
    step = g.node("event.step", 0, 0, "Each step: keys first, then the pointer")
    move = g.node("input.action", 0, 200, action=text("move"))
    speed = g.node("variable.get", 0, 300, name=text("speed"))
    v = g.node("maths.multiply", 220, 200)
    g.link(move, "value", v, "a")
    g.link(speed, "value", v, "b")
    dx = g.node("maths.multiply", 440, 200)
    g.link(v, "result", dx, "a")
    g.link(step, "dt", dx, "b")
    off = g.node("vector.make", 660, 200)
    g.link(dx, "result", off, "x")
    slide = g.node("object.move", 220, 0)
    g.link(step, "then", slide, "in")
    g.link(off, "vector", slide, "offset")
    # Keep inside the walls.
    limit = g.node("variable.get", 440, 480, name=text("limit"))
    neg = g.node("maths.subtract", 660, 480, a=num(0))
    g.link(limit, "value", neg, "b")
    here = g.node("object.get_transform", 440, 600)
    parts = g.node("vector.split", 660, 600)
    g.link(here, "position", parts, "vector")
    kept = g.node("maths.clamp", 880, 520)
    g.link(parts, "x", kept, "value")
    g.link(neg, "result", kept, "min")
    g.link(limit, "value", kept, "max")
    back = g.node("vector.make", 1100, 560)
    g.link(kept, "result", back, "x")
    g.link(parts, "y", back, "y")
    g.link(parts, "z", back, "z")
    fence = g.node("object.set_transform", 440, 0, "Stay between the walls")
    g.link(slide, "then", fence, "in")
    g.link(back, "vector", fence, "position")
    # The pointer: when it moved since last step, put the paddle under it.
    aim = g.node("input.action", 660, -240, action=text("aim"))
    last = g.node("variable.get", 660, -140, name=text("last_pointer"))
    moved = g.node("maths.compare", 880, -200, test=text("!="))
    g.link(aim, "value", moved, "a")
    g.link(last, "value", moved, "b")
    both = g.node("maths.and", 1100, -200)
    g.link(aim, "held", both, "a")
    g.link(moved, "result", both, "b")
    follow = g.node("flow.branch", 660, 0)
    g.link(fence, "then", follow, "in")
    g.link(both, "result", follow, "condition")
    span = g.node("variable.get", 880, -360, name=text("pointer_span"))
    centred = g.node("maths.subtract", 1100, -360, b=num(0.5))
    g.link(aim, "value", centred, "a")
    x = g.node("maths.multiply", 1320, -360)
    g.link(centred, "result", x, "a")
    g.link(span, "value", x, "b")
    xk = g.node("maths.clamp", 1540, -360)
    g.link(x, "result", xk, "value")
    g.link(neg, "result", xk, "min")
    g.link(limit, "value", xk, "max")
    there = g.node("vector.make", 1760, -360)
    g.link(xk, "result", there, "x")
    g.link(parts, "y", there, "y")
    g.link(parts, "z", there, "z")
    place = g.node("object.set_transform", 880, 0, "Under the pointer")
    g.link(follow, "yes", place, "in")
    g.link(there, "vector", place, "position")
    remember = g.node("variable.set", 1100, 0, name=text("last_pointer"))
    g.link(place, "then", remember, "in")
    g.link(aim, "value", remember, "value")
    return g.g


# ---------------------------------------------------------------------------------------------
# Game materials (game-material JSON). Each names the CAD material of the designs that use it,
# so physics takes density, friction and restitution from the CAD side.

MATERIALS = {
    "clay-brick": {
        "name": "Clay brick",
        "description": "Fired clay, red with a mottled face. Brickyard's two-hit brick (CAD material Concrete).",
        "cad_material": "Concrete",
        "surface": {"base_color": "#ffffff", "base_color_map": "mottle", "metallic": 0.0, "roughness": 0.85},
        "textures": {"mottle": {"source": {"kind": "procedural", "pattern": {"type": "noise", "scale": 6, "octaves": 3, "seed": 5, "a": "#9c4431", "b": "#c4644b"}, "size": 128}}},
        "uv": {"projection": {"type": "box", "origin": [0, 0, 0], "size": 0.06}},
    },
    "steel-brick": {
        "name": "Steel brick",
        "description": "Brushed steel plate. Brickyard's three-hit brick (CAD material Steel).",
        "cad_material": "Steel",
        "surface": {"base_color": "#ffffff", "base_color_map": "brushed", "metallic": 1.0, "roughness": 0.3},
        "textures": {"brushed": {"source": {"kind": "procedural", "pattern": {"type": "brushed_metal", "base": "#7d8894", "streaks": 0.8, "seed": 17}, "size": 256}}},
        "uv": {"projection": {"type": "box", "origin": [0, 0, 0], "size": 0.06}},
    },
    "glass-brick": {
        "name": "Glass brick",
        "description": "Pale blue glass, see-through. Breaks at the first hit (CAD material Glass).",
        "cad_material": "Glass",
        "surface": {"base_color": "#9fd8eaa0", "metallic": 0.0, "roughness": 0.05, "alpha_mode": {"mode": "blend"}, "double_sided": True},
    },
    "glass-shard": {
        "name": "Glass shard",
        "description": "A splinter of a broken glass brick.",
        "cad_material": "Glass",
        "surface": {"base_color": "#bfe6f2c0", "metallic": 0.0, "roughness": 0.05, "alpha_mode": {"mode": "blend"}, "double_sided": True},
    },
    "paddle-aluminium": {
        "name": "Anodised aluminium",
        "description": "The paddle: satin aluminium with a clear coat (CAD material Aluminum).",
        "cad_material": "Aluminum",
        "surface": {"base_color": "#d8dde3", "metallic": 1.0, "roughness": 0.3, "clearcoat": 0.6, "clearcoat_roughness": 0.1},
    },
    "ball-bearing": {
        "name": "Bearing steel",
        "description": "The ball: polished steel (CAD material Steel).",
        "cad_material": "Steel",
        "surface": {"base_color": "#e4e8ee", "metallic": 1.0, "roughness": 0.08},
    },
    "concrete-floor": {
        "name": "Arena concrete",
        "description": "The arena's floor and walls: dark concrete (CAD material Concrete).",
        "cad_material": "Concrete",
        "surface": {"base_color": "#ffffff", "base_color_map": "grain", "metallic": 0.0, "roughness": 0.9},
        "textures": {"grain": {"source": {"kind": "procedural", "pattern": {"type": "noise", "scale": 24, "octaves": 4, "seed": 3, "a": "#3c4149", "b": "#585f68"}, "size": 256}}},
        "uv": {"projection": {"type": "box", "origin": [0, 0, 0], "size": 0.5}},
    },
    "segment-lit": {
        "name": "Display segment, lit",
        "description": "A glowing amber bar of the score display.",
        "cad_material": "ABS Plastic",
        "surface": {"base_color": "#ffb020", "metallic": 0.0, "roughness": 0.4, "emission": [1.0, 0.6, 0.06], "emission_strength": 2.0},
    },
    "segment-dark": {
        "name": "Display segment, dark",
        "description": "An unlit bar of the score display.",
        "cad_material": "ABS Plastic",
        "surface": {"base_color": "#2a2520", "metallic": 0.0, "roughness": 0.6},
    },
}


def material_files():
    out = {}
    for mid, m in MATERIALS.items():
        out[mid] = dict({"id": mid}, **m)
    return out


# ---------------------------------------------------------------------------------------------


def files():
    out = {"game.json": game()}
    out["graphs/brick.json"] = brick_graph()
    out["graphs/paddle.json"] = paddle_graph()
    for mid, m in material_files().items():
        out[f"materials/{mid}.json"] = m
    for name, spec in SOUNDS.items():
        out[f"sounds/{name}.synth.json"] = spec
    return {k: json.dumps(v, indent=1) + "\n" for k, v in out.items()}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true", help="fail if the files differ from what this writes")
    a = ap.parse_args()
    stale = []
    for rel, textv in files().items():
        path = os.path.join(ROOT, rel)
        if a.check:
            try:
                with open(path) as f:
                    if f.read() != textv:
                        stale.append(rel)
            except OSError:
                stale.append(rel)
            continue
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(textv)
        print(f"wrote games/brickyard/{rel}")
    if stale:
        print("out of date: " + ", ".join(stale), file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
