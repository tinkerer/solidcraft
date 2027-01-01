"""Small helpers that write SolidCraft command scripts.

A command script is ``{"commands": [{"command": ID, "params": {...}}]}``, the shape
``solidcraft-cli run`` and the MCP ``batch`` tool take. Every helper here appends one command
and returns nothing, so a design reads as the list of steps it makes.

All lengths are millimetres. World axes for the games' models: +X forward, +Y left, +Z up,
the ground at Z = 0 (see docs/game-engine/wiki/cad-assets.md).
"""

import math

# Materials the games need that SolidCraft's built-in list (Steel, Aluminum, Glass, ...) lacks:
# name -> density in g/cm3 (typical handbook values).
CUSTOM_MATERIALS = {
    "Rubber": 1.15,
    "Concrete": 2.4,
    "Granite": 2.7,
    "Pine": 0.5,
}


def r(v, nd=3):
    """Round a coordinate so scripts stay readable and diff cleanly."""
    if isinstance(v, (list, tuple)):
        return [r(x, nd) for x in v]
    if isinstance(v, float):
        v = round(v, nd)
        if v == int(v):
            return int(v)
    return v


class Script:
    def __init__(self, title):
        self.title = title
        self.commands = []
        self.defined = set()

    def cmd(self, _command, **params):
        # Ratios keep their digits: a motion link rounded to 0.889 drifts a wheel 0.01 deg per 90.
        self.commands.append({"command": _command, "params": {k: (v if k == "ratio" else r(v)) for k, v in params.items()}})

    def to_json(self):
        return {"commands": self.commands}

    # --- parameters -----------------------------------------------------------------------
    def param(self, name, expr, comment=None):
        p = {"name": name, "expression": expr}
        if comment:
            p["comment"] = comment
        self.cmd("parameters.add", **p)

    # --- primitives ---------------------------------------------------------------------
    def box(self, body, length, width, height, center=None, corner=None, name=None, op="new", targets=None):
        p = {"length": length, "width": width, "height": height, "operation": op}
        if center is not None:
            p["center"] = center
        if corner is not None:
            p["corner"] = corner
        if op == "new":
            p["body_name"] = body
        if targets:
            p["targets"] = targets
        p["name"] = name or body
        self.cmd("solid.box", **p)

    def cylinder(self, body, diameter, height, base, axis=(0, 0, 1), name=None, op="new", targets=None):
        p = {"diameter": diameter, "height": height, "base": list(base), "axis": list(axis), "operation": op}
        if op == "new":
            p["body_name"] = body
        if targets:
            p["targets"] = targets
        p["name"] = name or body
        self.cmd("solid.cylinder", **p)

    def cone(self, body, radius, top_radius, height, base, axis=(0, 0, 1), name=None, op="new"):
        p = {"radius": radius, "top_radius": top_radius, "height": height, "base": list(base), "axis": list(axis), "operation": op}
        if op == "new":
            p["body_name"] = body
        p["name"] = name or body
        self.cmd("solid.cone", **p)

    def sphere(self, body, radius, center, name=None):
        self.cmd("solid.sphere", center=list(center), radius=radius, body_name=body, name=name or body)

    # --- sketches -----------------------------------------------------------------------
    def sketch(self, name, plane):
        """plane: "XY"/"XZ"/"YZ" or (origin, x_dir, y_dir)."""
        if isinstance(plane, str):
            self.cmd("sketch.create", plane=plane, name=name)
        else:
            o, x, y = plane
            self.cmd("sketch.create", plane={"origin": list(o), "x_dir": list(x), "y_dir": list(y)}, name=name)

    def polyline(self, pts):
        self.cmd("sketch.line", points=[list(p) for p in pts], closed=True)

    def circle(self, center, diameter):
        self.cmd("sketch.circle.center", center=list(center), radius=diameter / 2)

    def finish(self):
        self.cmd("sketch.finish")

    def extrude(self, body, distance, name=None, op="new", direction=None, targets=None, sketch=None):
        p = {"distance": distance, "operation": op}
        if sketch:
            p["sketch"] = sketch
        if direction:
            p["direction"] = direction
        if op == "new":
            p["body_name"] = body
        if targets:
            p["targets"] = targets
        p["name"] = name or body
        self.cmd("solid.extrude", **p)

    def profile_extrude(self, body, plane, outline, distance, holes=(), name=None, op="new", direction=None, targets=None):
        """Sketch one closed polyline (plus optional hole polylines) on a plane and extrude it."""
        sk = (name or body) + " sketch"
        self.sketch(sk, plane)
        self.polyline(outline)
        for h in holes:
            self.polyline(h)
        self.finish()
        self.extrude(body, distance, name=name, op=op, direction=direction, targets=targets, sketch=sk)

    # --- finishing ----------------------------------------------------------------------
    def fillet(self, name, edges, radius, body=None):
        p = {"edges": [list(e) for e in edges], "radius": radius, "name": name}
        if body:
            p["body"] = body
        self.cmd("solid.fillet", **p)

    def chamfer(self, name, edges, distance, body=None):
        p = {"edges": [list(e) for e in edges], "distance": distance, "name": name}
        if body:
            p["body"] = body
        self.cmd("solid.chamfer", **p)

    def shell(self, name, faces, thickness, body=None):
        p = {"faces": [list(f) for f in faces], "thickness": thickness, "name": name}
        if body:
            p["body"] = body
        self.cmd("solid.shell", **p)

    def material(self, bodies, material):
        """Assign a physical material; one SolidCraft has no built-in card for is defined first."""
        extra = CUSTOM_MATERIALS.get(material)
        if extra and material not in self.defined:
            self.cmd("material.create", name=material, density_g_cm3=extra)
            self.defined.add(material)
        self.cmd("material.assign", bodies=list(bodies), material=material)

    def colour(self, bodies, color, metallic=None, roughness=None):
        p = {"bodies": list(bodies), "color": color}
        if metallic is not None:
            p["opacity"] = 1
            p["pbr"] = {"metallic": metallic, "roughness": roughness, "dielectric_ior": 1.5}
        self.cmd("appearance.assign", **p)

    # --- assemblies ---------------------------------------------------------------------
    def component(self, name, bodies):
        self.cmd("component.create", name=name, parent="root", activate=False)
        self.cmd("component.move_bodies", bodies=list(bodies), component=name)

    def ground(self, comp):
        self.cmd("occurrence.ground", occurrence=comp + ":1", grounded=True)

    def revolute(self, name, a, b, point, axis, limits=None):
        p = {
            "type": "revolute",
            "name": name,
            "flip": True,
            "a": {"occurrence": a, "point": list(point), "z": list(axis)},
            "b": {"occurrence": b, "point": list(point), "z": list(axis)},
        }
        if limits is not None:
            p["limits"] = [list(limits)]
        self.cmd("joint.create", **p)

    def slider(self, name, a, b, point, axis, limits=None):
        p = {
            "type": "slider",
            "name": name,
            "flip": True,
            "a": {"occurrence": a, "point": list(point), "z": list(axis)},
            "b": {"occurrence": b, "point": list(point), "z": list(axis)},
        }
        if limits is not None:
            p["limits"] = [list(limits)]
        self.cmd("joint.create", **p)

    def rigid(self, name, a, b):
        self.cmd("joint.as_built", type="rigid", a=a, b=b, name=name)


# --- geometry helpers ---------------------------------------------------------------------

def circle_pts(cx, cy, radius, n, start=0.0, outside=True):
    """n points on a circle; with outside, the polygon's sides are tangent-outside the circle."""
    rr = radius / math.cos(math.pi / n) if outside else radius
    return [(cx + rr * math.cos(start + 2 * math.pi * i / n), cy + rr * math.sin(start + 2 * math.pi * i / n)) for i in range(n)]


def convex_hull(points):
    """Andrew's monotone chain; returns the hull counter-clockwise without repeating the first point."""
    pts = sorted(set((round(x, 3), round(y, 3)) for x, y in points))
    if len(pts) <= 2:
        return pts

    def cross(o, a, b):
        return (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])

    lower, upper = [], []
    for p in pts:
        while len(lower) >= 2 and cross(lower[-2], lower[-1], p) <= 1e-9:
            lower.pop()
        lower.append(p)
    for p in reversed(pts):
        while len(upper) >= 2 and cross(upper[-2], upper[-1], p) <= 1e-9:
            upper.pop()
        upper.append(p)
    return lower[:-1] + upper[:-1]
