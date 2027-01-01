"""Foundry Front: write each unit's bill of materials tree for the ERP (crates/game-erp).

For every unit design in games/foundry-front/models this runs `assembly.mass_properties` on the
saved design with `solidcraft-cli` (exact B-rep masses at each body's material density) and
writes games/foundry-front/erp/<unit>.json: the serde form of `game_erp::assembly::AssemblyNode`,
which `game_erp::assembly::build_catalog` turns into items, BOMs and routings.

How the tree is made (the rules game-build will follow when it writes `erp/<unit>.json` itself):

- the design is the root (an end unit); each component occurrence is a node under its parent
  occurrence;
- a component with one body is a part: material and mass of that body;
- a component with several bodies is a subassembly whose children are its bodies (a body named
  like its component becomes "<name> body", so the two items keep distinct ids);
- instance names lose their side and index ("Road wheel L3:1" -> "Road wheel", "Tyre R2" ->
  "Tyre"); siblings that then share a name and have the same bodies (material and mass to the
  gram) merge into one node with a count; siblings that share a name but differ keep their own
  names;
- all units share one factory catalog, where items are keyed by name, so a name that two units
  use for different things ("Tyre") is qualified by the unit ("Harvester tyre", "Light tank tyre");
- mass is grams, rounded; nothing is marked purchased (no component carries `erp.purchased`).

Usage: python3 games/tools/foundry_front_erp.py [unit ...]   (default: harvester light-tank)
The CLI is `solidcraft-cli` on PATH, or the one SOLIDCRAFT_CLI names.
"""

import json
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
GAME = os.path.join(os.path.dirname(HERE), "foundry-front")
UNITS = ["harvester", "light-tank"]
TITLES = {"harvester": "Harvester", "light-tank": "Light tank"}

SUFFIX = re.compile(r"(:\d+)$")
SIDE = re.compile(r" (?:[LR]\d*|\d+)$")


def cli():
    return os.environ.get("SOLIDCRAFT_CLI", "solidcraft-cli")


def mass_properties(design):
    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
        json.dump([{"command": "assembly.mass_properties", "params": {}}], f)
        script = f.name
    try:
        p = subprocess.run([cli(), "run", script, "--in", design, "--results", "--quiet"],
                           capture_output=True, text=True, timeout=3600)
    finally:
        os.unlink(script)
    if p.returncode != 0:
        raise RuntimeError(f"mass properties of {design} failed:\n{p.stderr[-4000:]}")
    return json.loads(p.stdout)[0]


def canonical(name):
    return SIDE.sub("", SUFFIX.sub("", name)).strip()


def leaf(name, body):
    return {"name": name, "count": 1, "material": body["material"],
            "mass_g": int(round(body["mass_kg"] * 1000.0)), "purchased": False, "children": []}


def signature(node):
    return (node.get("material"), node.get("mass_g"),
            tuple((c["count"], signature(c)) for c in node["children"]))


def merge(nodes):
    """Merge siblings with the same canonical name and the same contents into one counted node."""
    groups = {}
    for n in nodes:
        groups.setdefault(n["_canon"], []).append(n)
    out = []
    for canon, ns in groups.items():
        sigs = {signature(n) for n in ns}
        if len(sigs) == 1:
            first = ns[0]
            first["name"] = canon
            first["count"] = sum(n["count"] for n in ns)
            out.append(first)
        else:
            out.extend(ns)
    for n in out:
        n.pop("_canon", None)
    return sorted(out, key=lambda n: n["name"])


def node_for(occ, kids):
    name = canonical(occ["name"])
    bodies = occ.get("bodies") or []
    children = list(kids)
    if len(bodies) == 1 and not children:
        n = leaf(name, bodies[0])
    else:
        body_nodes = []
        for b in bodies:
            bn = canonical(b["name"])
            if bn == name:
                bn = f"{name} body"
            n = leaf(bn, b)
            n["_canon"] = bn
            body_nodes.append(n)
        n = {"name": name, "count": 1, "material": None, "mass_g": 0, "purchased": False,
             "children": merge(body_nodes + children)}
    n["_canon"] = name
    return n


def tree(props, title):
    occs = {tuple(o["path"]): o for o in props["occurrences"]}
    kids = {}
    for path in occs:
        if path:
            kids.setdefault(path[:-1], []).append(path)

    def build(path):
        sub = [build(k) for k in sorted(kids.get(path, []))]
        return node_for(occs[path], sub)

    root = build(())
    root["name"] = title
    root.pop("_canon", None)
    return root


def total_g(n):
    own = n["mass_g"] if not n["children"] else 0
    return n["count"] * (own + sum(total_g(c) for c in n["children"]))


def walk(n):
    yield n
    for c in n["children"]:
        yield from walk(c)


def qualify(roots):
    """Rename items whose name means different things in different units."""
    seen = {}
    for unit, root in roots.items():
        for n in list(walk(root))[1:]:
            seen.setdefault(n["name"], {}).setdefault(signature(n), set()).add(unit)
    clash = {name for name, sigs in seen.items() if len(sigs) > 1}
    for unit, root in roots.items():
        for n in list(walk(root))[1:]:
            if n["name"] in clash:
                n["name"] = f"{root['name']} {n['name'][0].lower()}{n['name'][1:]}"
        for n in walk(root):
            n["children"].sort(key=lambda c: c["name"])


def main(argv):
    units = argv or UNITS
    os.makedirs(os.path.join(GAME, "erp"), exist_ok=True)
    roots = {}
    for unit in units:
        props = mass_properties(os.path.join(GAME, "models", f"{unit}.sc"))
        roots[unit] = tree(props, TITLES.get(unit, unit))
    qualify(roots)
    for unit, root in roots.items():
        out = os.path.join(GAME, "erp", f"{unit}.json")
        with open(out, "w") as f:
            json.dump(root, f, indent=1)
            f.write("\n")
        print(f"{unit}: {total_g(root) / 1000.0:.1f} kg -> {os.path.relpath(out, GAME)}")


if __name__ == "__main__":
    main(sys.argv[1:])
