"""Brickyard: paddle, ball, brick and arena walls.

These parts are parametric in the design itself: their sketches, boxes and fillets are
driven by named parameters, so `solidcraft-cli run --in brick.sc --param BL=90 --save
brick-long.sc` makes a longer brick with its chamfers still on its edges.
"""

from sc import Script


def paddle():
    s = Script("Brickyard paddle")
    s.param("PL", "120 mm", "paddle length (X)")
    s.param("PW", "24 mm", "paddle depth (Y)")
    s.param("PH", "16 mm", "paddle height (Z)")
    s.param("PE", "10 mm", "plan-view corner radius")
    s.param("PR", "3 mm", "top edge round")
    s.sketch("Paddle outline", "XY")
    s.cmd(
        "sketch.draw.dimensioned",
        command="sketch.rectangle.center",
        params={"center": [0, 0], "corner": [60, 12]},
        dimensions={"width": "PL", "height": "PW"},
    )
    s.finish()
    s.extrude("Paddle", "PH", name="Paddle", sketch="Paddle outline")
    s.fillet("Paddle ends", [[60, 12, 8], [-60, 12, 8], [60, -12, 8], [-60, -12, 8]], "PE")
    # One pick takes the whole tangent rim once the corners are round.
    s.fillet("Paddle rim", [[0, 12, 16]], "PR")
    s.material(["Paddle"], "Aluminum")
    s.colour(["Paddle"], "#d8dde3", 0.9, 0.3)
    return s


def ball():
    s = Script("Brickyard ball")
    s.param("BD", "16 mm", "ball diameter")
    s.sphere("Ball", "BD/2", [0, 0, 0])
    s.material(["Ball"], "Steel")
    s.colour(["Ball"], "#c9ced6", 1.0, 0.15)
    return s


def _brick(title, material, colour, metallic, roughness):
    s = Script(title)
    s.param("BL", "60 mm", "brick length (X)")
    s.param("BW", "24 mm", "brick depth (Y)")
    s.param("BH", "20 mm", "brick height (Z)")
    s.param("BC", "2 mm", "top edge chamfer")
    s.sketch("Brick outline", "XY")
    s.cmd(
        "sketch.draw.dimensioned",
        command="sketch.rectangle.center",
        params={"center": [0, 0], "corner": [30, 12]},
        dimensions={"width": "BL", "height": "BW"},
    )
    s.finish()
    s.extrude("Brick", "BH", name="Brick", sketch="Brick outline")
    s.chamfer("Brick top chamfer", [[0, 12, 20], [0, -12, 20], [30, 0, 20], [-30, 0, 20]], "BC")
    s.chamfer("Brick corner chamfer", [[30, 12, 10], [-30, 12, 10], [30, -12, 10], [-30, -12, 10]], "BC")
    s.material(["Brick"], material)
    s.colour(["Brick"], colour, metallic, roughness)
    return s


def brick():
    # Clay brick: two hits in the game (its material is Concrete, the nearest CAD material).
    return _brick("Brickyard brick", "Concrete", "#b5523b", 0.0, 0.8)


def brick_steel():
    # Steel brick: the same outline in Steel, so it weighs 3.3 times as much; three hits.
    return _brick("Brickyard steel brick", "Steel", "#6f7c8a", 1.0, 0.3)


def brick_glass():
    # Glass brick: breaks at the first hit and throws shards.
    return _brick("Brickyard glass brick", "Glass", "#9fd8ea", 0.0, 0.05)


def glass_shard():
    s = Script("Brickyard glass shard")
    s.param("GS", "4 mm", "shard thickness (Z)")
    # A splinter: an uneven triangle, thin, so a broken brick scatters recognisable pieces.
    s.profile_extrude("Shard", "XY", [[-9, -5], [10, -2], [-3, 7]], "GS", name="Shard")
    s.material(["Shard"], "Glass")
    s.colour(["Shard"], "#9fd8ea", 0.0, 0.05)
    return s


def segment():
    s = Script("Brickyard display segment")
    s.param("SL", "36 mm", "segment length (X)")
    s.param("SW", "8 mm", "segment width (Y)")
    s.param("SH", "4 mm", "segment height (Z)")
    # One bar of a seven-segment digit; the score and level read out in CAD bars.
    s.box("Segment", "SL", "SW", "SH", corner=["-SL/2", "-SW/2", 0])
    s.chamfer("Segment ends", [[18, 0, 4], [-18, 0, 4]], 2, body="Segment")
    s.material(["Segment"], "ABS Plastic")
    s.colour(["Segment"], "#ffb020", 0.0, 0.4)
    return s


def arena():
    s = Script("Brickyard arena")
    s.param("AW", "800 mm", "inside width (X)")
    s.param("AD", "1000 mm", "inside depth (Y)")
    s.param("WT", "30 mm", "wall thickness")
    s.param("WH", "40 mm", "wall height")
    s.param("FT", "10 mm", "floor thickness")
    # The open side (-Y) is where the paddle plays; the walls close the other three sides.
    s.box("Floor", "AW + 2*WT", "AD + WT", "FT", corner=["-AW/2 - WT", "-AD/2", "-FT"])
    s.box("Wall left", "WT", "AD", "WH", corner=["-AW/2 - WT", "-AD/2", 0])
    s.box("Wall right", "WT", "AD", "WH", corner=["AW/2", "-AD/2", 0])
    s.box("Wall back", "AW + 2*WT", "WT", "WH", corner=["-AW/2 - WT", "AD/2", 0])
    s.chamfer("Back wall chamfer", [[0, 500, 40]], 4, body="Wall back")
    s.material(["Floor"], "Concrete")
    s.material(["Wall left", "Wall right", "Wall back"], "Concrete")
    s.colour(["Floor"], "#3a4048", 0.0, 0.9)
    s.colour(["Wall left", "Wall right", "Wall back"], "#8a9099", 0.0, 0.7)
    return s


DESIGNS = {
    "paddle": paddle,
    "ball": ball,
    "brick": brick,
    "brick-steel": brick_steel,
    "brick-glass": brick_glass,
    "glass-shard": glass_shard,
    "segment": segment,
    "arena": arena,
}
