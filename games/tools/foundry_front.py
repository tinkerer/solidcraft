"""Foundry Front: harvester, light tank, factory with a gantry crane, refinery, power plant and
resource node. Units and buildings are real assemblies, so the ERP workstream can read a bill of
materials from each one's component tree (`assembly.bom`)."""

import math

import tanks
from sc import Script


def light_tank():
    return tanks.tank(tanks.SCOUT)


def harvester():
    s = Script("Foundry Front harvester")
    # Six-wheeled truck facing +X. Chassis rails, a cab, a tipping ore hopper and a collector drum.
    wd, ww, tyre = 1300, 500, 180
    wz = wd / 2
    track = 1150  # wheel centre to the middle plane
    axles = [2700, -600, -2200]
    cz = 1000  # chassis bottom
    s.box("Chassis", 7600, 1400, 400, corner=[-3300, -700, cz])
    s.box("Bumper", 200, 2400, 300, corner=[4300, -1200, cz], op="join", targets=["Chassis"], name="Bumper")
    s.box("Front frame", 1000, 1400, 400, corner=[3300, -700, cz], op="join", targets=["Chassis"], name="Front frame")
    # A welded box frame of 12 mm plate, open underneath.
    s.shell("Chassis plate", [[0, 0, cz]], 12, body="Chassis")
    # Cab over the front axle.
    s.box("Cab", 1900, 2300, 1700, corner=[2000, -1150, cz + 400])
    s.chamfer("Cab roof chamfer", [[3900, 0, cz + 2100], [2950, 1150, cz + 2100], [2950, -1150, cz + 2100]], 180)
    s.box("Windscreen", 300, 1900, 650, corner=[3800, -950, cz + 1300], op="cut", targets=["Cab"], name="Windscreen")
    s.box("Glass", 50, 1900, 650, corner=[3800, -950, cz + 1300])
    # 6 mm aluminium skin, open at the floor.
    s.shell("Cab skin", [[2950, 0, cz + 400]], 6, body="Cab")
    # Ore hopper, open at the top, hinged at its rear bottom edge.
    hx0, hx1 = -3300, 1700
    hz = cz + 400
    s.box("Hopper", hx1 - hx0, 2400, 1800, corner=[hx0, -1200, hz])
    s.shell("Hopper walls", [[(hx0 + hx1) / 2, 0, hz + 1800]], 12, body="Hopper")
    # Collector drum ahead of the cab, on two arms.
    s.box("Arm L", 900, 150, 250, corner=[4500, 1000, cz + 50])
    s.box("Arm R", 900, 150, 250, corner=[4500, -1150, cz + 50])
    s.cylinder("Drum", 800, 2000, [5200, -1000, 600], axis=(0, 1, 0))
    s.shell("Drum tube", [[5200, 1000, 600], [5200, -1000, 600]], 20, body="Drum")
    for k in range(6):
        a = math.pi * k / 3
        s.box(f"Paddle {k}", 40, 2000, 260, center=[5200 + 470 * math.cos(a), 0, 600 + 470 * math.sin(a)], op="join", targets=["Drum"], name=f"Paddle {k + 1}")
    wheels = []
    for i, ax in enumerate(axles, start=1):
        for side, sy in (("L", 1), ("R", -1)):
            y = sy * track
            disc, tyre_b = f"Hub {side}{i}", f"Tyre {side}{i}"
            s.cylinder(disc, wd - 2 * tyre, 120, [ax, y - 60, wz], axis=(0, 1, 0))
            sk = f"Tyre {side}{i} sketch"
            s.sketch(sk, ([0, y + ww / 2, 0], [1, 0, 0], [0, 0, 1]))
            s.circle([ax, wz], wd)
            s.circle([ax, wz], wd - 2 * tyre)
            s.finish()
            s.extrude(tyre_b, ww, sketch=sk)
            wheels.append((f"Wheel {side}{i}", [disc, tyre_b], [ax, y, wz]))
    hubs = [w[1][0] for w in wheels]
    tyres = [w[1][1] for w in wheels]
    s.material(["Chassis", "Hopper", "Drum", "Arm L", "Arm R"] + hubs, "Steel")
    s.material(["Cab"], "Aluminum")
    s.material(["Glass"], "Glass")
    s.material(tyres, "Rubber")
    s.colour(["Cab", "Hopper"], "#d99a2b", 0.2, 0.6)
    s.colour(["Chassis", "Arm L", "Arm R", "Drum"], "#3d3f42", 0.7, 0.5)
    s.colour(hubs, "#8a8f96", 0.8, 0.4)
    s.colour(tyres, "#1c1c1c", 0.0, 0.9)
    s.colour(["Glass"], "#7fa7c4", 0.0, 0.05)
    s.component("Chassis", ["Chassis", "Cab", "Glass", "Arm L", "Arm R"])
    s.component("Hopper", ["Hopper"])
    s.component("Collector drum", ["Drum"])
    for name, bodies, _ in wheels:
        s.component(name, bodies)
    s.ground("Chassis")
    # About -Y so a positive angle lifts the hopper's front: it tips out over the rear.
    s.revolute("Hopper tip", "Chassis", "Hopper", [hx0, 0, hz], [0, -1, 0], limits=[0, 50])
    s.revolute("Drum spin", "Chassis", "Collector drum", [5200, 0, 600], [0, 1, 0])
    for name, _, p in wheels:
        s.revolute(name, "Chassis", name, p, [0, 1, 0])
    # Every wheel turns with the first: one drive for the whole truck.
    for name, _, _ in wheels[1:]:
        s.cmd("joint.motion_link", a=wheels[0][0], b=name, ratio=1)
    s.drives = [("Wheel L1", 90), ("Hopper tip", 45), ("Drum spin", 30)]
    s.expect = {"moving_joints": 8, "rigid_joints": 0, "motion_links": 5, "components": 9}
    return s


def factory():
    s = Script("Foundry Front factory")
    # A 24 x 16 x 9 m hall with an overhead travelling crane: bridge along X, trolley along Y,
    # hook up and down. Walls are 300 mm concrete, the crane is steel.
    L, W, H, t = 24000, 16000, 9000, 300
    s.box("Slab", L + 2000, W + 2000, 300, corner=[-L / 2 - 1000, -W / 2 - 1000, -300])
    s.box("Hall", L, W, H, corner=[-L / 2, -W / 2, 0])
    s.shell("Hall walls", [[0, 0, 0]], t, body="Hall")
    s.box("Bay door", 1000, 7000, 6500, corner=[L / 2 - 600, -3500, 0], op="cut", targets=["Hall"], name="Bay door")
    s.box("Roof lights", 12000, 1500, 600, corner=[-6000, -750, H - 450], op="cut", targets=["Hall"], name="Roof light")
    rail_y = W / 2 - t - 250
    rz = 6000
    s.box("Rail L", L - 2 * t, 500, 400, corner=[-L / 2 + t, rail_y - 250, rz])
    s.box("Rail R", L - 2 * t, 500, 400, corner=[-L / 2 + t, -rail_y - 250, rz])
    span = 2 * rail_y + 500
    bz = rz + 400
    s.box("Girder A", 400, span, 900, corner=[-900, -span / 2, bz])
    s.box("Girder B", 400, span, 900, corner=[500, -span / 2, bz], op="join", targets=["Girder A"], name="Girder B")
    s.box("End truck L", 2600, 500, 400, corner=[-1300, rail_y - 250, bz], op="join", targets=["Girder A"], name="End truck L")
    s.box("End truck R", 2600, 500, 400, corner=[-1300, -rail_y - 250, bz], op="join", targets=["Girder A"], name="End truck R")
    s.cmd("body.rename", body="Girder A", name="Bridge")
    tz = bz + 900
    s.box("Trolley", 1800, 1600, 700, corner=[-900, -800, tz])
    s.box("Hook block", 700, 500, 900, corner=[-350, -250, tz - 4100])
    s.material(["Slab", "Hall"], "Concrete")
    s.material(["Rail L", "Rail R", "Bridge", "Trolley", "Hook block"], "Steel")
    s.colour(["Slab"], "#6f6d68", 0.0, 0.95)
    s.colour(["Hall"], "#b9b3a6", 0.0, 0.85)
    s.colour(["Rail L", "Rail R"], "#55585c", 0.8, 0.4)
    s.colour(["Bridge"], "#e0b020", 0.3, 0.5)
    s.colour(["Trolley", "Hook block"], "#c03a2b", 0.3, 0.5)
    s.component("Building", ["Slab", "Hall", "Rail L", "Rail R"])
    s.component("Crane bridge", ["Bridge"])
    s.component("Crane trolley", ["Trolley"])
    s.component("Crane hook", ["Hook block"])
    s.ground("Building")
    s.slider("Bridge travel", "Building", "Crane bridge", [0, 0, bz], [1, 0, 0], limits=[-(L / 2 - t - 1400), L / 2 - t - 1400])
    s.slider("Trolley travel", "Crane bridge", "Crane trolley", [0, 0, tz], [0, 1, 0], limits=[-(rail_y - 1100), rail_y - 1100])
    s.slider("Hook lift", "Crane trolley", "Crane hook", [0, 0, tz - 4100], [0, 0, 1], limits=[-3000, 2200])
    s.drives = [("Bridge travel", 6000), ("Trolley travel", -3000), ("Hook lift", -2000)]
    s.expect = {"moving_joints": 3, "rigid_joints": 0, "motion_links": 0, "components": 4}
    return s


def refinery():
    s = Script("Foundry Front refinery")
    s.box("Pad", 22000, 16000, 300, corner=[-11000, -8000, -300])
    tanks_at = [(-6000, 4000), (-6000, -4000), (0, -4500)]
    names = []
    for i, (x, y) in enumerate(tanks_at, start=1):
        nm = f"Storage tank {i}"
        s.cylinder(nm, 6000, 5000, [x, y, 0])
        s.shell(f"{nm} wall", [[x, y, 0]], 25, body=nm)
        names.append(nm)
    s.cylinder("Column", 2400, 20000, [3500, 3500, 0])
    s.shell("Column wall", [[3500, 3500, 0]], 30, body="Column")
    for k in range(4):
        s.cylinder(f"Tray ring {k + 1}", 2800, 250, [3500, 3500, 3500 + 4000 * k], op="join", targets=["Column"], name=f"Tray ring {k + 1}")
    s.box("Furnace", 4000, 3000, 4500, corner=[6000, -6500, 0])
    s.cylinder("Stack", 900, 14000, [8000, -5000, 4500])
    # Pipe rack: each tank feeds the column along a pipe at 2.5 m.
    pipes = []
    for i, (x, y) in enumerate(tanks_at, start=1):
        dx, dy = 3500 - x, 3500 - y
        d = math.hypot(dx, dy)
        # 50 mm clear of both walls: the plant's flanges are not modelled.
        start = [x + 3050 * dx / d, y + 3050 * dy / d, 2500]
        length = d - 3050 - 1250
        nm = f"Pipe {i}"
        s.cylinder(nm, 300, length, start, axis=(dx / d, dy / d, 0))
        pipes.append(nm)
    s.material(["Pad"], "Concrete")
    s.material(names + ["Column", "Stack"] + pipes, "Steel")
    s.material(["Furnace"], "Concrete")
    s.colour(["Pad"], "#6f6d68", 0.0, 0.95)
    s.colour(names, "#d9dcd6", 0.6, 0.4)
    s.colour(["Column", "Stack"], "#9aa0a6", 0.8, 0.35)
    s.colour(pipes, "#c9a227", 0.7, 0.4)
    s.colour(["Furnace"], "#8b3a2b", 0.0, 0.8)
    return s


def power_plant():
    s = Script("Foundry Front power plant")
    s.box("Pad", 30000, 20000, 300, corner=[-15000, -10000, -300])
    # Cooling tower: a hyperboloid shell revolved from its wall section (0.35 m thick).
    H, throat, base_r, top_r, z_throat, wall = 22000, 5200, 8000, 6000, 15000, 350
    a_lo = math.sqrt((base_r / throat) ** 2 - 1) / z_throat
    a_hi = math.sqrt((top_r / throat) ** 2 - 1) / (H - z_throat)
    outer = []
    n = 16
    for k in range(n + 1):
        z = H * k / n
        a = a_lo if z <= z_throat else a_hi
        outer.append((throat * math.sqrt(1 + (a * (z - z_throat)) ** 2), z))
    inner = [(rr - wall, z) for rr, z in reversed(outer)]
    cx = -7000
    pts = [(cx + x, z) for x, z in outer + inner]
    s.sketch("Tower section", ([0, 0, 0], [1, 0, 0], [0, 0, 1]))
    s.polyline(pts)
    s.finish()
    s.cmd("solid.revolve", sketch="Tower section", axis={"origin": [cx, 0, 0], "dir": [0, 0, 1]}, operation="new", angle="360 deg", body_name="Cooling tower", name="Cooling tower")
    s.box("Turbine hall", 12000, 8000, 7000, corner=[2000, -4000, 0])
    s.box("Boiler house", 6000, 5000, 12000, corner=[2000, 4500, 0])
    s.cylinder("Chimney", 2000, 30000, [11000, 7000, 0])
    for i in range(3):
        s.box(f"Transformer {i + 1}", 2200, 1600, 2400, corner=[3000 + 3200 * i, -8000, 0])
    s.material(["Pad", "Cooling tower", "Turbine hall", "Boiler house", "Chimney"], "Concrete")
    s.material([f"Transformer {i + 1}" for i in range(3)], "Steel")
    s.colour(["Pad"], "#6f6d68", 0.0, 0.95)
    s.colour(["Cooling tower"], "#cfcac0", 0.0, 0.9)
    s.colour(["Turbine hall", "Boiler house"], "#4f6d8a", 0.1, 0.7)
    s.colour(["Chimney"], "#a33a2f", 0.0, 0.8)
    s.colour([f"Transformer {i + 1}" for i in range(3)], "#5f6b52", 0.6, 0.5)
    return s


def resource_node():
    s = Script("Foundry Front resource node")
    # A low rock outcrop with ore crystals growing out of it, about 4 m across.
    sections = [(0, 2000, 1700, 0.0), (500, 1700, 1400, 0.3), (900, 900, 800, 0.6)]
    secs = []
    for i, (z, rx, ry, tw) in enumerate(sections, start=1):
        nm = f"Outcrop section {i}"
        s.sketch(nm, ([0, 0, z], [1, 0, 0], [0, 1, 0]))
        pts = []
        for k in range(10):
            a = tw + 2 * math.pi * k / 10
            w = 1 + 0.12 * math.sin(3 * a + i) + 0.07 * math.cos(4 * a)
            pts.append((rx * w * math.cos(a), ry * w * math.sin(a)))
        s.polyline(pts)
        s.finish()
        secs.append({"sketch": nm})
    s.cmd("solid.loft", sections=secs, operation="new", body_name="Outcrop", name="Outcrop")
    crystals = []
    for k in range(6):
        a = 2 * math.pi * k / 6 + 0.4
        rr = 600 if k % 2 else 900
        tilt = 0.35 if k % 2 else 0.55
        base = [rr * math.cos(a), rr * math.sin(a), 500]
        axis = [tilt * math.cos(a), tilt * math.sin(a), 1]
        nm = f"Crystal {k + 1}"
        s.cone(nm, 260 - 20 * (k % 3), 40, 1500 + 250 * (k % 3), base, axis=axis)
        crystals.append(nm)
    s.cone("Crystal core", 380, 60, 2600, [0, 0, 700])
    crystals.append("Crystal core")
    # Each crystal starts at the rock's surface: the part inside the outcrop is cut away.
    for nm in crystals:
        s.cmd("solid.combine", target=nm, tools=["Outcrop"], operation="cut", keep_tools=True, name=f"{nm} seat")
    s.material(["Outcrop"], "Granite")
    s.material(crystals, "Glass")
    s.colour(["Outcrop"], "#6b655c", 0.0, 0.95)
    s.colour(crystals, "#38c7a8", 0.1, 0.15)
    return s


def ground():
    s = Script("Foundry Front ground")
    # The battlefield: a 480 x 320 m slab whose top is the ground plane (Z 0).
    s.box("Ground", 480000, 320000, 200, corner=[-240000, -160000, -200])
    s.material(["Ground"], "Concrete")
    s.colour(["Ground"], "#5d6b45", 0.0, 1.0)
    return s


def shell():
    s = Script("Foundry Front shell")
    # A tank round, drawn large enough to see from the command camera (0.8 m across).
    s.sphere("Shell", 400, [0, 0, 0])
    s.material(["Shell"], "Steel")
    s.colour(["Shell"], "#ffb347", 0.3, 0.4)
    return s


def ring():
    s = Script("Foundry Front selection ring")
    # A flat ring, 10 m across, that lies on the ground under a selected unit.
    s.sketch("Ring sketch", "XY")
    s.circle([0, 0], 10000)
    s.circle([0, 0], 9000)
    s.finish()
    s.extrude("Ring", 150, sketch="Ring sketch")
    s.material(["Ring"], "ABS Plastic")
    s.colour(["Ring"], "#f4e04d", 0.0, 0.6)
    return s


def pennant():
    s = Script("Foundry Front pennant")
    # A pole with a flag: every unit and building carries one in its side's colour.
    s.cylinder("Pole", 120, 3200, [0, 0, 0])
    s.box("Flag", 1400, 60, 800, corner=[60, -30, 2300])
    s.material(["Pole", "Flag"], "Aluminum")
    s.colour(["Pole"], "#d8d8d8", 0.6, 0.4)
    s.colour(["Flag"], "#ffffff", 0.0, 0.8)
    return s


DESIGNS = {
    "harvester": harvester,
    "light-tank": light_tank,
    "factory": factory,
    "refinery": refinery,
    "power-plant": power_plant,
    "resource-node": resource_node,
    "ground": ground,
    "shell": shell,
    "ring": ring,
    "pennant": pennant,
}
