"""Physics sandbox: writes games/physics-sandbox/game.json and materials/*.json.

A yard with two CAD assemblies whose joints the physics bridge runs as motors, and loose bodies
to play with (docs/game-engine/wiki/games/physics-sandbox.md):

- a jib crane (models/crane.sc): slew, luff and hoist joints, driven by keys through joint
  motors; its hook grabs a crate with a fixed joint and lets it go again;
- a trebuchet (models/trebuchet.sc): its arm is held cocked by a joint motor and, let go, is
  swung by the hanging counterweight on its own hinge, throwing the stone ball from its tray;
- towers and walls of stacked crates (models/crate.sc), which stand until something hits them.

Each assembly is a rig of objects, as Iron Tread's tanks are: a pivot object sits on every CAD
joint's origin and carries a dynamic body with a scene joint (the CAD joint's axis and limits),
and the part's mesh hangs under it at minus that origin. The joints are read from
models/manifest.json, so a joint moved in physics_sandbox.py moves here when the models are
rebuilt and this is run again. Colliders are boxes and a sphere: exact for these shapes, and no
bake is needed for them.

    python3 games/tools/physics_sandbox_game.py           # write game.json and materials/
    python3 games/tools/physics_sandbox_game.py --check   # fail if they are stale

Standard library only. Metres; +X forward, +Y left, +Z up, the ground at Z = 0.
"""

import argparse
import json
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
GAME = os.path.join(HERE, "..", "physics-sandbox")
MM = 1000.0

CRANE_AT = [0.0, 0.0]
TREBUCHET_AT = [-4.0, -12.0]
# Crate towers (x, y, height) and a wall (x, y0, columns, rows) for the trebuchet to hit.
TOWERS = [(7.5, 0.0, 4), (5.3, 5.3, 3), (0.0, 7.5, 5), (5.3, -5.3, 2)]
WALL = (-20.0, -12.0, 5, 4)
CRATE = 0.5  # the crate design's edge, metres (its band is 0.52)
GAP = 0.01


def rnd(v, nd=5):
    if isinstance(v, (list, tuple)):
        return [rnd(x, nd) for x in v]
    if isinstance(v, float):
        v = round(v, nd)
        if v == 0:
            return 0.0
    return v


def tf(t=(0.0, 0.0, 0.0), rot=None):
    out = {"translation": rnd([float(x) for x in t])}
    if rot is not None:
        out["rotation"] = rnd(rot)
    return out


def quat_z(a):
    return [0.0, 0.0, math.sin(a / 2), math.cos(a / 2)]


def normalize(v):
    n = math.sqrt(sum(x * x for x in v))
    return [x / n for x in v]


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def look(eye, target):
    """The rotation that points a camera's -Z from eye at target, +Z up."""
    z = normalize([e - t for e, t in zip(eye, target)])
    x = normalize(cross([0.0, 0.0, 1.0], z))
    y = cross(z, x)
    m00, m01, m02, m10, m11, m12, m20, m21, m22 = x[0], y[0], z[0], x[1], y[1], z[1], x[2], y[2], z[2]
    tr = m00 + m11 + m22
    if tr > 0:
        s = math.sqrt(tr + 1.0) * 2
        return [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    if m00 > m11 and m00 > m22:
        s = math.sqrt(1.0 + m00 - m11 - m22) * 2
        return [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    if m11 > m22:
        s = math.sqrt(1.0 + m11 - m00 - m22) * 2
        return [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    s = math.sqrt(1.0 + m22 - m00 - m11) * 2
    return [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]


def cad(design, part=""):
    c = {"type": "cad_model", "design": f"models/{design}.sc", "keep_joints": True}
    if part:
        c["part"] = part
    return c


def mat(mid):
    return {"type": "material", "id": mid}


def box(half, friction=None):
    c = {"type": "collider", "shape": {"shape": "box", "half_extents": rnd(half)}}
    if friction is not None:
        c["friction"] = friction
    return c


def body(kind, mass=None, **extra):
    b = {"type": "rigid_body", "kind": kind}
    if mass is not None:
        b["mass"] = rnd(mass, 1)
    b.update(extra)
    return b


def joint(name, kind, axis, limits=None):
    data = {"name": name, "kind": kind, "axis": axis}
    if limits is not None:
        data["limits"] = rnd(limits, 5)
    return {"type": "custom", "kind": "joint", "data": data}


def ts(entry, **props):
    return {"type": "behaviour", "source": "script", "language": "type_script", "entry": f"scripts/{entry}.ts", "properties": props}


def manifest():
    with open(os.path.join(GAME, "models", "manifest.json")) as f:
        return json.load(f)["designs"]


class Scene:
    def __init__(self):
        self.objects = []

    def add(self, name, transform, components=(), tags=(), parent=0):
        oid = len(self.objects) + 1
        o = {"id": oid, "name": name, "transform": transform, "components": list(components)}
        if parent:
            o["parent"] = parent
        if tags:
            o["tags"] = list(tags)
        self.objects.append(o)
        return oid


def joint_limits(j):
    """A manifest joint's limits in radians or metres."""
    lim = j.get("limits")
    if not lim:
        return None
    if j.get("unit") == "deg":
        return [math.radians(lim[0]), math.radians(lim[1])]
    if j.get("unit") == "mm":
        return [lim[0] / MM, lim[1] / MM]
    return lim


def rig(scene, designs, design, name, at, base_colliders, parts, tags):
    """An assembly as pivots on its joints. parts: (joint name, part, mesh material, colliders as
    (centre in the design's frame in m, half extents)). Returns {joint name: pivot id, "root": id}."""
    info = designs[design]
    joints = {j["name"]: j for j in info["joints"]}
    masses = {c["name"]: c["mass_kg"] for c in info["components"]}
    ground_part = next(c["name"] for c in info["components"] if c["name"] not in {j["b"] for j in info["joints"]})
    root = scene.add(name, tf([at[0], at[1], 0.0]), [body("static")], tags)
    scene.add(ground_part.split(":")[0], tf(), [cad(design, ground_part), mat(base_colliders[0])], parent=root)
    for i, (centre, half) in enumerate(base_colliders[1], start=1):
        scene.add(f"{name} frame collider {i}", tf(centre), [box(half)], parent=root)
    ids = {"root": root}
    origin_of = {}
    for jname, part, material, colliders in parts:
        j = joints[jname]
        o = [v / MM for v in j["origin_mm"]]
        parent_joint = next((p for p, pp, _, _ in parts if pp == j["a"]), None)
        parent = ids[parent_joint] if parent_joint else root
        base = origin_of.get(parent_joint, [0.0, 0.0, 0.0])
        kind = {"revolute": "revolute", "slider": "slider"}[j["type"]]
        pivot = scene.add(
            f"{jname} pivot",
            tf([a - b for a, b in zip(o, base)]),
            [body("dynamic", masses[part], angular_damping=0.2), joint(jname, kind, j["axis"], joint_limits(j))],
            parent=parent,
        )
        scene.add(part.split(":")[0], tf([-v for v in o]), [cad(design, part), mat(material)], parent=pivot)
        for k, (centre, half) in enumerate(colliders, start=1):
            scene.add(f"{jname} collider {k}", tf([c - v for c, v in zip(centre, o)]), [box(half)], parent=pivot)
        ids[jname] = pivot
        origin_of[jname] = o
    return ids


def build_game():
    designs = manifest()
    s = Scene()
    eye = [-16.0, -24.0, 12.0]
    s.add("Camera", tf(eye, look(eye, [-2.0, -2.0, 2.0])), [{"type": "camera", "projection": {"perspective": {"fov_y": 0.9}}, "near": 0.1, "far": 800.0, "priority": 10, "clear_color": [0.62, 0.72, 0.84, 1.0]}])
    s.add("Sun", tf([0, 0, 40], [0.25, 0.3, 0.3, 0.87]), [{"type": "light", "kind": "directional", "color": [1.0, 0.96, 0.9], "intensity": 50000.0, "shadows": True}])
    yard = s.add("Yard", tf(), [cad("yard"), mat("yard-concrete"), body("static")], ["ground"])
    s.add("Yard collider", tf([0, 0, -0.15]), [box([30.0, 30.0, 0.15])], ["ground"], parent=yard)

    # The crane: boxes for its base, tower, jib (with the ballast) and hook block, in its frame.
    crane = rig(
        s,
        designs,
        "crane",
        "Crane",
        CRANE_AT,
        ("crane-concrete", [([0.0, 0.0, 0.2], [0.6, 0.6, 0.2])]),
        [
            ("Slew", "Tower:1", "crane-yellow", [([0.0, 0.0, 2.91], [0.25, 0.25, 2.5]), ([0.0, 0.0, 5.55], [0.15, 0.15, 0.14])]),
            ("Luff", "Jib:1", "crane-yellow", [([3.25, 0.0, 6.1], [4.75, 0.2, 0.2]), ([-1.0, 0.0, 6.55], [0.4, 0.3, 0.25])]),
            ("Hoist", "Hook:1", "hook-steel", [([7.5, 0.0, 5.69], [0.2, 0.2, 0.2]), ([7.5, 0.0, 5.46], [0.3, 0.3, 0.03])]),
        ],
        ["crane"],
    )
    hook_tag = next(o for o in s.objects if o["id"] == crane["Hoist"])
    hook_tag["tags"] = ["hook"]
    s.objects[crane["root"] - 1]["components"].append(
        ts("crane", slew_rate=0.35, luff_rate=0.15, hoist_rate=0.8, slew_force=4.0e6, luff_force=1.2e7, hoist_force=2.0e5, reach=0.9)
    )

    # The trebuchet: frame (base and two uprights), arm (beam, tray and its rims), counterweight.
    treb = rig(
        s,
        designs,
        "trebuchet",
        "Trebuchet",
        TREBUCHET_AT,
        ("pine", [([0.0, 0.0, 0.1], [1.5, 0.8, 0.1]), ([0.0, 0.5, 1.65], [0.1, 0.1, 1.45]), ([0.0, -0.5, 1.65], [0.1, 0.1, 1.45])]),
        [
            (
                "Arm pivot",
                "Arm:1",
                "pine",
                [
                    ([1.5, 0.0, 3.0], [3.0, 0.1, 0.1]),
                    ([4.25, 0.0, 3.12], [0.25, 0.25, 0.02]),
                    ([4.25, -0.23, 3.17], [0.25, 0.02, 0.03]),
                    ([4.25, 0.23, 3.17], [0.25, 0.02, 0.03]),
                    ([4.02, 0.0, 3.17], [0.02, 0.21, 0.03]),
                    ([4.48, 0.0, 3.17], [0.02, 0.21, 0.03]),
                ],
            ),
            ("Counterweight hinge", "Counterweight:1", "granite", [([-1.4, 0.0, 1.8], [0.35, 0.3, 0.35]), ([-1.4, 0.0, 2.5], [0.05, 0.05, 0.35])]),
        ],
        ["trebuchet"],
    )
    tray = [TREBUCHET_AT[0] + 4.25, TREBUCHET_AT[1], 3.14 + 0.15 + 0.01]
    stone_mass = designs["stone"]["mass_kg"]
    s.add(
        "Stone",
        tf(tray),
        [cad("stone"), mat("granite"), body("dynamic", stone_mass), {"type": "collider", "shape": {"shape": "sphere", "radius": 0.15}}, ts("stone")],
        ["stone"],
    )
    s.objects[treb["root"] - 1]["components"].append(
        ts("trebuchet", cocked=-0.33, tray=[4.25, 0.0, 3.3], arm_force=6.0e4, stone="Stone")
    )

    # Crates: towers round the crane, and a wall in the trebuchet's line of fire (it throws
    # toward -X, over its own frame).
    crate_mass = designs["crate"]["mass_kg"]
    n = 0

    def crate(x, y, level):
        nonlocal n
        n += 1
        s.add(
            f"Crate {n}",
            tf([x, y, CRATE / 2 + level * (CRATE + GAP) + GAP]),
            [cad("crate"), mat("crate-pine"), body("dynamic", crate_mass), box([CRATE / 2] * 3, friction=0.7)],
            ["crate"],
        )

    for x, y, height in TOWERS:
        for level in range(height):
            crate(x, y, level)
    wx, wy, cols, rows = WALL
    for row in range(rows):
        for c in range(cols):
            crate(wx, wy + (c - (cols - 1) / 2) * (CRATE + 0.02) + (0.25 if row % 2 else 0.0), row)

    s.add("Sandbox", tf(), [ts("sandbox")], ["rules"])

    return {
        "format": "solidcraft-game/1",
        "name": "Physics sandbox",
        "version": "0.1.0",
        "start_scene": "yard",
        "input": {"actions": actions()},
        "prefabs": [],
        "scenes": [{"name": "yard", "settings": {"gravity": [0.0, 0.0, -9.81], "fixed_dt": rnd(1 / 60), "ambient": [0.33, 0.34, 0.38]}, "objects": s.objects}],
    }


def actions():
    a = lambda name, pos, neg=(): {"name": name, "positive": list(pos), "negative": list(neg)}  # noqa: E731
    return [
        a("slew", ["key:J", "key:Left"], ["key:L", "key:Right"]),
        a("luff", ["key:I", "key:Up"], ["key:K", "key:Down"]),
        a("hoist", ["key:O"], ["key:U"]),
        a("grab", ["key:G", "pad:south"]),
        a("fire", ["key:T", "key:Space"]),
        a("reload", ["key:R"]),
        a("camera", ["key:C", "pad:north"]),
    ]


def materials():
    noise = lambda seed, a, b, scale=8: {"kind": "procedural", "pattern": {"type": "noise", "scale": scale, "octaves": 3, "seed": seed, "a": a, "b": b}, "size": 256}  # noqa: E731
    box_uv = lambda size: {"projection": {"type": "box", "origin": [0, 0, 0], "size": size}}  # noqa: E731
    return [
        {"id": "yard-concrete", "name": "Yard concrete", "description": "The yard's slab: weathered concrete (CAD material Concrete).", "cad_material": "Concrete",
         "surface": {"base_color": "#ffffff", "base_color_map": "grain", "roughness": 0.95}, "textures": {"grain": {"source": noise(41, "#7d7a70", "#979389", 12)}}, "uv": box_uv(6.0)},
        {"id": "crane-concrete", "name": "Crane footing", "description": "The crane's cast footing (CAD material Concrete).", "cad_material": "Concrete",
         "surface": {"base_color": "#8d8a80", "roughness": 0.9}},
        {"id": "crane-yellow", "name": "Crane paint", "description": "Tower and jib: yellow enamel on structural steel (CAD material Steel).", "cad_material": "Steel",
         "surface": {"base_color": "#e0b020", "metallic": 0.3, "roughness": 0.5}},
        {"id": "hook-steel", "name": "Hook steel", "description": "The hook block: dark forged steel (CAD material Steel).", "cad_material": "Steel",
         "surface": {"base_color": "#3a3c40", "metallic": 0.9, "roughness": 0.4}},
        {"id": "pine", "name": "Pine", "description": "The trebuchet's frame and arm: planed pine (CAD material Pine).", "cad_material": "Pine",
         "surface": {"base_color": "#ffffff", "base_color_map": "grain", "roughness": 0.8}, "textures": {"grain": {"source": noise(43, "#7a5a32", "#a57d48", 18)}}, "uv": box_uv(1.0)},
        {"id": "granite", "name": "Granite", "description": "Counterweight and stone ball (CAD material Granite).", "cad_material": "Granite",
         "surface": {"base_color": "#ffffff", "base_color_map": "speckle", "roughness": 0.85}, "textures": {"speckle": {"source": noise(47, "#5f5a52", "#8e887c", 24)}}, "uv": box_uv(1.0)},
        {"id": "crate-pine", "name": "Crate pine", "description": "Crates: pine boards with a steel band (CAD material Pine).", "cad_material": "Pine",
         "surface": {"base_color": "#ffffff", "base_color_map": "grain", "roughness": 0.8}, "textures": {"grain": {"source": noise(53, "#8a6a3e", "#b58d55", 14)}}, "uv": box_uv(0.5)},
    ]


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
        print("stale: " + ", ".join(stale) + " (run games/tools/physics_sandbox_game.py)")
        sys.exit(1)
    print(("stale: " if a.check else "wrote: ") + (", ".join(stale) or "nothing"))


if __name__ == "__main__":
    main()
