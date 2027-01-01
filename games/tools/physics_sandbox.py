"""Physics sandbox: a jib crane and a trebuchet, as SolidCraft assemblies with joints, plus the
crates, the stone ball and the yard they play in.

Every design is built by SolidCraft from these command scripts (games/tools/build_models.py).
Millimetres; +X forward, +Y left, +Z up, the ground at Z = 0. The joints here are what the game
turns into physics joints (games/tools/physics_sandbox_game.py reads them from the manifest):
the crane's slew, luff and hoist, the trebuchet's arm pivot and counterweight hinge.
"""

from sc import Script


def crane():
    s = Script("Physics sandbox jib crane")
    # Base (grounded), a slewing tower on it, a luffing jib pinned above the tower, and a hook
    # block hoisted at the jib's tip. Gaps of 10 mm keep the parts apart, as built.
    s.box("Base", 1200, 1200, 400, corner=[-600, -600, 0])
    s.box("Tower", 500, 500, 5000, corner=[-250, -250, 410])
    # The jib's pin sits 690 mm above the tower top on a lug short enough that the jib's
    # underside clears it through the whole luff.
    s.box("Pin lug", 300, 300, 280, corner=[-150, -150, 5410], op="join", targets=["Tower"], name="Pin lug")
    s.box("Jib", 9500, 400, 400, corner=[-1500, -200, 5900])
    s.box("Counter-jib ballast", 800, 600, 500, corner=[-1400, -300, 6300], op="join", targets=["Jib"], name="Counter-jib ballast")
    s.box("Hook block", 400, 400, 400, corner=[7300, -200, 5490])
    s.box("Hook plate", 600, 600, 60, corner=[7200, -300, 5430], op="join", targets=["Hook block"], name="Hook plate")
    s.material(["Base"], "Concrete")
    s.material(["Tower", "Jib", "Hook block"], "Steel")
    s.colour(["Base"], "#8d8a80", 0.0, 0.9)
    s.colour(["Tower", "Jib"], "#e0b020", 0.4, 0.5)
    s.colour(["Hook block"], "#3a3c40", 0.8, 0.4)
    s.component("Base", ["Base"])
    s.component("Tower", ["Tower"])
    s.component("Jib", ["Jib"])
    s.component("Hook", ["Hook block"])
    s.ground("Base")
    s.revolute("Slew", "Base", "Tower", [0, 0, 405], [0, 0, 1])
    # About -Y, so a positive angle raises the jib's tip.
    s.revolute("Luff", "Tower", "Jib", [0, 0, 6100], [0, -1, 0], limits=[-5, 40])
    s.slider("Hoist", "Jib", "Hook", [7500, 0, 5895], [0, 0, 1], limits=[-4400, 0])
    s.drives = [("Slew", 45), ("Luff", 20), ("Hoist", -1000)]
    s.expect = {"moving_joints": 3, "rigid_joints": 0, "components": 4}
    return s


def trebuchet():
    s = Script("Physics sandbox trebuchet")
    # A frame (grounded) of a base and two uprights, an arm on an axle between them with a tray
    # at its long end, and a counterweight hanging on a hinge at its short end.
    s.box("Frame", 3000, 1600, 200, corner=[-1500, -800, 0])
    s.box("Upright L", 200, 200, 2900, corner=[-100, 400, 200], op="join", targets=["Frame"], name="Upright L")
    s.box("Upright R", 200, 200, 2900, corner=[-100, -600, 200], op="join", targets=["Frame"], name="Upright R")
    s.box("Arm", 6000, 200, 200, corner=[-1500, -100, 2900])
    # The tray the stone ball rides in: a plate and four low rims.
    s.box("Tray", 500, 500, 40, corner=[4000, -250, 3100], op="join", targets=["Arm"], name="Tray")
    for i, corner in enumerate(([4000, -250, 3140], [4000, 210, 3140]), start=1):
        s.box(f"Tray rim {i}", 500, 40, 60, corner=corner, op="join", targets=["Arm"], name=f"Tray rim side {i}")
    for i, corner in enumerate(([4000, -210, 3140], [4460, -210, 3140]), start=1):
        s.box(f"Tray end {i}", 40, 420, 60, corner=corner, op="join", targets=["Arm"], name=f"Tray rim end {i}")
    # The counterweight hangs on a rod from a hinge 100 mm below the arm, so it swings clear.
    s.box("Counterweight", 700, 600, 700, corner=[-1750, -300, 1450])
    s.box("Hanger", 100, 100, 700, corner=[-1450, -50, 2150], op="join", targets=["Counterweight"], name="Hanger")
    s.material(["Frame", "Arm"], "Pine")
    s.material(["Counterweight"], "Granite")
    s.colour(["Frame", "Arm"], "#8a6a3e", 0.0, 0.85)
    s.colour(["Counterweight"], "#6e6a62", 0.0, 0.9)
    s.component("Frame", ["Frame"])
    s.component("Arm", ["Arm"])
    s.component("Counterweight", ["Counterweight"])
    s.ground("Frame")
    # About -Y: a positive angle raises the long (+X) end.
    s.revolute("Arm pivot", "Frame", "Arm", [0, 0, 3000], [0, -1, 0], limits=[-20, 75])
    s.revolute("Counterweight hinge", "Arm", "Counterweight", [-1400, 0, 2800], [0, 1, 0], limits=[-60, 60])
    s.drives = [("Arm pivot", 30), ("Counterweight hinge", -30)]
    s.expect = {"moving_joints": 2, "rigid_joints": 0, "components": 3}
    return s


def crate():
    s = Script("Physics sandbox crate")
    # A 500 mm pine crate, centred on its origin (its game collider is the same cube).
    s.box("Crate", 500, 500, 500, center=[0, 0, 0])
    s.box("Band", 520, 520, 60, center=[0, 0, 0], op="join", targets=["Crate"], name="Band")
    s.material(["Crate"], "Pine")
    s.colour(["Crate"], "#b08850", 0.0, 0.8)
    return s


def stone():
    s = Script("Physics sandbox stone ball")
    # The trebuchet's shot: a 300 mm granite ball, centred on its origin.
    s.sphere("Stone", 150, [0, 0, 0])
    s.material(["Stone"], "Granite")
    s.colour(["Stone"], "#77726a", 0.0, 0.9)
    return s


def yard():
    s = Script("Physics sandbox yard")
    # A 60 x 60 m concrete slab, its top at Z = 0.
    s.box("Yard", 60000, 60000, 300, corner=[-30000, -30000, -300])
    s.material(["Yard"], "Concrete")
    s.colour(["Yard"], "#8e8b83", 0.0, 0.95)
    return s


DESIGNS = {
    "crane": crane,
    "trebuchet": trebuchet,
    "crate": crate,
    "stone": stone,
    "yard": yard,
}
