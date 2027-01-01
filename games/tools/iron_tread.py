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


def shell():
    s = Script("Iron Tread shell")
    # A 120 mm practice round, pointing along +X with its base at the origin: a steel body
    # with a brass driving band and an ogive nose (cone). The game scales it up so it reads
    # at range, and flies it nose first.
    d, body_l, nose_l = 120, 380, 220
    s.cylinder("Shell", d, body_l, [0, 0, 0], axis=(1, 0, 0))
    s.cmd("solid.cone", radius=d / 2, top_radius=8, height=nose_l, base=[body_l, 0, 0], axis=[1, 0, 0], operation="join", targets=["Shell"], name="Shell nose")
    s.cylinder("Driving band", d + 10, 30, [40, 0, 0], axis=(1, 0, 0), op="join", targets=["Shell"], name="Driving band")
    s.material(["Shell"], "Steel")
    s.colour(["Shell"], "#c9a227", 0.8, 0.35)
    return s


def blast():
    s = Script("Iron Tread blast")
    # The fireball of a hit, as a 1 m sphere; the game grows and removes it.
    s.sphere("Blast", 500, [0, 0, 0])
    s.colour(["Blast"], "#ff8a1f", 0.0, 1.0)
    return s


def arena():
    s = Script("Iron Tread arena")
    # A 160 x 160 m concrete apron with a 2 m wall round it, the ground at Z = 0.
    size, wall, wall_h, slab = 160000, 1000, 2000, 500
    s.box("Ground", size, size, slab, corner=[-size / 2, -size / 2, -slab])
    h = size / 2
    s.box("Wall N", size + 2 * wall, wall, wall_h, corner=[-h - wall, h, 0])
    s.box("Wall S", size + 2 * wall, wall, wall_h, corner=[-h - wall, -h - wall, 0])
    s.box("Wall E", wall, size, wall_h, corner=[h, -h, 0])
    s.box("Wall W", wall, size, wall_h, corner=[-h - wall, -h, 0])
    walls = ["Wall N", "Wall S", "Wall E", "Wall W"]
    s.material(["Ground"] + walls, "Concrete")
    s.colour(["Ground"], "#6f6a57", 0.0, 0.95)
    s.colour(walls, "#9a968c", 0.0, 0.9)
    return s


def bar():
    s = Script("Iron Tread gauge bar")
    # One bar of the driver's gauges (armour, reload, score): 1 m long from X = 0, so the game
    # sets a gauge's reading by scaling X.
    s.box("Bar", 1000, 100, 100, corner=[0, -50, -50])
    s.material(["Bar"], "ABS Plastic")
    s.colour(["Bar"], "#e0b040", 0.0, 0.6)
    return s


def supply_crate():
    s = Script("Iron Tread supply crate")
    # A 1.2 m crate of pine boards, centred on the origin (the game's box collider is the same
    # cube): a box with a raised frame of battens round its edges.
    e, b = 1200, 60
    h = e / 2
    # The core stands 20 mm proud of the battens' inner faces, so every batten overlaps it.
    s.box("Crate", e - 40, e - 40, e - 40, center=[0, 0, 0])
    for i, (cx, cy) in enumerate(((-1, -1), (-1, 1), (1, -1), (1, 1)), start=1):
        s.box(f"Post {i}", b, b, e, corner=[cx * (h - b / 2) - b / 2, cy * (h - b / 2) - b / 2, -h], op="join", targets=["Crate"], name=f"Post {i}")
    for z, level in ((-h, "low"), (h - b, "high")):
        s.box(f"Rail front {level}", e - 2 * b, b, b, corner=[-h + b, -h, z], op="join", targets=["Crate"], name=f"Rail front {level}")
        s.box(f"Rail back {level}", e - 2 * b, b, b, corner=[-h + b, h - b, z], op="join", targets=["Crate"], name=f"Rail back {level}")
        s.box(f"Rail left {level}", b, e - 2 * b, b, corner=[-h, -h + b, z], op="join", targets=["Crate"], name=f"Rail left {level}")
        s.box(f"Rail right {level}", b, e - 2 * b, b, corner=[h - b, -h + b, z], op="join", targets=["Crate"], name=f"Rail right {level}")
    s.material(["Crate"], "Pine")
    s.colour(["Crate"], "#a07a45", 0.0, 0.85)
    return s


DESIGNS = {
    "heavy-tank": heavy_tank,
    "light-tank": light_tank,
    "boulder": rock,
    "bunker": bunker,
    "tank-trap": tank_trap,
    "shell": shell,
    "blast": blast,
    "arena": arena,
    "bar": bar,
    "crate": supply_crate,
}
