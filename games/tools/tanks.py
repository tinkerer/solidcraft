"""Tracked tanks as real assemblies, shared by Iron Tread and Foundry Front.

One builder, `tank(cfg)`, makes a whole tank from a configuration: a welded hull shelled to its
armour thickness, a turret on a yaw joint, a gun on a pitch joint with limits, road wheels,
idlers and drive sprockets on revolute joints, track bands and track guards. The sprocket of
each side drives its road wheels and idler through motion links, so driving one joint turns the
running gear at a common track speed.

The variants (`HEAVY`, `LIGHT`, `SCOUT`) are the same builder at other values: the design is
parametric through this generator. Every size below is millimetres.
"""

import math

from sc import Script, circle_pts, convex_hull

HEAVY = {
    "title": "Iron Tread heavy tank",
    "hull_length": 6800,
    "hull_width": 2300,
    "hull_height": 1100,
    "belly": 520,  # ground to hull bottom
    "glacis_low": 450,  # height of the nose where the lower and upper glacis meet
    "glacis_run": 1700,  # length of the upper glacis along X
    "armour": 50,
    "hull_material": "Steel",
    "track_width": 600,
    "track_thickness": 80,
    "track_gap": 40,
    "wheels": 6,
    "wheel_diameter": 720,
    "wheel_width": 200,
    "tyre": 60,
    "wheel_inset": 1000,  # from each hull end to the first and last road wheel
    "sprocket_diameter": 640,
    "sprocket_teeth": 13,
    "idler_diameter": 600,
    "turret_x": -250,
    "turret_scale": 1.0,
    "turret_height": 650,
    "turret_armour": 80,
    "turret_material": "Steel",
    "gun_diameter": 220,
    "gun_length": 5000,
    "gun_bore": 120,
    "evacuator": True,
    "elevation": [-8, 20],
    "colour": "#4b5a3c",
    "cupola": True,
}

LIGHT = dict(
    HEAVY,
    title="Iron Tread light tank",
    hull_length=5000,
    hull_width=1800,
    hull_height=950,
    belly=450,
    glacis_low=380,
    glacis_run=1300,
    armour=30,
    hull_material="Aluminum",
    track_width=420,
    track_thickness=60,
    wheels=5,
    wheel_diameter=600,
    wheel_width=160,
    tyre=50,
    wheel_inset=750,
    sprocket_diameter=540,
    sprocket_teeth=11,
    idler_diameter=500,
    turret_x=-100,
    turret_scale=0.72,
    turret_height=520,
    turret_armour=30,
    turret_material="Aluminum",
    gun_diameter=150,
    gun_length=3500,
    gun_bore=76,
    evacuator=False,
    elevation=[-10, 20],
    colour="#6b6a44",
    cupola=False,
)

# Foundry Front's light tank: Iron Tread's light tank in the RTS faction's colours.
SCOUT = dict(LIGHT, title="Foundry Front light tank", colour="#8c6b3a")


def _wheel_pts(n, inset, hull_length):
    x0 = hull_length / 2 - inset
    if n == 1:
        return [0.0]
    return [-x0 + 2 * x0 * i / (n - 1) for i in range(n)]


def layout(c):
    """Every world point the tank is built from, worked out once from the configuration."""
    L, W, H = c["hull_length"], c["hull_width"], c["hull_height"]
    zb = c["belly"]
    zt = zb + H
    tt = c["track_thickness"]
    wr = c["wheel_diameter"] / 2
    seg = 24
    wr_out = wr / math.cos(math.pi / seg)
    # The track band's outside touches the ground (Z 0); the wheels ride on its inside.
    wz = (wr + tt) / math.cos(math.pi / seg)
    yc = W / 2 + c["track_gap"] + c["track_width"] / 2
    sr = c["sprocket_diameter"] / 2
    ir = c["idler_diameter"] / 2
    sprocket = (-(L / 2 - 0.55 * sr), wz + 0.7 * sr)
    idler = (L / 2 - 0.55 * ir, wz + 0.6 * ir)
    wheels = [(x, wz) for x in _wheel_pts(c["wheels"], c["wheel_inset"], L)]
    ts = c["turret_scale"]
    tx = c["turret_x"]
    turret = [(tx + ts * x, ts * y) for x, y in [(1300, 650), (900, 1050), (-900, 1050), (-1500, 750), (-1500, -750), (-900, -1050), (900, -1050), (1300, -650)]]
    front = tx + 1300 * ts
    trunnion = (front + 180 * ts, 0.0, zt + c["turret_height"] / 2 + 5)
    return {
        "zb": zb,
        "zt": zt,
        "wz": wz,
        "yc": yc,
        "sprocket": sprocket,
        "idler": idler,
        "wheels": wheels,
        "turret": turret,
        "turret_front": front,
        "trunnion": trunnion,
        "seg": seg,
    }


def tank(c):
    s = Script(c["title"])
    g = layout(c)
    L, W = c["hull_length"], c["hull_width"]
    zb, zt, yc = g["zb"], g["zt"], g["yc"]
    tw, tt = c["track_width"], c["track_thickness"]
    ts = c["turret_scale"]

    # --- Hull: side profile extruded across the width, then shelled to the armour ------------
    prof = [
        (-L / 2, zb + 300),
        (-L / 2 + 350, zb),
        (L / 2 - 700, zb),
        (L / 2, zb + c["glacis_low"]),
        (L / 2 - c["glacis_run"], zt),
        (-L / 2, zt),
    ]
    s.profile_extrude("Hull", ([0, W / 2, 0], [1, 0, 0], [0, 0, 1]), prof, W)
    s.shell("Hull armour", [[0, 0, zb]], c["armour"], body="Hull")
    s.box("Belly plate", L - 1050 - 2 * c["armour"], W - 2 * c["armour"], c["armour"], corner=[-L / 2 + 350 + c["armour"], -W / 2 + c["armour"], zb], op="join", targets=["Hull"])

    # --- Track guards over each track ------------------------------------------------------
    hull_pts = []
    for x, z in g["wheels"]:
        hull_pts += circle_pts(x, z, c["wheel_diameter"] / 2, g["seg"])
    hull_pts += circle_pts(*g["sprocket"], c["sprocket_diameter"] / 2, g["seg"])
    hull_pts += circle_pts(*g["idler"], c["idler_diameter"] / 2, g["seg"])
    inner = convex_hull(hull_pts)
    outer_pts = []
    for x, z in g["wheels"]:
        outer_pts += circle_pts(x, z, c["wheel_diameter"] / 2 + tt, g["seg"])
    outer_pts += circle_pts(*g["sprocket"], c["sprocket_diameter"] / 2 + tt, g["seg"])
    outer_pts += circle_pts(*g["idler"], c["idler_diameter"] / 2 + tt, g["seg"])
    outer = convex_hull(outer_pts)
    track_top = max(z for _, z in outer)
    guard_z = track_top + 40
    guard_w = tw + 2 * c["track_gap"]
    for side, sy in (("L", 1), ("R", -1)):
        y0 = W / 2 if sy > 0 else -W / 2 - guard_w
        s.box(f"Track guard {side}", L - 300, guard_w, 12, corner=[-L / 2 + 100, y0, guard_z])

    # --- Tracks: one band per side around the wheels ---------------------------------------
    for side, sy in (("L", 1), ("R", -1)):
        y = sy * yc
        s.profile_extrude(f"Track {side}", ([0, y + tw / 2, 0], [1, 0, 0], [0, 0, 1]), outer, tw, holes=[inner])

    # --- Road wheels: a steel disc and a rubber tyre each ------------------------------------
    ww, wd, tyre = c["wheel_width"], c["wheel_diameter"], c["tyre"]
    wheel_bodies = {}
    for side, sy in (("L", 1), ("R", -1)):
        y = sy * yc
        for i, (x, z) in enumerate(g["wheels"], start=1):
            disc, tyre_b = f"Wheel {side}{i}", f"Tyre {side}{i}"
            s.cylinder(disc, wd - 2 * tyre, ww, [x, y - ww / 2, z], axis=(0, 1, 0))
            sk = f"Tyre {side}{i} sketch"
            s.sketch(sk, ([0, y + ww / 2, 0], [1, 0, 0], [0, 0, 1]))
            s.circle([x, z], wd)
            s.circle([x, z], wd - 2 * tyre)
            s.finish()
            s.extrude(tyre_b, ww, sketch=sk)
            wheel_bodies[(side, i)] = [disc, tyre_b]

    # --- Drive sprockets (toothed) and idlers ----------------------------------------------
    for side, sy in (("L", 1), ("R", -1)):
        y = sy * yc
        sx, sz = g["sprocket"]
        n = c["sprocket_teeth"]
        ro, ri = c["sprocket_diameter"] / 2, c["sprocket_diameter"] / 2 - 45
        star = []
        for k in range(2 * n):
            rr = ro if k % 2 == 0 else ri
            a = math.pi * k / n
            star.append((sx + rr * math.cos(a), sz + rr * math.sin(a)))
        s.profile_extrude(f"Sprocket {side}", ([0, y + ww / 2, 0], [1, 0, 0], [0, 0, 1]), star, ww)
        ix, iz = g["idler"]
        s.cylinder(f"Idler {side}", c["idler_diameter"], ww, [ix, y - ww / 2, iz], axis=(0, 1, 0))

    # --- Turret: plan outline, top edges chamfered, shelled ---------------------------------
    th = c["turret_height"]
    s.profile_extrude("Turret", ([0, 0, zt], [1, 0, 0], [0, 1, 0]), g["turret"], th)
    tp = g["turret"]
    mids = []
    for k in range(len(tp)):
        a, b = tp[k], tp[(k + 1) % len(tp)]
        mids.append([(a[0] + b[0]) / 2, (a[1] + b[1]) / 2, zt + th])
    s.chamfer("Turret roof chamfer", mids, round(60 * ts), body="Turret")
    s.shell("Turret armour", [[c["turret_x"], 0, zt]], c["turret_armour"], body="Turret")
    if c["cupola"]:
        cx = c["turret_x"] - 500 * ts
        s.cylinder("Cupola", 600 * ts, 250 * ts, [cx, 450 * ts, zt + th], op="join", targets=["Turret"], name="Cupola")

    # --- Gun: mantlet block and barrel ------------------------------------------------------
    px, py, pz = g["trunnion"]
    mh, mw, ml = 450 * ts, 700 * ts, 400 * ts
    s.box("Mantlet", ml, mw, mh, corner=[px - 100 * ts, -mw / 2, pz - mh / 2])
    gx = px - 100 * ts + ml
    gl, gd = c["gun_length"], c["gun_diameter"]
    s.cylinder("Barrel", gd, gl, [gx, 0, pz], axis=(1, 0, 0))
    if c["evacuator"]:
        s.cylinder("Evacuator", gd * 1.5, 500, [gx + 0.45 * gl, 0, pz], axis=(1, 0, 0), op="join", targets=["Barrel"], name="Evacuator")
    s.cylinder("Muzzle brake", gd * 1.35, 0.07 * gl, [gx + 0.93 * gl, 0, pz], axis=(1, 0, 0), op="join", targets=["Barrel"], name="Muzzle brake")
    s.cylinder("Bore", c["gun_bore"], gl + 20, [gx - 10, 0, pz], axis=(1, 0, 0), op="cut", targets=["Barrel"], name="Bore")

    # --- Materials and colours --------------------------------------------------------------
    steel_parts = ["Track guard L", "Track guard R", "Track L", "Track R", "Sprocket L", "Sprocket R", "Idler L", "Idler R", "Mantlet", "Barrel"]
    discs = [b[0] for b in wheel_bodies.values()]
    tyres = [b[1] for b in wheel_bodies.values()]
    s.material(["Hull"], c["hull_material"])
    s.material(["Turret"], c["turret_material"])
    s.material(steel_parts + discs, "Steel")
    s.material(tyres, "Rubber")
    s.colour(["Hull", "Turret", "Mantlet", "Track guard L", "Track guard R"], c["colour"], 0.2, 0.7)
    s.colour(["Barrel"], c["colour"], 0.3, 0.6)
    s.colour(["Track L", "Track R", "Sprocket L", "Sprocket R"], "#3b3b3b", 0.8, 0.6)
    s.colour(discs + ["Idler L", "Idler R"], "#5a5f55", 0.6, 0.5)
    s.colour(tyres, "#1c1c1c", 0.0, 0.9)

    # --- Components ---------------------------------------------------------------------------
    s.component("Hull", ["Hull", "Track guard L", "Track guard R"])
    s.component("Turret", ["Turret"])
    s.component("Gun", ["Mantlet", "Barrel"])
    for side in ("L", "R"):
        s.component(f"Track {side}", [f"Track {side}"])
        s.component(f"Sprocket {side}", [f"Sprocket {side}"])
        s.component(f"Idler {side}", [f"Idler {side}"])
        for i in range(1, c["wheels"] + 1):
            s.component(f"Road wheel {side}{i}", wheel_bodies[(side, i)])
    s.ground("Hull")

    # --- Joints -------------------------------------------------------------------------------
    s.revolute("Turret yaw", "Hull", "Turret", [c["turret_x"], 0, zt], [0, 0, 1])
    # About -Y, so a positive angle raises the muzzle.
    s.revolute("Gun pitch", "Turret", "Gun", [px, 0, pz], [0, -1, 0], limits=c["elevation"])
    for side, sy in (("L", 1), ("R", -1)):
        y = sy * yc
        s.rigid(f"Track {side} mount", "Hull", f"Track {side}")
        sx, sz = g["sprocket"]
        s.revolute(f"Sprocket {side}", "Hull", f"Sprocket {side}", [sx, y, sz], [0, 1, 0])
        ix, iz = g["idler"]
        s.revolute(f"Idler {side}", "Hull", f"Idler {side}", [ix, y, iz], [0, 1, 0])
        for i, (x, z) in enumerate(g["wheels"], start=1):
            s.revolute(f"Road wheel {side}{i}", "Hull", f"Road wheel {side}{i}", [x, y, z], [0, 1, 0])
    # One track speed per side: the sprocket drives its idler and road wheels.
    for side in ("L", "R"):
        sr = c["sprocket_diameter"] / 2
        s.cmd("joint.motion_link", a=f"Sprocket {side}", b=f"Idler {side}", ratio=round(sr / (c["idler_diameter"] / 2), 6))
        for i in range(1, c["wheels"] + 1):
            s.cmd("joint.motion_link", a=f"Sprocket {side}", b=f"Road wheel {side}{i}", ratio=round(sr / (c["wheel_diameter"] / 2), 6))
    # Checked after the build: the running gear follows the sprocket, the turret and gun move.
    s.drives = [("Sprocket L", 90), ("Turret yaw", 45), ("Gun pitch", 10)]
    s.expect = expected(c)
    return s


def expected(c):
    """Numbers the build is checked against (see games/tools/build_models.py)."""
    n = c["wheels"]
    return {
        # yaw + pitch + (sprocket + idler + n wheels) per side; the two track mounts are rigid.
        "moving_joints": 2 + 2 * (2 + n),
        "rigid_joints": 2,
        "motion_links": 2 * (1 + n),
        "components": 3 + 2 * (3 + n),
    }
