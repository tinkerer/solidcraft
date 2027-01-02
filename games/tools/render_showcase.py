#!/usr/bin/env python3
"""Writes games/render-showcase: the game renderer's materials, environment map, bloom, glass and
anti-aliasing on real SolidCraft designs.

Each part is its own design (models/src/<name>.json, built with
`solidcraft-cli run models/src/<name>.json --save models/<name>.sc`): a polished steel sphere, a
brushed aluminium block, a rubber wheel, a painted metal box with a glowing indicator, a glass
cylinder (CAD material `Glass`, no game material: it refracts by default) in front of a
checkered panel, thin rods for anti-aliasing, on a floor. The scene is lit by the original
`showroom-ribbons` environment (assets/render/starter/environments) with bloom on.

    python3 games/tools/render_showcase.py            # write the scripts, materials and game.json
    SOLIDCRAFT_CLI=... python3 games/tools/render_showcase.py --build   # and build the designs

See docs/game-engine/wiki/rendering.md ("The render showcase").
"""
import json
import math
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from sc import Script  # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
GAME = os.path.join(REPO, "games", "render-showcase")
ENV = "showroom-ribbons.hdr"


# The game.json helpers of player_demo.py (which writes its game when imported).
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


def cad(design):
    return {"type": "cad_model", "design": design, "part": "", "configuration": None, "keep_joints": False, "tolerance_mm": 0.0}


def material(mid):
    return {"type": "material", "id": mid, "face_overrides": []}


def part(name, title, build):
    s = Script(title)
    build(s)
    return name, s


def designs():
    out = []
    out.append(part("steel-sphere", "Polished steel sphere", lambda s: (
        s.sphere("Sphere", 200, [0, 0, 200]), s.material(["Sphere"], "Steel"))))
    out.append(part("alu-block", "Brushed aluminium block", lambda s: (
        s.box("Block", 340, 340, 340, center=[0, 0, 170]), s.material(["Block"], "Aluminum"))))
    out.append(part("rubber-wheel", "Rubber wheel", lambda s: (
        s.cylinder("Wheel", 440, 160, [0, -80, 220], axis=[0, 1, 0]), s.material(["Wheel"], "Rubber"))))
    out.append(part("painted-box", "Painted metal box", lambda s: (
        s.box("Box", 380, 260, 300, center=[0, 0, 150]), s.material(["Box"], "Steel"))))
    out.append(part("indicator", "Indicator lamp", lambda s: (
        s.cylinder("Lamp", 70, 45, [0, 0, 0]), s.material(["Lamp"], "Steel"))))
    out.append(part("glass-cylinder", "Glass cylinder", lambda s: (
        s.cylinder("Glass", 360, 520, [0, 0, 0]), s.material(["Glass"], "Glass"))))
    out.append(part("panel", "Checkered panel", lambda s: (
        s.box("Panel", 2600, 30, 1300, center=[0, 0, 650]), s.material(["Panel"], "Aluminum"))))
    def rods(s):
        for i, tilt in enumerate([-0.5, -0.2, 0.15, 0.45]):
            axis = [math.sin(tilt), 0.0, math.cos(tilt)]
            s.cylinder(f"Rod{i}", 8, 1100, [i * 90, 0, 0], axis=axis)
        s.material([f"Rod{i}" for i in range(4)], "Steel")
    out.append(part("rods", "Thin rods", rods))
    out.append(part("floor", "Floor", lambda s: (
        s.box("Floor", 6000, 4000, 20, center=[0, 0, -10]), s.material(["Floor"], "Concrete"))))
    return out


def mat(mid, name, surface, textures=None, uv=None, cad_material=None):
    m = {"id": mid, "name": name, "description": name + " (render showcase).", "surface": surface}
    if cad_material:
        m["cad_material"] = cad_material
    if textures:
        m["textures"] = textures
    if uv:
        m["uv"] = uv
    return m


def materials():
    box_uv = lambda size: {"projection": {"type": "box", "origin": [0, 0, 0], "size": size}}
    return [
        mat("polished-steel", "Polished steel", {"base_color": "#d9dbde", "metallic": 1.0, "roughness": 0.06}, cad_material="Steel"),
        mat("brushed-aluminium", "Brushed aluminium", {"base_color": "#ffffff", "base_color_map": "brushed", "metallic": 1.0, "roughness": 0.32},
            textures={"brushed": {"source": {"kind": "procedural", "pattern": {"type": "brushed_metal", "base": "#e4e6e9", "streaks": 0.6, "seed": 7}, "size": 512}}},
            uv=box_uv(0.4), cad_material="Aluminum"),
        mat("rubber", "Black rubber", {"base_color": "#1d1d1f", "metallic": 0.0, "roughness": 0.92}, cad_material="Rubber"),
        mat("painted-metal", "Red painted metal", {"base_color": "#b3261e", "metallic": 0.0, "roughness": 0.3, "clearcoat": 0.8}, cad_material="Steel"),
        mat("indicator", "Green indicator", {"base_color": "#0c2a10", "roughness": 0.2, "emission": [0.25, 1.0, 0.35], "emission_strength": 10.0}),
        mat("checker-panel", "Checkered panel", {"base_color": "#ffffff", "base_color_map": "checker", "roughness": 0.6},
            textures={"checker": {"source": {"kind": "procedural", "pattern": {"type": "checker", "cells": 16, "a": "#f2f2f2", "b": "#202226"}, "size": 512}}},
            uv=box_uv(1.3)),
        mat("floor", "Dark floor", {"base_color": "#3a3b3e", "roughness": 0.55}, cad_material="Concrete"),
    ]


def game_json():
    eye = [0.35, -3.6, 1.25]
    sun_from = [-3.0, -4.0, 6.0]
    objs = [
        obj(1, "Camera", tf(eye, look(eye, [0.15, 0.25, 0.35])), [
            {"type": "camera", "projection": {"perspective": {"fov_y": math.radians(38)}}, "near": 0.05, "far": 100.0, "priority": 0,
             "viewport": [0.0, 0.0, 1.0, 1.0], "clear_color": [0.05, 0.06, 0.08, 1.0]}]),
        obj(2, "Sun", tf(sun_from, look(sun_from, [0.0, 0.0, 0.0])), [
            {"type": "light", "kind": "directional", "color": [1.0, 0.96, 0.9], "intensity": 4000.0, "range": 50.0, "spot_angle": 0.6, "shadows": True}]),
        obj(3, "Floor", tf(), [cad("models/floor.sc"), material("floor")]),
        obj(4, "Panel", tf((0.2, 1.15, 0.0)), [cad("models/panel.sc"), material("checker-panel")]),
        obj(5, "Steel sphere", tf((-1.25, 0.0, 0.0)), [cad("models/steel-sphere.sc"), material("polished-steel")]),
        obj(6, "Aluminium block", tf((-0.7, 0.05, 0.0), r=(0.0, 0.0, math.sin(0.2), math.cos(0.2))), [cad("models/alu-block.sc"), material("brushed-aluminium")]),
        obj(7, "Rubber wheel", tf((-0.15, -0.05, 0.0)), [cad("models/rubber-wheel.sc"), material("rubber")]),
        obj(8, "Painted box", tf((0.95, 0.0, 0.0), r=(0.0, 0.0, math.sin(-0.15), math.cos(-0.15))), [cad("models/painted-box.sc"), material("painted-metal")]),
        obj(9, "Indicator", tf((0.95, 0.0, 0.3)), [cad("models/indicator.sc"), material("indicator")]),
        # CAD material Glass and no game material: drawn as refracting glass by default.
        obj(10, "Glass cylinder", tf((0.42, 0.45, 0.0)), [cad("models/glass-cylinder.sc")]),
        obj(11, "Rods", tf((1.35, 0.45, 0.0)), [cad("models/rods.sc"), material("polished-steel")]),
    ]
    settings = {
        "gravity": [0.0, 0.0, -9.81], "fixed_dt": 1.0 / 60.0, "ambient": [0.15, 0.15, 0.16],
        "environment": "textures/" + ENV, "environment_intensity": 1.0, "environment_rotation": 0.6,
        "environment_background": True, "environment_blur": 0.2,
        "bloom": {"enabled": True, "threshold": 1.2, "knee": 0.4, "intensity": 0.6, "radius": 1.0},
    }
    return {
        "format": "solidcraft-game/1", "name": "SolidCraft render showcase", "version": "0.1.0", "start_scene": "showcase",
        "scenes": [{"name": "showcase", "settings": settings, "objects": objs}], "prefabs": [],
        "input": {"actions": []},
    }


def main():
    build = "--build" in sys.argv
    os.makedirs(os.path.join(GAME, "models", "src"), exist_ok=True)
    os.makedirs(os.path.join(GAME, "materials"), exist_ok=True)
    os.makedirs(os.path.join(GAME, "textures"), exist_ok=True)
    shutil.copyfile(os.path.join(REPO, "assets", "render", "starter", "environments", "exports", ENV), os.path.join(GAME, "textures", ENV))
    for name, s in designs():
        src = os.path.join(GAME, "models", "src", name + ".json")
        with open(src, "w") as f:
            json.dump({"title": s.title, "generator": "games/tools/render_showcase.py", **s.to_json()}, f, indent=1)
            f.write("\n")
        if build:
            cli = os.environ.get("SOLIDCRAFT_CLI", "solidcraft-cli")
            out = os.path.join(GAME, "models", name + ".sc")
            p = subprocess.run([cli, "run", src, "--save", out], capture_output=True, text=True, timeout=900)
            if p.returncode != 0:
                sys.exit(f"{name}: {p.stderr or p.stdout}")
            print("built", os.path.relpath(out, REPO))
    for m in materials():
        with open(os.path.join(GAME, "materials", m["id"] + ".json"), "w") as f:
            json.dump(m, f, indent=2)
            f.write("\n")
    with open(os.path.join(GAME, "game.json"), "w") as f:
        json.dump(game_json(), f, indent=2)
        f.write("\n")
    print("wrote", os.path.relpath(GAME, REPO))


if __name__ == "__main__":
    main()
