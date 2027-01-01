#!/usr/bin/env python3
"""Writes games/player-demo/game.json: the standalone player's runtime demo.

A light tank (a real SolidCraft design) on a turntable that a Logic Graph turns, a boulder that
a TypeScript behaviour moves, on the Brickyard arena floor, with a sun and a camera.
See docs/game-engine/wiki/player.md ("The runtime demo").
"""
import json
import math
import os

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "player-demo", "game.json")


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


def action(name, pos, neg=()):
    return {"name": name, "positive": list(pos), "negative": list(neg)}


eye = [10.5, -12.0, 7.5]
sun_from = [6.0, -4.0, 12.0]
objects = [
    obj(1, "Camera", tf(eye, look(eye, [0.6, 0.4, 0.6])), [
        {"type": "camera", "projection": {"perspective": {"fov_y": math.radians(45)}}, "near": 0.1, "far": 500.0, "priority": 0,
         "viewport": [0.0, 0.0, 1.0, 1.0], "clear_color": [0.05, 0.06, 0.08, 1.0]}]),
    obj(2, "Sun", tf(sun_from, look(sun_from, [0.0, 0.0, 0.0])), [
        {"type": "light", "kind": "directional", "color": [1.0, 0.97, 0.92], "intensity": 9000.0, "range": 50.0, "spot_angle": 0.6, "shadows": True}]),
    # The Brickyard arena (0.86 × 1.03 m) scaled up into a yard floor.
    obj(3, "Yard", tf((0.0, 0.0, -0.12), s=(16.0, 14.0, 3.0)), [cad("models/arena.sc"), material("concrete")]),
    # The turntable: an empty the Logic Graph turns; the tank sits on it, centred.
    obj(4, "Turntable", tf(), [{"type": "behaviour", "source": "graph", "graph": "turntable", "properties": {"speed": 0.6}, "enabled": True}]),
    obj(5, "Light tank", tf((-1.0, 0.0, 0.0)), [cad("models/light-tank.sc"), material("camo")], parent=4),
    obj(6, "Boulder", tf((4.0, 1.5, 0.0), s=(0.55, 0.55, 0.55)), [
        cad("models/boulder.sc"), material("#8c8478"),
        {"type": "behaviour", "source": "script", "language": "type_script", "entry": "mover", "properties": {"speed": 3.0, "limit": 6.0}, "enabled": True}]),
]
game = {
    "format": "solidcraft-game/1",
    "name": "SolidCraft Player demo",
    "version": "0.1.0",
    "start_scene": "yard",
    "scenes": [{"name": "yard", "settings": {"gravity": [0.0, 0.0, -9.81], "fixed_dt": 1.0 / 60.0, "ambient": [0.12, 0.13, 0.15], "environment": None},
                "objects": objects}],
    "prefabs": [],
    "input": {"actions": [
        action("boost", ["key:Space", "mouse:left", "pad:south"]),
        action("move_x", ["key:D", "key:Right", "axis:pad_left_x"], ["key:A", "key:Left"]),
        action("move_y", ["key:W", "key:Up", "axis:pad_left_y"], ["key:S", "key:Down"]),
    ]},
}
with open(OUT, "w") as f:
    json.dump(game, f, indent=2)
    f.write("\n")
print("wrote", os.path.relpath(OUT))
