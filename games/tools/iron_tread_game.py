"""Iron Tread: writes games/iron-tread/game.json and materials/*.json.

The game file is generated because every tank is a rig of about forty objects whose pivots sit
on the CAD assembly's own joint origins (turret yaw, gun pitch, every road wheel, idler and
sprocket), read from games/iron-tread/models/manifest.json. Move a joint in the tank generator
(tanks.py), rebuild the models, run this, and the rigs follow.

    python3 games/tools/iron_tread_game.py           # write game.json and materials/
    python3 games/tools/iron_tread_game.py --check   # fail if they are stale

Physics (docs/game-engine/wiki/physics.md): each tank is a dynamic body driven by the physics
bridge's vehicle helper. Its turret pivot, gun pivot and every running-gear pivot is a body of
its own on a scene joint (the CAD joint's axis and limits), turned by joint motors; shells are
physics bodies that report collisions; the arena and obstacles are static colliders; supply
crates are loose dynamic bodies that tanks push and shells knock about.

Standard library only. Units: metres in the game (the manifest is in millimetres), +X forward,
+Y left, +Z up, the ground at Z = 0.
"""

import argparse
import json
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
GAME = os.path.join(HERE, "..", "iron-tread")
MM = 1000.0

# --- Tuning ---------------------------------------------------------------------------------
# Speeds in m/s, rates in rad/s, times in s. Gun limits come from the CAD joints.
TANKS = {
    "heavy-tank": {
        "max_speed": 9.0,
        "reverse_speed": 4.0,
        "accel": 4.0,
        "turn_rate": 0.55,
        "turret_rate": 0.7,
        "pitch_rate": 0.3,
        "muzzle_speed": 170.0,
        "reload": 2.2,
        "armour": 300,
        "damage": 60,
    },
    "light-tank": {
        "max_speed": 11.0,
        "reverse_speed": 5.0,
        "accel": 5.0,
        "turn_rate": 0.75,
        "turret_rate": 0.55,
        "pitch_rate": 0.3,
        "muzzle_speed": 150.0,
        "reload": 3.5,
        "armour": 120,
        "damage": 45,
    },
}

ARENA_HALF = 80.0  # inside of the perimeter wall
# Steps per second. Each step runs the TypeScript modules in a fresh script context (see the
# wiki page's open questions), which on the web costs several milliseconds a module, so the
# game steps at 30 Hz: tanks are slow, and shells are ray-tested along their whole step.
FIXED_HZ = 30
WAVE_SPAWNS = [[55.0, 40.0, 3.6], [60.0, -35.0, 2.6], [20.0, 65.0, -1.9], [25.0, -65.0, 1.9], [65.0, 5.0, 3.14], [-10.0, 68.0, -1.3]]
PLAYER_START = [-55.0, 0.0, 0.0]

# Physics tuning. Vehicle push per kilogram of tank (N/kg): ground friction (0.6 g) plus about
# 4 m/s2 to spare; yaw torque per kilogram (N m/kg) for the turn rate against track scrub.
PUSH_PER_KG = 10.0
TURN_PER_KG = 20.0
# Loose supply crates: (x, y, layers) of small stacks near the start and mid-field.
CRATE_STACKS = [(-42.0, 9.0, 3), (-42.0, -9.0, 2), (-20.0, 0.0, 2), (5.0, 45.0, 3), (5.0, -45.0, 3)]
CRATE_SIZE = 1.2  # metres, the crate design's edge
CRATE_MASS = 250.0  # kg: a crate of spares and ammunition

# Obstacles: (design, tag, x, y, yaw in degrees). Placed by hand so lanes stay open and each
# approach to the player's start has cover.
OBSTACLES = [
    ("bunker", "bunker", -5.0, 0.0, 0),
    ("bunker", "bunker", 35.0, 30.0, 35),
    ("bunker", "bunker", 30.0, -32.0, -20),
    ("boulder", "boulder", -30.0, 18.0, 10),
    ("boulder", "boulder", -28.0, -20.0, 70),
    ("boulder", "boulder", 10.0, 22.0, 140),
    ("boulder", "boulder", 12.0, -18.0, 200),
    ("boulder", "boulder", 50.0, 0.0, 300),
    ("boulder", "boulder", -50.0, 45.0, 30),
    ("boulder", "boulder", -48.0, -48.0, 250),
    ("boulder", "boulder", 60.0, 55.0, 90),
    ("boulder", "boulder", 58.0, -60.0, 160),
    ("tank-trap", "trap", -15.0, 35.0, 0),
    ("tank-trap", "trap", -12.0, 38.5, 25),
    ("tank-trap", "trap", -15.0, -35.0, 10),
    ("tank-trap", "trap", -12.0, -38.5, 40),
    ("tank-trap", "trap", 20.0, 5.0, 15),
    ("tank-trap", "trap", 22.0, -3.0, 50),
    ("tank-trap", "trap", 42.0, 48.0, 5),
    ("tank-trap", "trap", 44.0, -50.0, 30),
]


def rnd(v, nd=5):
    if isinstance(v, (list, tuple)):
        return [rnd(x, nd) for x in v]
    if isinstance(v, float):
        v = round(v, nd)
        if v == 0:
            return 0.0
    return v


def quat_z(rad):
    return rnd([0.0, 0.0, math.sin(rad / 2), math.cos(rad / 2)])


def tf(t=(0.0, 0.0, 0.0), rot=None, scale=None):
    out = {"translation": rnd([float(x) for x in t])}
    if rot is not None:
        out["rotation"] = rot
    if scale is not None:
        out["scale"] = rnd([float(x) for x in scale])
    return out


def cad(design, part="", tolerance_mm=0.0):
    """A design (and one of its parts). Parts keep the assembly's frames (keep_joints), so every
    part of a tank is baked in the design's own frame. tolerance_mm coarsens small round parts
    (wheels) that would otherwise carry most of the scene's triangles."""
    c = {"type": "cad_model", "design": f"models/{design}.sc", "keep_joints": True}
    if part:
        c["part"] = part
    if tolerance_mm:
        c["tolerance_mm"] = tolerance_mm
    return c


def mat(mid):
    return {"type": "material", "id": mid}


def script(kind, props):
    """A TypeScript behaviour: tanks run scripts/tank.ts, shells and blasts scripts/shell.ts, the
    rules scripts/rules.ts. props.kind tells shell.ts a shell from a blast."""
    entry = {"tank": "tank", "shell": "shell", "blast": "shell", "rules": "rules"}[kind]
    return {"type": "behaviour", "source": "script", "language": "type_script", "entry": f"scripts/{entry}.ts", "properties": dict({"kind": kind}, **props)}


def link(prefab, objects=None):
    data = {"prefab": prefab}
    if objects is not None:
        data["objects"] = objects
    return {"type": "custom", "kind": "prefab_instance", "data": data}


def manifest():
    with open(os.path.join(GAME, "models", "manifest.json")) as f:
        return json.load(f)["designs"]


def box_of(info):
    lo = [v / MM for v in info["bbox_mm"]["min"]]
    hi = [v / MM for v in info["bbox_mm"]["max"]]
    return lo, hi


# --- Tanks ----------------------------------------------------------------------------------


def tank_prefab(designs, design, name, control, team, paint):
    """A tank as a rig of objects: root (the behaviour), hull, turret pivot on the Turret yaw
    joint, gun pivot on the Gun pitch joint, muzzle, and a pivot per running-gear joint.
    Each mesh object sits at minus its pivot, so the baked parts (in the design's frame) land
    where the CAD put them and turn about the CAD joint's own axis."""
    info = designs[design]
    joints = {j["name"]: j for j in info["joints"]}
    tune = TANKS[design]
    lo, hi = box_of(info)
    objs = []

    def add(name_, parent, transform, components=(), tags=()):
        oid = len(objs) + 1
        o = {"id": oid, "name": name_, "transform": transform, "components": list(components)}
        if parent:
            o["parent"] = parent
        if tags:
            o["tags"] = list(tags)
        objs.append(o)
        return oid

    def origin(jname):
        return [v / MM for v in joints[jname]["origin_mm"]]

    turret_o = origin("Turret yaw")
    gun_o = origin("Gun pitch")
    # The barrel ends at the design's front (+X); the muzzle marker sits there on the bore line.
    muzzle = [hi[0] - gun_o[0], 0.0, 0.0]
    lim = joints["Gun pitch"].get("limits") or [-8, 20]

    # Hull box for hits: the hull proper (below the turret ring), in the tank's frame.
    hull_box = {"min": rnd([lo[0], lo[1], 0.35]), "max": rnd([hi[0] - (hi[0] - gun_o[0]) + 0.3, hi[1], turret_o[2]])}
    turret_box = {"min": rnd([turret_o[0] - 1.6, -1.2, turret_o[2]]), "max": rnd([gun_o[0] + 0.4, 1.2, hi[2]])}

    masses = {c["name"]: c["mass_kg"] for c in info["components"]}

    def body(kg):
        return {"type": "rigid_body", "kind": "dynamic", "mass": rnd(kg, 1)}

    def hinge(jname, axis, limits=None):
        data = {"name": jname, "kind": "revolute", "axis": axis}
        if limits is not None:
            data["limits"] = rnd(limits, 5)
        return {"type": "custom", "kind": "joint", "data": data}

    def block(name_, parent, centre, half):
        """A box collider, placed in the tank's frame (centre) under a pivot at `parent_at`."""
        return add(name_, parent[0], tf([c - p for c, p in zip(centre, parent[1])]), [{"type": "collider", "shape": {"shape": "box", "half_extents": rnd(half, 3)}}], tags=["armour"])

    gun_lim = [math.radians(lim[0]), math.radians(lim[1])]
    root = add(name, 0, tf(), tags=["tank", team])
    hull = add("Hull", root, tf(), [cad(design, "Hull:1"), mat(paint)])
    # The hull and its tracks as one box: what rests on the ground and what others bump into.
    front = max(-lo[0], max(j["origin_mm"][0] / MM for j in info["joints"] if j["name"].startswith("Idler")) + 0.35)
    add(
        "Hull collider",
        root,
        tf([(lo[0] + front) / 2, 0.0, turret_o[2] / 2]),
        [{"type": "collider", "shape": {"shape": "box", "half_extents": rnd([(front - lo[0]) / 2, hi[1], turret_o[2] / 2], 3)}}],
        tags=["armour"],
    )
    tp = add("Turret pivot", root, tf(turret_o), [body(masses["Turret:1"]), hinge("Turret yaw", [0.0, 0.0, 1.0])])
    turret = add("Turret", tp, tf([-v for v in turret_o]), [cad(design, "Turret:1"), mat(paint)])
    # The turret and gun as boxes (the same boxes the kinematic hit test uses): solid without a
    # bake, and cheap for shells to test against.
    block("Turret collider", (tp, turret_o), [(turret_box["min"][i] + turret_box["max"][i]) / 2 for i in range(3)], [(turret_box["max"][i] - turret_box["min"][i]) / 2 for i in range(3)])
    gp = add("Gun pivot", tp, tf([g - t for g, t in zip(gun_o, turret_o)]), [body(masses["Gun:1"]), hinge("Gun pitch", [0.0, -1.0, 0.0], gun_lim)])
    gun = add("Gun", gp, tf([-v for v in gun_o]), [cad(design, "Gun:1", 1.0), mat("gun-steel")])
    # The barrel, from just ahead of the mantlet to the muzzle.
    block("Barrel collider", (gp, gun_o), [gun_o[0] + 0.4 + (muzzle[0] - 0.4) / 2, 0.0, gun_o[2]], [(muzzle[0] - 0.4) / 2, 0.12, 0.12])
    mz = add("Muzzle", gp, tf(muzzle))

    # The track bands are rigid to the hull: drawn with it, never turned.
    for j in info["joints"]:
        if j["type"] == "rigid":
            add(j["b"].split(":")[0], root, tf(), [cad(design, j["b"], 1.0), mat("track-steel")])

    wheels = []
    wheel_names = []
    for j in info["joints"]:
        n = j["name"]
        if j["type"] != "revolute" or n in ("Turret yaw", "Gun pitch"):
            continue
        o = origin(n)
        # Rolling radius: the wheel centre's height above the ground, minus the track.
        radius = max(o[2] - 0.08, 0.2) if n.startswith("Road wheel") else None
        if radius is None:
            # Sprockets and idlers turn with the track at their ratio to the road wheels.
            ratio = next((lk["ratio"] for lk in info["motion_links"] if lk["driven"] == n), None)
            road = next(jj for jj in info["joints"] if jj["name"].startswith("Road wheel"))
            r_road = max(road["origin_mm"][2] / MM - 0.08, 0.2)
            if ratio:  # idler: turns ratio x the sprocket; the sprocket turns like a road wheel / road ratio
                road_ratio = next(lk["ratio"] for lk in info["motion_links"] if lk["driven"] == road["name"])
                radius = r_road * road_ratio / ratio
            else:
                road_ratio = next(lk["ratio"] for lk in info["motion_links"] if lk["driven"] == road["name"])
                radius = r_road * road_ratio
        part = j["b"]
        # Each wheel turns on its own joint motor (the vehicle helper runs a side's joints
        # together). Wheels sit inside the track bands, so they carry no collider of their own.
        piv = add(f"{n} pivot", root, tf(o), [body(masses.get(part, 300.0)), hinge(n, [0.0, 1.0, 0.0])])
        add(n, piv, tf([-v for v in o]), [cad(design, part, 1.5), mat("tyre-rubber" if n.startswith("Road wheel") else "track-steel")])
        side = "L" if o[1] > 0 else "R"
        wheels.append({"key": str(piv), "side": side, "radius": rnd(radius, 4)})
        wheel_names.append(n)

    left = [w for w in wheel_names if w.endswith("L") or " L" in w]
    right = [w for w in wheel_names if w not in left]
    total = info["mass_kg"]
    hull_mass = masses["Hull:1"] + sum(m for k, m in masses.items() if k.startswith("Track "))
    road_r = min(w["radius"] for w in wheels)
    vehicle = {
        "kind": "tracked",
        "left": left,
        "right": right,
        "max_rate": rnd(tune["max_speed"] / road_r, 3),
        "max_force": 4000.0,
        "force": rnd(PUSH_PER_KG * total, 0),
        "torque": rnd(TURN_PER_KG * total, 0),
        "max_speed": tune["max_speed"],
        "reverse_speed": tune["reverse_speed"],
        "max_turn_rate": tune["turn_rate"],
        "grip": 0.8,
    }
    props = {
        "control": control,
        "physics": True,
        "team": team,
        "rig": {"turret": str(tp), "gun": str(gp), "muzzle": str(mz), "meshes": [str(hull), str(turret), str(gun)], "wheels": wheels},
        "track_half": rnd(abs(origin("Sprocket L")[1]), 4),
        "radius": rnd(math.hypot(max(hi[0], -lo[0]) * 0.8, hi[1]), 3),
        "hull_box": hull_box,
        "turret_box": turret_box,
        "gun_min": rnd(math.radians(lim[0]), 5),
        "gun_max": rnd(math.radians(lim[1]), 5),
        "turret_height": rnd(turret_o[2], 3),
        "paint": paint,
    }
    props.update(tune)
    if control == "ai":
        props.update({"sight": 90.0, "engage": 70.0, "standoff": 35.0, "aim_tolerance": 0.025, "accuracy": 0.03, "first_shot": 3.0})
    objs[0]["components"] = [
        script("tank", props),
        {"type": "rigid_body", "kind": "dynamic", "mass": rnd(hull_mass, 1), "angular_damping": 0.5},
        {"type": "custom", "kind": "vehicle", "data": vehicle},
    ]
    return {"name": name, "objects": objs}


def obstacle_table(designs):
    """Footprints the scripts test against: a box in the obstacle's frame, and a circle for
    steering round it."""
    out = {}
    for design, tag in (("bunker", "bunker"), ("boulder", "boulder"), ("tank-trap", "trap")):
        lo, hi = box_of(designs[design])
        out[tag] = {"min": rnd(lo, 3), "max": rnd(hi, 3), "radius": rnd(0.5 * math.hypot(hi[0] - lo[0], hi[1] - lo[1]), 3)}
    return out


# --- Game -----------------------------------------------------------------------------------


def build_game():
    designs = manifest()
    obstacles = obstacle_table(designs)
    prefabs = [
        tank_prefab(designs, "heavy-tank", "Player tank", "player", "player", "camo-forest"),
        tank_prefab(designs, "light-tank", "Light tank", "ai", "enemy", "camo-desert"),
        tank_prefab(designs, "heavy-tank", "Heavy tank", "ai", "enemy", "camo-desert"),
    ]
    world_props = {"arena_half": ARENA_HALF, "obstacles": obstacles}
    prefabs[0]["objects"][0]["components"][0]["properties"].update(world_props)
    prefabs[1]["objects"][0]["components"][0]["properties"].update(world_props)
    prefabs[2]["objects"][0]["components"][0]["properties"].update(world_props)
    prefabs[2]["objects"][0]["components"][0]["properties"].update({"armour": 220, "reload": 3.5, "accuracy": 0.02})
    prefabs += [
        {
            "name": "Shell",
            "objects": [
                {
                    "id": 1,
                    "name": "Shell",
                    "tags": ["shell"],
                    "transform": tf(scale=[4, 4, 4]),
                    "components": [
                        cad("shell", "", 1.0),
                        mat("shell-brass"),
                        script("shell", {"life": 4.0, "gravity": 9.81, "arena_half": ARENA_HALF, "obstacles": obstacles, "physics": True}),
                        # A 20 kg round as a ball (the object's scale of 4 makes it 0.24 m): it
                        # flies under the scene's gravity, with continuous collision detection.
                        {"type": "rigid_body", "kind": "dynamic", "mass": 20.0},
                        {"type": "collider", "shape": {"shape": "sphere", "radius": 0.06}, "restitution": 0.1},
                    ],
                }
            ],
        },
        {
            "name": "Blast",
            "objects": [
                {
                    "id": 1,
                    "name": "Blast",
                    "tags": ["blast"],
                    "transform": tf(scale=[0.5, 0.5, 0.5]),
                    "components": [cad("blast", "", 20.0), mat("blast-fire"), script("blast", {"life": 0.6, "size": 5.0})],
                }
            ],
        },
    ]

    objects = []

    def add(name, transform, components=(), tags=(), parent=0, prefab=None):
        oid = len(objects) + 1
        o = {"id": oid, "name": name, "transform": transform, "components": list(components)}
        if parent:
            o["parent"] = parent
        if tags:
            o["tags"] = list(tags)
        if prefab:
            o["prefab"] = prefab
        objects.append(o)
        return oid

    def place(prefab, name, transform):
        """A prefab instance in the scene, linked key by key."""
        p = next(x for x in prefabs if x["name"] == prefab)
        base = len(objects)
        ids = {str(o["id"]): base + o["id"] for o in p["objects"]}
        for o in p["objects"]:
            comps = [json.loads(json.dumps(c)) for c in o["components"]]
            if o["id"] == 1:
                comps = [link(prefab, ids)] + comps
            add(
                name if o["id"] == 1 else o["name"],
                transform if o["id"] == 1 else o["transform"],
                comps,
                o.get("tags", ()),
                ids[str(o["parent"])] if o.get("parent") else 0,
                prefab,
            )
        return ids["1"]

    add("Sun", tf([0, 0, 50], [0.2, 0.35, 0.3, 0.86]), [{"type": "light", "kind": "directional", "color": [1.0, 0.96, 0.88], "intensity": 60000.0, "shadows": True}])
    arena = add("Arena", tf(), [cad("arena"), mat("arena-concrete"), {"type": "rigid_body", "kind": "static"}], ["ground"])
    # The arena's slab and walls are boxes, so they are its exact colliders.
    h, wall, wall_h, slab = ARENA_HALF, 1.0, 2.0, 0.5
    for cname, centre, half in (
        ("Ground collider", [0.0, 0.0, -slab / 2], [h + wall, h + wall, slab / 2]),
        ("Wall N collider", [0.0, h + wall / 2, wall_h / 2], [h + wall, wall / 2, wall_h / 2]),
        ("Wall S collider", [0.0, -h - wall / 2, wall_h / 2], [h + wall, wall / 2, wall_h / 2]),
        ("Wall E collider", [h + wall / 2, 0.0, wall_h / 2], [wall / 2, h, wall_h / 2]),
        ("Wall W collider", [-h - wall / 2, 0.0, wall_h / 2], [wall / 2, h, wall_h / 2]),
    ):
        add(cname, tf(centre), [{"type": "collider", "shape": {"shape": "box", "half_extents": rnd(half, 3)}}], ["ground"], parent=arena)
    for i, (design, tag, x, y, yaw) in enumerate(OBSTACLES, start=1):
        paint = {"bunker": "bunker-concrete", "boulder": "granite", "trap": "trap-steel"}[tag]
        add(
            f"{design.replace('-', ' ').capitalize()} {i}",
            tf([x, y, 0.0], quat_z(math.radians(yaw))),
            [cad(design), mat(paint), {"type": "rigid_body", "kind": "static"}, {"type": "collider", "shape": {"shape": "from_cad"}}],
            ["obstacle", tag],
        )

    # Supply crates, stacked loose: tanks shove them and shells knock them about.
    n = 0
    for x, y, layers in CRATE_STACKS:
        for layer in range(layers):
            count = layers - layer
            for k in range(count):
                n += 1
                off = (k - (count - 1) / 2) * (CRATE_SIZE + 0.05)
                add(
                    f"Crate {n}",
                    tf([x, y + off, CRATE_SIZE / 2 + layer * CRATE_SIZE + 0.01]),
                    [
                        cad("crate"),
                        mat("crate-pine"),
                        {"type": "rigid_body", "kind": "dynamic", "mass": CRATE_MASS},
                        {"type": "collider", "shape": {"shape": "box", "half_extents": [CRATE_SIZE / 2] * 3}, "friction": 0.5},
                    ],
                    ["crate"],
                )

    cam = add("Camera", tf([-70, 0, 6]), [{"type": "camera", "projection": {"perspective": {"fov_y": 1.0}}, "near": 0.05, "far": 1000.0, "priority": 10, "clear_color": [0.55, 0.66, 0.78, 1.0]}])
    # Gauges in front of the lens (camera looks along its -Z, +Y up): armour, reload, score.
    gauge_s = 0.1
    for gname, y, m, length in (("Armour gauge", 0.50, "hud-armour", 0.5), ("Reload gauge", 0.475, "hud-reload", 0.5), ("Score gauge", 0.45, "hud-score", 0.0)):
        add(gname, tf([-0.86, y, -1.0], scale=[max(length, 0.001), gauge_s, gauge_s]), [cad("bar"), mat(m)], ["gauge"], parent=cam)

    place("Player tank", "Player tank", tf(PLAYER_START, quat_z(0.0)))
    for k, (x, y, yaw) in enumerate(WAVE_SPAWNS[:2], start=1):
        place("Light tank", f"Light tank {k}", tf([x, y, 0.0], quat_z(yaw)))

    add(
        "Rules",
        tf(),
        [script("rules", {"spawns": WAVE_SPAWNS, "player_start": PLAYER_START, "wave_size": [2, 3, 3, 4, 4, 5], "heavy_from_wave": 3, "gauge_length": 0.5, "score_per_kill": 100})],
        ["rules"],
    )

    game = {
        "format": "solidcraft-game/1",
        "name": "Iron Tread",
        "version": "0.1.0",
        "start_scene": "arena",
        "input": {"actions": actions()},
        "prefabs": prefabs,
        "scenes": [{"name": "arena", "settings": {"gravity": [0.0, 0.0, -9.81], "fixed_dt": rnd(1 / FIXED_HZ), "ambient": [0.35, 0.36, 0.4]}, "objects": objects}],
    }
    return game


def actions():
    a = lambda name, pos, neg=(): {"name": name, "positive": list(pos), "negative": list(neg)}  # noqa: E731
    return [
        a("throttle", ["key:W", "key:Up", "pad:right_trigger"], ["key:S", "key:Down", "pad:left_trigger"]),
        a("steer", ["key:A", "key:Left"], ["key:D", "key:Right"]),
        a("steer_axis", [], ["axis:pad_left_x"]),
        a("turret", ["key:Q"], ["key:E"]),
        a("turret_axis", [], ["axis:pad_right_x"]),
        a("barrel", ["key:R", "axis:pad_right_y"], ["key:F"]),
        a("fire", ["key:Space", "mouse:left", "pad:south"]),
        a("camera", ["key:C", "pad:north"]),
        a("aim_x", ["pointer:x"]),
        a("aim_y", ["pointer:y"]),
        a("restart", ["key:Enter", "pad:start"]),
    ]


# --- Materials ------------------------------------------------------------------------------


def camo(mid, name, colours, seed, description):
    return {
        "id": mid,
        "name": name,
        "description": description,
        "cad_material": "Steel",
        "surface": {"base_color": "#ffffff", "base_color_map": "camo", "metallic": 0.15, "roughness": 0.72},
        "textures": {"camo": {"source": {"kind": "procedural", "pattern": {"type": "camo", "scale": 3, "seed": seed, "colors": colours}, "size": 512}}},
        "uv": {"projection": {"type": "box", "origin": [0, 0, 0], "size": 4.0}},
    }


def materials():
    noise = lambda seed, a, b, scale=8: {"kind": "procedural", "pattern": {"type": "noise", "scale": scale, "octaves": 3, "seed": seed, "a": a, "b": b}, "size": 256}  # noqa: E731
    box = lambda size: {"projection": {"type": "box", "origin": [0, 0, 0], "size": size}}  # noqa: E731
    out = [
        camo("camo-forest", "Forest camouflage", ["#4b5320", "#6b6a3a", "#2e2b22", "#7d7a52"], 7, "The player's heavy tank: four-colour forest paint on armour steel (CAD material Steel)."),
        camo("camo-desert", "Desert camouflage", ["#b59a63", "#8c6d45", "#d2bd8c", "#5e4a33"], 21, "Enemy tanks: sand and earth paint, so friend and foe read apart at range (CAD material Steel)."),
        {
            "id": "gun-steel",
            "name": "Gun steel",
            "description": "Barrel and mantlet: dark blued steel, brushed along the bore (CAD material Steel).",
            "cad_material": "Steel",
            "surface": {"base_color": "#ffffff", "base_color_map": "brushed", "metallic": 1.0, "roughness": 0.42},
            "textures": {"brushed": {"source": {"kind": "procedural", "pattern": {"type": "brushed_metal", "base": "#50555c", "streaks": 0.7, "seed": 3}, "size": 256}}},
            "uv": box(0.6),
        },
        {
            "id": "track-steel",
            "name": "Track steel",
            "description": "Sprockets and idlers: worn cast steel (CAD material Steel).",
            "cad_material": "Steel",
            "surface": {"base_color": "#ffffff", "base_color_map": "grime", "metallic": 0.9, "roughness": 0.6},
            "textures": {"grime": {"source": noise(13, "#3a3a38", "#5c5a54", 10)}},
            "uv": box(0.5),
        },
        {
            "id": "tyre-rubber",
            "name": "Road wheel rubber",
            "description": "Road wheels: black rubber tyres on steel discs (CAD materials Rubber and Steel).",
            "cad_material": "Rubber",
            "surface": {"base_color": "#1d1d1d", "roughness": 0.92, "normal_map": "grain", "normal_strength": 0.5},
            "textures": {
                "grain": {
                    "source": {"kind": "procedural", "pattern": {"type": "normal_from_height", "strength": 1.5, "source": {"type": "noise", "scale": 48, "octaves": 2, "seed": 5, "a": "#000000", "b": "#ffffff"}}, "size": 256},
                    "color_space": "linear",
                }
            },
            "uv": box(0.25),
        },
        {
            "id": "shell-brass",
            "name": "Tracer shell",
            "description": "A shell in flight: brass with a glowing tracer so it reads at range (CAD material Steel).",
            "cad_material": "Steel",
            "surface": {"base_color": "#c9a227", "metallic": 1.0, "roughness": 0.3, "emission": [1.0, 0.33, 0.05], "emission_strength": 3.0},
        },
        {
            "id": "blast-fire",
            "name": "Blast",
            "description": "The fireball of a hit: hot orange, glowing, half see-through.",
            "cad_material": "Default",
            "surface": {"base_color": "#ff8a1fcc", "alpha_mode": {"mode": "blend"}, "emission": [1.0, 0.15, 0.0], "emission_strength": 6.0, "roughness": 1.0},
        },
        {
            "id": "burnt",
            "name": "Burnt-out armour",
            "description": "A knocked-out tank: scorched, sooty steel (CAD material Steel).",
            "cad_material": "Steel",
            "surface": {"base_color": "#ffffff", "base_color_map": "soot", "metallic": 0.3, "roughness": 0.95},
            "textures": {"soot": {"source": noise(31, "#141210", "#3b3430", 6)}},
            "uv": box(2.0),
        },
        {
            "id": "crate-pine",
            "name": "Crate pine",
            "description": "Supply crates: planed pine boards with dark seams (CAD material Pine).",
            "cad_material": "Pine",
            "surface": {"base_color": "#ffffff", "base_color_map": "grain", "roughness": 0.8},
            "textures": {"grain": {"source": noise(37, "#8a6a3e", "#b58d55", 14)}},
            "uv": box(1.2),
        },
        {
            "id": "arena-concrete",
            "name": "Arena concrete",
            "description": "The arena's apron and wall: weathered concrete (CAD material Concrete).",
            "cad_material": "Concrete",
            "surface": {"base_color": "#ffffff", "base_color_map": "grain", "roughness": 0.95},
            "textures": {"grain": {"source": noise(17, "#6b6656", "#857f6c", 12)}},
            "uv": box(8.0),
        },
        {
            "id": "bunker-concrete",
            "name": "Bunker concrete",
            "description": "Bunkers: board-marked grey concrete (CAD material Concrete).",
            "cad_material": "Concrete",
            "surface": {"base_color": "#ffffff", "base_color_map": "grain", "roughness": 0.9},
            "textures": {"grain": {"source": noise(19, "#85827a", "#a19d92", 10)}},
            "uv": box(2.0),
        },
        {
            "id": "granite",
            "name": "Granite",
            "description": "Boulders: speckled grey granite (CAD material Granite).",
            "cad_material": "Granite",
            "surface": {"base_color": "#ffffff", "base_color_map": "speckle", "roughness": 0.85},
            "textures": {"speckle": {"source": noise(23, "#5f5a52", "#8e887c", 24)}},
            "uv": box(1.5),
        },
        {
            "id": "trap-steel",
            "name": "Rusty steel",
            "description": "Tank traps: rusted structural steel (CAD material Steel).",
            "cad_material": "Steel",
            "surface": {"base_color": "#ffffff", "base_color_map": "rust", "metallic": 0.5, "roughness": 0.8},
            "textures": {"rust": {"source": noise(29, "#5b3a24", "#7e5232", 9)}},
            "uv": box(0.6),
        },
    ]
    gauges = (
        ("hud-armour", "#3ccf4e", [0.05, 0.6, 0.08], "Armour gauge"),
        ("hud-reload", "#f2b233", [0.9, 0.45, 0.03], "Reload gauge"),
        ("hud-score", "#f2e6c0", [0.9, 0.8, 0.5], "Score gauge"),
    )
    for mid, colour, glow, name in gauges:
        out.append({"id": mid, "name": name, "description": "A driver's gauge bar: flat, glowing.", "cad_material": "ABS Plastic", "surface": {"base_color": colour, "emission": glow, "emission_strength": 1.5, "roughness": 1.0}})
    return out


def dump(obj):
    return json.dumps(obj, indent=1) + "\n"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true", help="fail if game.json or materials/ would change")
    a = ap.parse_args()
    files = {"game.json": dump(build_game())}
    for m in materials():
        files[f"materials/{m['id']}.json"] = dump(m)
    stale = []
    for rel, text in files.items():
        path = os.path.join(GAME, rel)
        old = open(path).read() if os.path.exists(path) else None
        if old != text:
            stale.append(rel)
            if not a.check:
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w") as f:
                    f.write(text)
    if a.check and stale:
        print("stale: " + ", ".join(stale) + " (run games/tools/iron_tread_game.py)")
        sys.exit(1)
    print(("stale: " if a.check else "wrote: ") + (", ".join(stale) or "nothing"))


if __name__ == "__main__":
    main()
