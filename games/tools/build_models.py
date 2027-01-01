#!/usr/bin/env python3
"""Regenerate the games' CAD designs with SolidCraft itself.

    python3 games/tools/build_models.py                 # write the command scripts only
    python3 games/tools/build_models.py --build         # ... and build every .sc, thumbnail and manifest
    python3 games/tools/build_models.py --build --only iron-tread/heavy-tank

Each design has a command script in games/<game>/models/src/<name>.json (the reproducible
source: `solidcraft-cli run src/<name>.json --save <name>.sc` rebuilds it), the saved design
games/<game>/models/<name>.sc, a thumbnail in games/<game>/models/thumbs/<name>.png and a row
in games/<game>/models/manifest.json with its mass, bounding box, materials and joints as
SolidCraft measured them.

The CLI is `solidcraft-cli` on PATH, or the one SOLIDCRAFT_CLI names.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import brickyard  # noqa: E402
import foundry_front  # noqa: E402
import iron_tread  # noqa: E402
import physics_sandbox  # noqa: E402

GAMES = {
    "brickyard": brickyard.DESIGNS,
    "iron-tread": iron_tread.DESIGNS,
    "foundry-front": foundry_front.DESIGNS,
    "physics-sandbox": physics_sandbox.DESIGNS,
}
ROOT = os.path.dirname(HERE)

CHECKS = {
    "commands": [
        {"command": "assembly.mass_properties", "params": {}},
        {"command": "joint.list", "params": {}},
        {"command": "inspect.measure", "params": {"summary": True}},
        {"command": "inspect.interference", "params": {}},
    ]
}


def cli():
    return os.environ.get("SOLIDCRAFT_CLI", "solidcraft-cli")


def run(args, timeout=3600):
    t0 = time.time()
    p = subprocess.run([cli()] + args, capture_output=True, text=True, timeout=timeout)
    dt = time.time() - t0
    if p.returncode != 0:
        raise RuntimeError(f"{' '.join(args)} failed ({p.returncode}) after {dt:.0f}s:\n{p.stderr[-4000:]}\n{p.stdout[-2000:]}")
    return p.stdout, dt


def write_script(game, name, builder):
    src = os.path.join(ROOT, game, "models", "src")
    os.makedirs(src, exist_ok=True)
    s = builder()
    path = os.path.join(src, name + ".json")
    doc = {"title": s.title, "generator": f"games/tools/build_models.py ({builder.__module__}.{builder.__name__})"}
    doc.update(s.to_json())
    with open(path, "w") as f:
        json.dump(doc, f, indent=1)
        f.write("\n")
    return path, s


def _r(v, nd=1):
    if isinstance(v, (list, tuple)):
        return [_r(x, nd) for x in v]
    return round(v, nd) if isinstance(v, float) else v


def run_checks(sc, commands):
    with tempfile.TemporaryDirectory() as td:
        checks = os.path.join(td, "checks.json")
        out = os.path.join(td, "out.json")
        with open(checks, "w") as f:
            json.dump({"commands": commands}, f)
        run(["run", checks, "--in", sc, "--results", "--quiet", "--json-out", out])
        with open(out) as f:
            return json.load(f)


def summarise(mass, joints, measure, interference):
    """The numbers the wiki and the game builds want, out of the check replies."""
    occ_name = {}
    components = []
    total_kg = 0.0
    moment = [0.0, 0.0, 0.0]
    materials = {}
    for o in mass.get("occurrences", []):
        occ_name[o["occurrence"]] = o["name"]
        bodies = o.get("bodies", [])
        if not bodies:
            continue
        kg = sum(b.get("mass_kg") or 0.0 for b in bodies)
        for b in bodies:
            materials[b.get("material") or "Default"] = materials.get(b.get("material") or "Default", 0.0) + (b.get("mass_kg") or 0.0)
        components.append({"name": o["name"], "mass_kg": _r(kg), "bodies": [b["name"] for b in bodies]})
    for g in mass.get("groups", []):
        m = g.get("mass")
        if m:
            total_kg += m["mass_kg"]
            for i in range(3):
                moment[i] += m["mass_kg"] * m["center_of_mass_mm"][i]
    com = [moment[i] / total_kg for i in range(3)] if total_kg > 0 else None
    bbox = measure["total"]["bbox"]
    out = {
        "mass_kg": _r(total_kg, 3),
        "center_of_mass_mm": _r(com),
        "bbox_mm": {"min": _r(bbox["min"]), "max": _r(bbox["max"])},
        "size_mm": _r([bbox["max"][i] - bbox["min"][i] for i in range(3)]),
        "bodies": measure.get("body_count"),
        "all_closed": all(b.get("closed") for b in measure.get("bodies", [])),
        "mass_by_material_kg": {k: _r(v) for k, v in sorted(materials.items())},
        "interferences": interference.get("count"),
        "interference_check_complete": not interference.get("truncated") and not interference.get("budget_exceeded") and not interference.get("unchecked"),
    }
    if len(components) > 1:
        out["components"] = components
    js = []
    for j in joints.get("joints", []):
        row = {
            "name": j["name"],
            "type": j["type"],
            "a": occ_name.get(j["a"], j["a"]),
            "b": occ_name.get(j["b"], j["b"]),
        }
        if j["type"] != "rigid":
            row["origin_mm"] = _r(j["frame_a"]["origin"])
            row["axis"] = _r(j["frame_a"]["z"], 3)
            lim = [v.get("limits") for v in j.get("values", [])]
            if any(lim):
                row["limits"] = lim[0] if len(lim) == 1 else lim
                row["unit"] = j["values"][0]["unit"]
        js.append(row)
    if js:
        jname = {j["id"]: j["name"] for j in joints.get("joints", [])}
        out["joints"] = js
        out["motion_links"] = [{"driver": jname.get(k["a"], k["a"]), "driven": jname.get(k["b"], k["b"]), "ratio": k["ratio"]} for k in joints.get("links", [])]
        out["fixed"] = [occ_name.get(i, i) for i in joints.get("fixed", []) if i != 0]
        out["conflicts"] = joints.get("conflicts", [])
    return out


def verify(key, info, expect):
    """The checks every design must pass; a failure stops the run with what failed."""
    bad = []
    if not info["all_closed"]:
        bad.append("a body is not closed")
    if info["interferences"] != 0 or not info["interference_check_complete"]:
        bad.append(f"interference: {info['interferences']} (complete: {info['interference_check_complete']})")
    if info.get("conflicts"):
        bad.append(f"joint conflicts: {info['conflicts']}")
    for j in info.get("joints", []):
        ft = info.get("free_travel", {}).get(j["name"])
        if ft and j.get("limits"):
            lo, hi = j["limits"]
            if (ft["min"] is not None and lo < ft["min"] - 1e-6) or (ft["max"] is not None and hi > ft["max"] + 1e-6):
                bad.append(f"{j['name']}: limits {j['limits']} outside its free travel {ft}")
    dt = info.get("drive_test")
    if dt:
        if not dt["moved"]:
            bad.append("a drive moved nothing")
        for d in dt["drive"]:
            got = dt["values"].get(d["joint"])
            if got is None or abs(got - d["value"]) > 1e-3:
                bad.append(f"drive {d['joint']} to {d['value']} read back {got}")
    links = {(m["driver"], m["driven"]): m["ratio"] for m in info.get("motion_links", [])}
    if dt:
        driven = {d["joint"]: d["value"] for d in dt["drive"]}
        for (a, b), ratio in links.items():
            if a in driven:
                want = ratio * driven[a]
                got = dt["values"].get(b)
                if got is None or abs(got - want) > 1e-3:
                    bad.append(f"link {a} -> {b}: {got}, expected {want}")
    for k, want in (expect or {}).items():
        got = {
            "moving_joints": len([j for j in info.get("joints", []) if j["type"] != "rigid"]),
            "rigid_joints": len([j for j in info.get("joints", []) if j["type"] == "rigid"]),
            "motion_links": len(info.get("motion_links", [])),
            "components": len(info.get("components", [])),
        }.get(k)
        if got != want:
            bad.append(f"{k}: {got}, expected {want}")
    if bad:
        raise RuntimeError(f"{key} failed its checks:\n  " + "\n  ".join(bad))


def build(game, name, title, src, drives):
    models = os.path.join(ROOT, game, "models")
    sc = os.path.join(models, name + ".sc")
    thumbs = os.path.join(models, "thumbs")
    os.makedirs(thumbs, exist_ok=True)
    _, t_build = run(["run", src, "--save", sc, "--quiet"])
    mass, joints, measure, interference = run_checks(sc, CHECKS["commands"])
    info = {"title": title, "file": f"models/{name}.sc", "source": f"models/src/{name}.json", "thumbnail": f"models/thumbs/{name}.png"}
    info.update(summarise(mass, joints, measure, interference))
    # Free travel of every limited joint, on a copy: the saved limits must lie inside it.
    limited = [j["name"] for j in info.get("joints", []) if j.get("limits")]
    if limited:
        res = run_checks(sc, [{"command": "joint.find_limits", "params": {"joint": n}} for n in limited])
        info["free_travel"] = {}
        for n, r in zip(limited, res):
            v = r["values"][0]
            info["free_travel"][n] = {"min": _r(v.get("min"), 2), "min_by": (v.get("min_by") or {}).get("b") if isinstance(v.get("min_by"), dict) else v.get("min_by"), "max": _r(v.get("max"), 2), "max_by": (v.get("max_by") or {}).get("b") if isinstance(v.get("max_by"), dict) else v.get("max_by")}
    # Drive tests: drive the joints given and read every joint back.
    if drives:
        cmds = [{"command": "joint.drive", "params": {"joint": j, "value": v}} for j, v in drives] + [{"command": "joint.list", "params": {}}]
        res = run_checks(sc, cmds)
        moved = all(r.get("moved", True) for r in res[:-1])
        values = {j["name"]: _r(j["values"][0]["value"], 3) for j in res[-1]["joints"] if j.get("values")}
        info["drive_test"] = {"drive": [{"joint": j, "value": v} for j, v in drives], "moved": moved, "values": values}
    png = os.path.join(thumbs, name + ".png")
    run(["snapshot", "--in", sc, "--out", png, "--view", "iso", "--width", "480", "--height", "320", "--no-grid", "--no-axes"] + SNAPSHOT_EXTRA.get(f"{game}/{name}", []))
    return info


# Extra snapshot options: see-through walls where the interesting part is inside.
SNAPSHOT_EXTRA = {
    "foundry-front/factory": ["--body", "Hall:opacity=0.25"],
}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--build", action="store_true")
    ap.add_argument("--only", action="append", default=[], help="game/name, repeatable")
    ap.add_argument("--table", action="store_true", help="print the manifests as the wiki's Markdown tables")
    a = ap.parse_args()
    if a.table:
        print_tables()
        return
    manifests = {}
    for game, designs in GAMES.items():
        for name, builder in designs.items():
            key = f"{game}/{name}"
            if a.only and key not in a.only:
                continue
            path, s = write_script(game, name, builder)
            print(f"wrote {os.path.relpath(path, ROOT)} ({len(s.commands)} commands)")
            if a.build:
                t0 = time.time()
                info = build(game, name, s.title, path, getattr(s, "drives", []))
                verify(key, info, getattr(s, "expect", None))
                manifests.setdefault(game, {})[name] = info
                print(f"built and checked {key} in {time.time() - t0:.0f} s: {info['mass_kg']} kg, {info['bodies']} bodies, {len(info.get('joints', []))} joints")
    for game, rows in manifests.items():
        mpath = os.path.join(ROOT, game, "models", "manifest.json")
        old = {}
        if os.path.exists(mpath):
            with open(mpath) as f:
                old = json.load(f).get("designs", {})
        old.update(rows)
        with open(mpath, "w") as f:
            json.dump({"units": "mm, kg", "axes": "+X forward, +Y left, +Z up, ground at Z 0", "designs": dict(sorted(old.items()))}, f, indent=1)
            f.write("\n")
    if a.build:
        write_attribution()


def print_tables():
    """The wiki's tables (docs/game-engine/wiki/cad-assets.md), from the manifests."""
    for game in GAMES:
        mpath = os.path.join(ROOT, game, "models", "manifest.json")
        if not os.path.exists(mpath):
            continue
        with open(mpath) as f:
            designs = json.load(f)["designs"]
        print(f"\n#### {game}\n")
        print("| Design | Mass | Size X x Y x Z (mm) | Bodies | Materials (kg) | Joints | Thumbnail |")
        print("|---|---|---|---|---|---|---|")
        for name, d in designs.items():
            kg = d["mass_kg"]
            mass = f"{kg / 1000:,.2f} t" if kg >= 1000 else (f"{kg:,.1f} kg" if kg >= 1 else f"{kg * 1000:,.1f} g")
            size = " x ".join(f"{v:,.0f}" if v >= 100 else f"{v:g}" for v in d["size_mm"])
            mats = ", ".join((f"{m} {v * 1000:,.1f} g" if v < 1 else f"{m} {v:,.1f}" if v < 10 else f"{m} {v:,.0f}") for m, v in d["mass_by_material_kg"].items())
            js = d.get("joints", [])
            moving = [j for j in js if j["type"] != "rigid"]
            jtxt = f"{len(moving)} moving, {len(js) - len(moving)} rigid, {len(d.get('motion_links', []))} links" if js else "none"
            print(f"| [{name}](../../../games/{game}/{d['file']}) | {mass} | {size} | {d['bodies']} | {mats} | {jtxt} | ![{name}](../../../games/{game}/{d['thumbnail']}) |")
        for name, d in designs.items():
            js = [j for j in d.get("joints", []) if j["type"] != "rigid"]
            if not js:
                continue
            print(f"\n{game}/{name} joints (origin and axis in the design's frame, mm; free travel from `joint.find_limits`):\n")
            print("| Joint | Type | Parts | Origin | Axis | Limits | Free travel |")
            print("|---|---|---|---|---|---|---|")
            groups = {}
            for j in js:
                groups.setdefault(j["name"].rstrip("0123456789"), []).append(j)
            for key, members in groups.items():
                j = members[0]
                if len(members) > 1:
                    j = dict(j, name=f"{members[0]['name']} (and {len(members) - 1} more, along X)")
                ft = d.get("free_travel", {}).get(members[0]["name"])
                fts = f"{ft['min']} to {ft['max']}" if ft else ""
                lim = f"{j['limits'][0]:g} to {j['limits'][1]:g} {j['unit']}" if j.get("limits") else "free"
                print(f"| {j['name']} | {j['type']} | {j['a'].split(':')[0]} / {j['b'].split(':')[0]} | {j['origin_mm']} | {j['axis']} | {lim} | {fts} |")


def write_attribution():
    """One ATTRIBUTION row per thumbnail (cargo xtask assets), folded into ATTRIBUTION.md on main."""
    repo = os.path.dirname(ROOT)
    rows = ["| File | Author | Source | Licence |", "|---|---|---|---|"]
    for game in GAMES:
        thumbs = os.path.join(ROOT, game, "models", "thumbs")
        if not os.path.isdir(thumbs):
            continue
        for f in sorted(os.listdir(thumbs)):
            if f.endswith(".png"):
                rows.append(f"| games/{game}/models/thumbs/{f} | SolidCraft contributors | Original: rendered by `solidcraft-cli snapshot` from games/{game}/models/{f[:-4]}.sc (games/tools/build_models.py) | MIT OR Apache-2.0 |")
    path = os.path.join(repo, "attribution", "pending", "game-cad-assets.md")
    with open(path, "w") as f:
        f.write("\n".join(rows) + "\n")


if __name__ == "__main__":
    main()
