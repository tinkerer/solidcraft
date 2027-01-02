#!/usr/bin/env python3
"""Writes games/appearance-demo: three CAD parts whose looks come from their designs.

- models/plank.sc: a wooden plank with the `Wood - Oak Uniform PBR Preview` appearance and the
  starter surface SURF-028's maps (walnut grain) in its `Game` render setup;
- models/cover.sc: a cover with `ABS - Molded PBR` and SURF-033's maps (carbon twill);
- models/knob.sc: a copper knob with `Copper - Clean PBR` alone (no maps).

No object has a material component, so the player draws each part with the game material
`game build` makes of its design's look. See docs/game-engine/wiki/materials.md ("Upstream
appearances and textures").

The starter surfaces' images are embedded in the designs (`render.surface.import` into the
`Game` render setup), so any CLI can make and bake them:
    python3 games/tools/appearance_demo.py path/to/solidcraft-cli
The designs are written only when a CLI is given; game.json always is.
"""
import json
import math
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
GAME = os.path.join(HERE, "..", "appearance-demo")
STARTER = os.path.abspath(os.path.join(HERE, "..", "..", "assets", "render", "starter", "materials", "exports"))
# The starter surfaces' physical tiles (assets/render/starter/materials/manifest.json), mm.
TILE_MM = {"SURF-028": (240.0, 480.0), "SURF-033": (80.0, 80.0)}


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
        return [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    if m00 > m11 and m00 > m22:
        s = math.sqrt(1.0 + m00 - m11 - m22) * 2
        return [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    if m11 > m22:
        s = math.sqrt(1.0 + m11 - m00 - m22) * 2
        return [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    s = math.sqrt(1.0 + m22 - m00 - m11) * 2
    return [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]


def tf(t=(0.0, 0.0, 0.0), r=(0.0, 0.0, 0.0, 1.0)):
    return {"translation": list(t), "rotation": list(r), "scale": [1.0, 1.0, 1.0]}


def obj(i, name, transform, components):
    return {"id": i, "name": name, "parent": None, "transform": transform, "components": components, "tags": [], "active": True, "prefab": None}


def cad(design):
    return {"type": "cad_model", "design": design, "part": "", "configuration": None, "keep_joints": False, "tolerance_mm": 0.0}


def game():
    eye, target = [0.05, -0.95, 0.75], [0.05, 0.05, 0.0]
    sun_from = [0.6, -0.8, 1.2]
    objects = [
        obj(1, "Camera", tf(eye, look(eye, target)), [{
            "type": "camera", "projection": {"perspective": {"fov_y": 0.7}}, "near": 0.05, "far": 50.0, "priority": 0,
            "viewport": [0.0, 0.0, 1.0, 1.0], "clear_color": [0.16, 0.18, 0.21, 1.0]}]),
        obj(2, "Sun", tf(sun_from, look(sun_from, [0.0, 0.0, 0.0])), [{
            "type": "light", "kind": "directional", "color": [1.0, 0.97, 0.92], "intensity": 9000.0, "range": 10.0,
            "spot_angle": 0.6, "shadows": True}]),
        obj(3, "Plank", tf((-0.28, 0.0, 0.0)), [cad("models/plank.sc")]),
        obj(4, "Cover", tf((0.2, -0.05, 0.0)), [cad("models/cover.sc")]),
        obj(5, "Knob", tf((0.27, 0.3, 0.0)), [cad("models/knob.sc")]),
    ]
    scene = {"name": "shelf", "settings": {"gravity": [0.0, 0.0, -9.81], "fixed_dt": 1.0 / 60.0, "ambient": [0.25, 0.26, 0.28],
                                           "environment": None}, "objects": objects}
    return {"format": "solidcraft-game/1", "name": "Appearance demo", "version": "0.1.0", "start_scene": "shelf",
            "scenes": [scene], "prefabs": [], "input": {"actions": []}}


def design(body, shape, material, appearance, surface=None):
    """A command script for one design: a body, its engineering material, its look and maps."""
    commands = [
        {"command": shape[0], "params": dict(shape[1], body_name=body)},
        {"command": "material.assign", "params": {"bodies": [body], "material": material}},
        {"command": "appearance.assign", "params": {"bodies": [body], "appearance": appearance}},
    ]
    if surface:
        # The starter surface's own images, embedded in the design (so any build bakes them, with
        # or without the bundled render library), laid at its physical repeat times `scale`.
        folder = os.path.join(STARTER, surface["id"])
        u, v = (t * surface.get("scale", 1.0) for t in TILE_MM[surface["id"]])
        commands.append({"command": "render.surface.import", "params": {
            "name": "Game", "set": {"width": 64, "height": 64, "job": {"method": "gpu_path", "options": {}}},
            "body_index": 0, "body_name": body, "frame": {"origin": [0, 0, 0], "u": [u, 0, 0], "v": [0, v, 0]},
            "flip_v": True,
            "maps": {key: {"path": os.path.join(folder, f"{role}.png")} for key, role in [
                ("base_color_srgb", "base_color"), ("normal_opengl", "normal_open_gl"),
                ("roughness_linear", "roughness"), ("metallic_linear", "metallic")]},
            "provenance": {"author": "SolidCraft contributors", "source": f"assets/render/starter/materials/exports/{surface['id']}",
                           "license": "MIT OR Apache-2.0"}}})
    return {"commands": commands}


DESIGNS = {
    "plank": design("Plank", ("solid.box", {"length": 420, "width": 160, "height": 30, "corner": [-210, -80, 0]}),
                    "Oak", "Wood - Oak Uniform PBR Preview", {"id": "SURF-028", "scale": 0.5}),
    "cover": design("Cover", ("solid.box", {"length": 240, "width": 240, "height": 24, "corner": [-120, -120, 0]}),
                    "ABS Plastic", "ABS - Molded PBR", {"id": "SURF-033"}),
    "knob": design("Knob", ("solid.cylinder", {"base": [0, 0, 0], "axis": [0, 0, 1], "radius": 60, "height": 80}),
                   "Copper", "Copper - Clean PBR"),
}


def main():
    os.makedirs(os.path.join(GAME, "models"), exist_ok=True)
    with open(os.path.join(GAME, "game.json"), "w") as f:
        json.dump(game(), f, indent=2)
        f.write("\n")
    if len(sys.argv) < 2:
        return
    cli = sys.argv[1]
    for stem, script in DESIGNS.items():
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump(script, f)
        out = os.path.abspath(os.path.join(GAME, "models", f"{stem}.sc"))
        subprocess.run([cli, "run", f.name, "--save", out, "--quiet"], check=True)
        os.unlink(f.name)


if __name__ == "__main__":
    main()
