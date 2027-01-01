//! Convex hulls for moving colliders. A moving body collides as a few convex pieces (a physics
//! engine cannot collide two arbitrary meshes that both move), so each baked part carries the
//! hulls of its mesh: one hull, or a few that follow the part's hollows and notches.
//!
//! The hull is an incremental one (add a point, remove the faces it sees, close the horizon) over
//! a bounded set of candidate points, in f64 with a tolerance scaled to the part's size. Pieces
//! come from splitting the mesh in half across its longest side while that makes the hulls
//! noticeably smaller: an L-shaped bracket becomes two boxes, a box stays one.

/// The most points a hull keeps: physics engines take a hull of up to a few hundred points.
pub const MAX_HULL_POINTS: usize = 256;
/// The most candidate points a hull is built from; a denser mesh is thinned to its extremes.
const MAX_CANDIDATES: usize = 3_000;
/// Directions the thinning keeps the extreme point along.
const THIN_DIRECTIONS: usize = 400;
/// How many halvings a part may take: at most `2^MAX_SPLIT_DEPTH` pieces.
pub const MAX_SPLIT_DEPTH: u32 = 3;
/// A split is kept when the two halves' hulls hold at most this share of the whole's volume.
const SPLIT_GAIN: f64 = 0.85;

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: P) -> f64 {
    dot(a, a).sqrt()
}

/// A convex hull: its corner points and its outward triangles (indices into `points`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Hull {
    pub points: Vec<P>,
    pub triangles: Vec<[usize; 3]>,
}

impl Hull {
    /// The enclosed volume.
    pub fn volume(&self) -> f64 {
        let Some(&o) = self.points.first() else { return 0.0 };
        self.triangles
            .iter()
            .map(|t| {
                let (a, b, c) = (self.points[t[0]], self.points[t[1]], self.points[t[2]]);
                dot(sub(a, o), cross(sub(b, o), sub(c, o))) / 6.0
            })
            .sum::<f64>()
            .abs()
    }
}

/// The convex hull of `points`, or `None` when they are fewer than four, not finite, or all on
/// one plane (a flat part has no volume to collide with as a hull).
pub fn convex_hull(points: &[P]) -> Option<Hull> {
    let pts = candidates(points)?;
    let hull = hull_of(&pts)?;
    if hull.points.len() <= MAX_HULL_POINTS {
        return Some(hull);
    }
    // Too many corners: keep the extremes of the hull along fewer directions and hull those.
    let fewer = extremes(&hull.points, MAX_HULL_POINTS / 2);
    hull_of(&fewer)
}

/// The finite points, without repeats, thinned to their extremes when there are too many.
fn candidates(points: &[P]) -> Option<Vec<P>> {
    let mut pts: Vec<P> = points.iter().copied().filter(|p| p.iter().all(|v| v.is_finite())).collect();
    if pts.len() < 4 {
        return None;
    }
    pts.sort_by(|a, b| a.iter().zip(b).map(|(x, y)| x.total_cmp(y)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal));
    pts.dedup();
    if pts.len() > MAX_CANDIDATES {
        pts = extremes(&pts, THIN_DIRECTIONS);
    }
    (pts.len() >= 4).then_some(pts)
}

/// The point farthest along each of `n` directions spread evenly over the sphere (a spiral),
/// without repeats: the corners a hull of many points mostly keeps.
fn extremes(points: &[P], n: usize) -> Vec<P> {
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    let mut picked: Vec<usize> = (0..n)
        .filter_map(|i| {
            let z = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let a = golden * i as f64;
            let d = [r * cad_geom::det::cos(a), r * cad_geom::det::sin(a), z];
            (0..points.len()).max_by(|&x, &y| dot(points[x], d).total_cmp(&dot(points[y], d)))
        })
        .collect();
    picked.sort_unstable();
    picked.dedup();
    picked.into_iter().map(|i| points[i]).collect()
}

/// One hull face: its corners (indices into the candidate points), outward normal and offset.
#[derive(Clone, Copy)]
struct Face {
    v: [usize; 3],
    n: P,
    d: f64,
    alive: bool,
}

fn face(pts: &[P], v: [usize; 3]) -> Face {
    let n = cross(sub(pts[v[1]], pts[v[0]]), sub(pts[v[2]], pts[v[0]]));
    let l = len(n);
    let n = if l > 0.0 { [n[0] / l, n[1] / l, n[2] / l] } else { [0.0; 3] };
    Face { v, n, d: dot(n, pts[v[0]]), alive: true }
}

fn hull_of(pts: &[P]) -> Option<Hull> {
    let (lo, hi) = pts.iter().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), p| {
        ([lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])], [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])])
    });
    let size = len(sub(hi, lo));
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    let eps = size * 1e-9;
    // A first tetrahedron from points far apart.
    let a = (0..pts.len()).min_by(|&x, &y| pts[x][0].total_cmp(&pts[y][0]))?;
    let b = (0..pts.len()).max_by(|&x, &y| len(sub(pts[x], pts[a])).total_cmp(&len(sub(pts[y], pts[a]))))?;
    let ab = sub(pts[b], pts[a]);
    let c = (0..pts.len()).max_by(|&x, &y| len(cross(ab, sub(pts[x], pts[a]))).total_cmp(&len(cross(ab, sub(pts[y], pts[a])))))?;
    let normal = cross(ab, sub(pts[c], pts[a]));
    if len(normal) <= eps * size {
        return None;
    }
    let d = (0..pts.len()).max_by(|&x, &y| dot(normal, sub(pts[x], pts[a])).abs().total_cmp(&dot(normal, sub(pts[y], pts[a])).abs()))?;
    if dot(normal, sub(pts[d], pts[a])).abs() / len(normal) <= eps * 10.0 {
        return None;
    }
    let mut faces: Vec<Face> = Vec::new();
    let centre = [0, 1, 2].map(|k| (pts[a][k] + pts[b][k] + pts[c][k] + pts[d][k]) / 4.0);
    for v in [[a, b, c], [a, b, d], [a, c, d], [b, c, d]] {
        let mut f = face(pts, v);
        if dot(f.n, centre) - f.d > 0.0 {
            f = face(pts, [v[0], v[2], v[1]]);
        }
        faces.push(f);
    }
    let mut used = vec![false; pts.len()];
    for i in [a, b, c, d] {
        used[i] = true;
    }
    // Points farthest from the start first: fewer faces are made and removed again.
    let mut order: Vec<usize> = (0..pts.len()).filter(|&i| !used[i]).collect();
    order.sort_by(|&x, &y| len(sub(pts[y], centre)).total_cmp(&len(sub(pts[x], centre))));
    for p in order {
        let visible: Vec<usize> = (0..faces.len()).filter(|&f| faces[f].alive && dot(faces[f].n, pts[p]) - faces[f].d > eps).collect();
        if visible.is_empty() {
            continue;
        }
        // The horizon: edges of a visible face whose reverse belongs to no visible face.
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for &f in &visible {
            let v = faces[f].v;
            for (s, e) in [(v[0], v[1]), (v[1], v[2]), (v[2], v[0])] {
                if let Some(k) = edges.iter().position(|&(x, y)| x == e && y == s) {
                    edges.swap_remove(k);
                } else {
                    edges.push((s, e));
                }
            }
            faces[f].alive = false;
        }
        for (s, e) in edges {
            faces.push(face(pts, [s, e, p]));
        }
        if faces.len() > 64 * MAX_CANDIDATES {
            faces.retain(|f| f.alive);
        }
    }
    // Keep only the corners the faces use, renumbered.
    let mut index = vec![usize::MAX; pts.len()];
    let mut points = Vec::new();
    let mut triangles = Vec::new();
    for f in faces.iter().filter(|f| f.alive) {
        let t = f.v.map(|v| {
            if index[v] == usize::MAX {
                index[v] = points.len();
                points.push(pts[v]);
            }
            index[v]
        });
        triangles.push(t);
    }
    (triangles.len() >= 4).then_some(Hull { points, triangles })
}

/// Convex pieces that together cover a closed triangle mesh: its hull, cut in half across the
/// longest side of its box while the halves' hulls are clearly smaller than the whole's, up to
/// [`MAX_SPLIT_DEPTH`] times. Each piece is its hull's corner points.
///
/// The triangles are clipped to each half rather than sorted by their centres, so a long triangle
/// that crosses the cut adds only its part on that side. The hull of a closed surface clipped to
/// a half-space is the hull of the solid's part there (the cut's cap lies on the clipped rim), so
/// the pieces cover the solid.
pub fn convex_pieces(positions: &[P], triangles: &[[u32; 3]]) -> Vec<Vec<P>> {
    let polygons: Vec<Vec<P>> = triangles
        .iter()
        .filter_map(|t| {
            let corners = t.map(|i| positions.get(i as usize).copied());
            let [Some(a), Some(b), Some(c)] = corners else { return None };
            [a, b, c].iter().flatten().all(|v| v.is_finite()).then(|| vec![a, b, c])
        })
        .collect();
    let mut out = Vec::new();
    split(&polygons, 0, &mut out);
    out
}

/// The part of a convex polygon on one side of the plane `p[axis] = at` (`below`: the lower side).
fn clip(polygon: &[P], axis: usize, at: f64, below: bool) -> Vec<P> {
    let inside = |p: &P| if below { p[axis] <= at } else { p[axis] >= at };
    let mut out = Vec::with_capacity(polygon.len() + 2);
    for (i, &p) in polygon.iter().enumerate() {
        let q = polygon[(i + 1) % polygon.len()];
        if inside(&p) {
            out.push(p);
        }
        if inside(&p) != inside(&q) {
            let d = q[axis] - p[axis];
            if d != 0.0 {
                let t = (at - p[axis]) / d;
                out.push([0, 1, 2].map(|k| if k == axis { at } else { p[k] + t * (q[k] - p[k]) }));
            }
        }
    }
    out
}

fn split(polygons: &[Vec<P>], depth: u32, out: &mut Vec<Vec<P>>) {
    let points: Vec<P> = polygons.iter().flatten().copied().collect();
    let Some(whole) = convex_hull(&points) else { return };
    if depth < MAX_SPLIT_DEPTH {
        let (lo, hi) = whole.points.iter().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), p| {
            ([lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])], [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])])
        });
        // The longest side; on a tie, the first.
        let axis = (0..3).fold(0, |best, k| if hi[k] - lo[k] > hi[best] - lo[best] { k } else { best });
        let at = (lo[axis] + hi[axis]) / 2.0;
        let halves =
            [true, false].map(|below| polygons.iter().map(|poly| clip(poly, axis, at, below)).filter(|poly| poly.len() >= 3).collect::<Vec<_>>());
        let hulls = halves.each_ref().map(|h| convex_hull(&h.iter().flatten().copied().collect::<Vec<_>>()));
        if let [Some(a), Some(b)] = &hulls
            && a.volume() + b.volume() <= SPLIT_GAIN * whole.volume()
        {
            for half in &halves {
                split(half, depth + 1, out);
            }
            return;
        }
    }
    out.push(whole.points);
}
