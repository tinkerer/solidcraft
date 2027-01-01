#!/usr/bin/env python3
"""Writes games/player-showcase/game.json: the standalone player's showcase.

One game, two modes, on the Iron Tread light tank (a real SolidCraft assembly, with its turret
and gun on pivots):

- "Showroom": click the tank and use it: jog the turret and the gun (the controls drive the
  pivots directly), fire, start the engine, pick forward or reverse and a speed, emergency stop.
  Two scene cameras (an overview and the gunner's sight, which turns with the turret) and
  camera bookmarks.
- "Turret drill": a 12 s looping timeline that is a pure function of time (so the player seeks
  and scrubs it exactly), with markers and captions.

See docs/game-engine/wiki/player.md ("The showcase").
"""
import json
import math
import os

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "player-showcase", "game.json")
TANK = "models/light-tank.sc"


def normalize(v):
    n = math.sqrt(sum(x * x for x in v))
    return [x / n for x in v]


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def look(eye, target):
    """The rotation that points local -Z from eye at target with +Z world up (player conventions)."""
    z = normalize([e - t for e, t in zip(eye, target)])
    x = normalize(cross([0.0, 0.0, 1.0], z))
    y = cross(z, x)
    m00, m01, m02 = x[0], y[0], z[0]
    m10, m11, m12 = x[1], y[1], z[1]
    m20, m21, m22 = x[2], y[2], z[2]
    tr = m00 + m11 + m22
    if tr > 0:
        s = math.sqrt(tr + 1.0) * 2
        q = [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    elif m00 > m11 and m00 > m22:
        s = math.sqrt(1.0 + m00 - m11 - m22) * 2
        q = [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    elif m11 > m22:
        s = math.sqrt(1.0 + m11 - m00 - m22) * 2
        q = [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    else:
        s = math.sqrt(1.0 + m22 - m00 - m11) * 2
        q = [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    return q


def tf(t=(0.0, 0.0, 0.0), r=(0.0, 0.0, 0.0, 1.0), s=(1.0, 1.0, 1.0)):
    return {"translation": list(t), "rotation": list(r), "scale": list(s)}


def obj(i, name, transform, components, parent=None, tags=()):
    return {"id": i, "name": name, "parent": parent, "transform": transform, "components": components, "tags": list(tags), "active": True, "prefab": None}


def cad(design, part=""):
    return {"type": "cad_model", "design": design, "part": part, "configuration": None, "keep_joints": False, "tolerance_mm": 0.0}


def material(mid):
    return {"type": "material", "id": mid, "face_overrides": []}


def script(entry, props=None):
    return {"type": "behaviour", "source": "script", "language": "type_script", "entry": entry, "properties": props or {}, "enabled": True}


def camera(priority, fov_deg=45.0):
    return {"type": "camera", "projection": {"perspective": {"fov_y": math.radians(fov_deg)}}, "near": 0.05, "far": 800.0, "priority": priority,
            "viewport": [0.0, 0.0, 1.0, 1.0], "clear_color": [0.42, 0.55, 0.68, 1.0]}


def usable(data):
    return {"type": "custom", "kind": "usable", "data": data}


# The light tank's parts: (name, part, material, pivot offset from the hull, or None).
# The pivots sit where the Iron Tread game puts them (its "Light tank" prefab).
WHEELS = [("Sprocket L", (-2.3515, 1.15, 0.5521), "track-steel"), ("Idler L", (2.3625, 1.15, 0.5131), "track-steel"),
          ("Sprocket R", (-2.3515, -1.15, 0.5521), "track-steel"), ("Idler R", (2.3625, -1.15, 0.5131), "track-steel")]
for side, y in (("L", 1.15), ("R", -1.15)):
    for i, x in enumerate((-1.75, -0.875, 0.0, 0.875, 1.75)):
        WHEELS.append((f"Road wheel {side}{i + 1}", (x, y, 0.3631), "tyre-rubber"))


def tank(first_id, at, root_components, tags=()):
    """The light tank as objects from first_id: hull, turret and gun on pivots, tracks, wheels."""
    i = first_id
    out = [obj(i, "Light tank", tf(at), root_components, tags=tags)]
    root = i
    nxt = [i + 1]

    def add(name, transform, components, parent):
        k = nxt[0]
        nxt[0] += 1
        out.append(obj(k, name, transform, components, parent=parent))
        return k

    add("Hull", tf(), [cad(TANK, "Hull:1"), material("camo-desert")], root)
    tp = add("Turret pivot", tf((-0.1, 0.0, 1.4)), [], root)
    add("Turret", tf((0.1, 0.0, -1.4)), [cad(TANK, "Turret:1"), material("camo-desert")], tp)
    gp = add("Gun pivot", tf((1.0656, 0.0, 0.265)), [], tp)
    add("Gun", tf((-0.9656, 0.0, -1.665)), [cad(TANK, "Gun:1"), material("gun-steel")], gp)
    add("Muzzle", tf((3.716, 0.0, 0.0)), [], gp)
    for side in ("L", "R"):
        add(f"Track {side}", tf(), [cad(TANK, f"Track {side}:1"), material("track-steel")], root)
    for name, pivot, mat in WHEELS:
        pv = add(f"{name} pivot", tf(pivot), [], root)
        add(name, tf(tuple(-c for c in pivot)), [cad(TANK, f"{name}:1"), material(mat)], pv)
    return out, nxt[0]


def sun():
    src = [8.0, -6.0, 14.0]
    return {"type": "light", "kind": "directional", "color": [1.0, 0.96, 0.9], "intensity": 60000.0, "range": 50.0, "spot_angle": 0.6,
            "shadows": True}, tf(src, look(src, [0.0, 0.0, 0.0]))


def yard(i):
    # The Brickyard arena (0.86 x 1.03 m) scaled up into a yard floor.
    return obj(i, "Yard", tf((0.0, 0.0, -0.12), s=(34.0, 22.0, 3.0)), [cad("models/arena.sc"), material("arena-concrete")])


SHOWROOM_CONTROLS = {
    "title": "Iron Tread light tank",
    "description": "A SolidCraft assembly: every part below is a CAD body, the turret and the gun turn on their pivots.",
    "labels": ["CAD assembly", "Iron Tread", "usable"],
    "fields": [
        {"label": "Design", "value": TANK},
        {"label": "Bodies", "value": str(5 + len(WHEELS))},
        {"label": "Turret", "value": "360° traverse"},
        {"label": "Gun", "value": "-6° to +20° elevation"},
    ],
    "hotspot": [0.2, 0.0, 2.7],
    "controls": [
        {"id": "fire", "label": "Fire", "kind": "button", "key": "key:Enter", "tone": "danger", "hotspot": True},
        {"id": "turret", "label": "Turret traverse", "kind": "jog", "min": -3.1416, "max": 3.1416, "speed": 0.9, "unit": "rad",
         "key": "key:Left", "key_back": "key:Right", "hotspot": True,
         "drive": {"object": "Turret pivot", "motion": "rotate", "axis": [0, 0, 1]}},
        {"id": "gun", "label": "Gun elevation", "kind": "jog", "min": -0.1, "max": 0.35, "speed": 0.25, "unit": "rad",
         "key": "key:Up", "key_back": "key:Down",
         "drive": {"object": "Turret pivot/Gun pivot", "motion": "rotate", "axis": [0, -1, 0]}},
        {"id": "engine", "label": "Engine", "kind": "toggle", "key": "key:I", "tone": "primary"},
        {"id": "direction", "label": "Direction", "kind": "choice", "options": ["Forward", "Reverse"], "key": "key:R"},
        {"id": "speed", "label": "Speed", "kind": "slider", "min": 0, "max": 4, "step": 0.5, "value": 2, "unit": "m/s"},
        {"id": "e_stop", "label": "E-stop", "kind": "button", "key": "key:X", "tone": "danger"},
    ],
}

light, light_tf = sun()
objects = [obj(1, "Sun", light_tf, [light]), yard(2)]
ov_eye = [10.0, -12.0, 5.5]
objects.append(obj(3, "Overview", tf(ov_eye, look(ov_eye, [0.0, 0.0, 1.2])), [camera(1)]))
objects.append(obj(4, "Boulder", tf((10.5, 5.0, 0.0), s=(0.9, 0.9, 0.9)), [
    cad("models/boulder.sc"), material("granite"),
    usable({"title": "Granite boulder", "description": "A target to aim at. It has no controls: the info panel just describes it.",
            "labels": ["target"], "fields": [{"label": "Design", "value": "models/boulder.sc"}]})]))
tank_objects, next_id = tank(10, (0.0, 0.0, 0.0), [script("showroom_tank"), usable(SHOWROOM_CONTROLS)], tags=("tank",))
objects += tank_objects
# The gunner's sight rides on the gun pivot: it turns and elevates with the gun.
gun_pivot = next(o["id"] for o in tank_objects if o["name"] == "Gun pivot")
objects.append(obj(next_id, "Gunner sight", tf((0.3, 0.55, 0.4), look((0, 0, 0), (1, 0, 0))), [camera(0, 35.0)], parent=gun_pivot))

showroom = {
    "name": "showroom",
    "settings": {
        "gravity": [0.0, 0.0, -9.81], "fixed_dt": 1.0 / 60.0, "ambient": [0.3, 0.32, 0.36], "environment": None,
        "view": {
            "free_camera": True,
            "bookmarks": [
                {"name": "front", "title": "Front", "eye": [13.0, 0.0, 2.4], "target": [0.0, 0.0, 1.2]},
                {"name": "side", "title": "Side", "eye": [0.0, -13.0, 2.2], "target": [0.0, 0.0, 1.2]},
                {"name": "turret", "title": "Turret close-up", "eye": [2.6, -3.6, 3.4], "target": [0.4, 0.0, 1.8], "fov_deg": 40},
                {"name": "overhead", "title": "Overhead", "eye": [0.5, -1.0, 19.0], "target": [0.0, 0.0, 0.0]},
            ],
        },
    },
    "objects": objects,
}

# The drill: the same tank, posed by time alone.
light, light_tf = sun()
drill_objects = [obj(1, "Sun", light_tf, [light]), yard(2)]
r_eye = [-9.0, -9.0, 5.0]
drill_objects.append(obj(3, "Range camera", tf(r_eye, look(r_eye, [2.0, 0.0, 1.5])), [camera(1)]))
t_objects, next_id = tank(10, (0.0, 0.0, 0.0), [script("drill")], tags=("tank",))
drill_objects += t_objects
drill_objects.append(obj(next_id, "Drill shell", tf((0.0, 0.0, -50.0)), [cad("models/shell.sc"), material("shell-brass")]))
MARKERS = [
    (0.0, "ready", "Ready", "The drill: turret and gun follow the clock"),
    (2.0, "left", "Traverse left", "Traverse left to 52°"),
    (4.5, "fire1", "Fire 1", "Fire!"),
    (6.0, "right", "Traverse right", "Traverse right to −40°"),
    (8.0, "elevate", "Elevate", "Elevate the gun to 12.6°"),
    (10.5, "fire2", "Fire 2", "Fire at range!"),
    (11.0, "rest", "Back to rest", "Back to rest"),
]
drill = {
    "name": "drill",
    "settings": {
        "gravity": [0.0, 0.0, -9.81], "fixed_dt": 1.0 / 60.0, "ambient": [0.3, 0.32, 0.36], "environment": None,
        "view": {
            "free_camera": True,
            "bookmarks": [
                {"name": "behind", "title": "Behind the gun", "eye": [-9.0, -1.5, 3.6], "target": [8.0, 0.0, 2.0]},
                {"name": "range", "title": "Down range", "eye": [40.0, -14.0, 9.0], "target": [10.0, 0.0, 1.5]},
            ],
            "timeline": {
                "duration": 12.0, "looping": True, "seek": "pure",
                "markers": [{"time": t, "name": n, "label": l, "caption": c} for t, n, l, c in MARKERS],
            },
        },
    },
    "objects": drill_objects,
}

prefabs = [
    {"name": "Shell", "objects": [obj(1, "Shell", tf(), [cad("models/shell.sc"), material("shell-brass"), script("shell", {"speed": 90.0, "life": 2.5})])]},
    {"name": "Blast", "objects": [obj(1, "Blast", tf(s=(0.2, 0.2, 0.2)), [cad("models/blast.sc"), material("blast-fire"), script("blast", {"life": 0.6, "size": 2.5})])]},
]

game = {
    "format": "solidcraft-game/1",
    "name": "Iron Tread showcase",
    "version": "0.1.0",
    "start_scene": "showroom",
    "modes": [
        {"scene": "showroom", "title": "Showroom", "description": "Use the tank: jog the turret and gun, fire, drive"},
        {"scene": "drill", "title": "Turret drill", "description": "A timeline you can scrub: the pose is a function of time"},
    ],
    "scenes": [showroom, drill],
    "prefabs": prefabs,
    "input": {"actions": []},
}
with open(OUT, "w") as f:
    json.dump(game, f, indent=2, ensure_ascii=False)
    f.write("\n")
print("wrote", os.path.relpath(OUT))
