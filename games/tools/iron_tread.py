"""Iron Tread: the heavy and light tanks and the battlefield obstacles."""

import math

import tanks
from sc import Script


def heavy_tank():
    return tanks.tank(tanks.HEAVY)


def light_tank():
    return tanks.tank(tanks.LIGHT)


def _rock_section(n, rx, ry, z, seed, twist):
    """An irregular closed polygon: a deterministic wobble, no random numbers."""
    pts = []
    for k in range(n):
        a = twist + 2 * math.pi * k / n
        wobble = 1.0 + 0.16 * math.sin(3 * a + seed) + 0.09 * math.cos(5 * a + 2 * seed)
        pts.append((rx * wobble * math.cos(a), ry * wobble * math.sin(a)))
    return pts


def rock():
    s = Script("Iron Tread boulder")
    # Three irregular sections lofted into one boulder, about 2.6 m across and 1.5 m tall.
    sections = [
        (0, 1300, 1000, 0.0),
        (700, 1150, 950, 0.35),
        (1500, 450, 380, 0.8),
    ]
    names = []
    for i, (z, rx, ry, tw) in enumerate(sections, start=1):
        nm = f"Rock section {i}"
        s.sketch(nm, ([0, 0, z], [1, 0, 0], [0, 1, 0]))
        s.polyline(_rock_section(9, rx, ry, z, 1.3 * i, tw))
        s.finish()
        names.append({"sketch": nm})
    s.cmd("solid.loft", sections=names, operation="new", body_name="Boulder", name="Boulder")
    s.material(["Boulder"], "Granite")
    s.colour(["Boulder"], "#7d776c", 0.0, 0.95)
    return s


def bunker():
    s = Script("Iron Tread bunker")
    L, W, H, t = 5000, 4000, 2200, 400
    s.box("Bunker", L, W, H, corner=[-L / 2, -W / 2, 0])
    s.chamfer("Bunker roof chamfer", [[0, W / 2, H], [0, -W / 2, H], [L / 2, 0, H], [-L / 2, 0, H]], 500)
    s.shell("Bunker walls", [[0, 0, 0]], t, body="Bunker")
    # A firing slit in the front (+X) wall and a door in the back wall.
    s.box("Firing slit", 1200, 2600, 350, corner=[L / 2 - 800, -1300, 1300], op="cut", targets=["Bunker"])
    s.box("Door", 1200, 1000, 1900, corner=[-L / 2 - 200, -500, 0], op="cut", targets=["Bunker"])
    s.box("Bunker floor", L - 2 * t, W - 2 * t, 150, corner=[-L / 2 + t, -W / 2 + t, 0], op="join", targets=["Bunker"])
    s.material(["Bunker"], "Concrete")
    s.colour(["Bunker"], "#9a968c", 0.0, 0.9)
    return s


def tank_trap():
    s = Script("Iron Tread tank trap")
    # Three crossed steel beams, each turned so the trap stands on three points.
    L, b = 1800, 180
    s.box("Beam X", L, b, b, center=[0, 0, 0])
    s.box("Beam Y", b, L, b, center=[0, 0, 0], op="join", targets=["Beam X"], name="Beam Y")
    s.box("Beam Z", b, b, L, center=[0, 0, 0], op="join", targets=["Beam X"], name="Beam Z")
    s.cmd("body.rename", body="Beam X", name="Tank trap")
    # Stand it on a corner: turn the star so one diagonal points up, then lift it to the ground.
    s.cmd("solid.move", bodies=["Tank trap"], axis=[1, -1, 0], angle="54.7356 deg", origin=[0, 0, 0], name="Stand on three points")
    # The lowest corners are (900 + 180) / sqrt(3) mm below the centre after the turn.
    s.cmd("solid.move", bodies=["Tank trap"], translate=[0, 0, 623.538], name="Lift onto the ground")
    s.material(["Tank trap"], "Steel")
    s.colour(["Tank trap"], "#5b4a3a", 0.7, 0.6)
    return s


DESIGNS = {
    "heavy-tank": heavy_tank,
    "light-tank": light_tank,
    "boulder": rock,
    "bunker": bunker,
    "tank-trap": tank_trap,
}
