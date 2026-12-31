//! Collision geometry: sphere, box, capsule and convex hull shapes, overlap
//! tests, line traces and sphere sweeps. All queries are exact except
//! segment-versus-box distance, which is found by a convex 1-D search.

use std::sync::Arc;

use unrealrs_core::{Transform, Vector};

use crate::trimesh::{PlacedMesh, TriMesh};

/// A convex hull, as a static mesh's convex collision elements are: its corner
/// points, with the directions of its faces and edges worked out once.
#[derive(Debug, PartialEq)]
pub struct Hull {
    points: Vec<Vector>,
    /// Outward unit normals, one per face.
    normals: Vec<Vector>,
    /// Unit directions of its edges, one per direction (either sense).
    edges: Vec<Vector>,
    volume: f64,
    /// Its faces' outlines, corners in order round each.
    rings: Vec<Vec<Vector>>,
}

impl Hull {
    /// The hull of `points` (at least four, not all in one plane). Points
    /// inside it are dropped.
    pub fn new(points: &[Vector]) -> Result<Hull, String> {
        if points.len() < 4 {
            return Err("convex: needs at least four points".into());
        }
        let reach = points.iter().fold(0.0_f64, |m, p| m.max(p.size())).max(1.0);
        let eps = 1e-7 * reach;
        let mut normals: Vec<Vector> = Vec::new();
        let mut faces: Vec<(Vector, Vec<Vector>)> = Vec::new();
        let n = points.len();
        for i in 0..n {
            for j in i + 1..n {
                for k in j + 1..n {
                    let (a, b, c) = (points[i], points[j], points[k]);
                    let cross = (b - a).cross(c - a);
                    if cross.size() <= eps * reach {
                        continue;
                    }
                    let mut normal = cross / cross.size();
                    let side = |p: &Vector| (*p - a).dot(normal);
                    let (low, high) = points.iter().fold((0.0_f64, 0.0_f64), |(l, h), p| {
                        (l.min(side(p)), h.max(side(p)))
                    });
                    if high > eps && low < -eps {
                        continue;
                    }
                    if high > eps {
                        normal = -normal;
                    }
                    if normals.iter().any(|m| m.dot(normal) > 1.0 - 1e-9) {
                        continue;
                    }
                    let on_face: Vec<Vector> = points
                        .iter()
                        .copied()
                        .filter(|p| (*p - a).dot(normal).abs() <= eps)
                        .collect();
                    normals.push(normal);
                    faces.push((normal, on_face));
                }
            }
        }
        if faces.len() < 4 {
            return Err("convex: the points must not all lie in one plane".into());
        }
        let mut edges: Vec<Vector> = Vec::new();
        let mut volume = 0.0;
        let mut used: Vec<Vector> = Vec::new();
        let mut rings = Vec::new();
        for (normal, on_face) in &faces {
            // The face's outline: the 2-D hull of its points, corners only.
            let mid = on_face.iter().fold(Vector::ZERO, |s, p| s + *p) / on_face.len() as f64;
            let far = on_face
                .iter()
                .copied()
                .max_by(|a, b| (*a - mid).size().total_cmp(&(*b - mid).size()))
                .unwrap_or(mid);
            let u = (far - mid) / (far - mid).size().max(1e-300);
            let v = normal.cross(u);
            let ring = outline(on_face, mid, u, v, eps);
            let mut area = 0.0;
            for w in 0..ring.len() {
                let (p, q) = (ring[w], ring[(w + 1) % ring.len()]);
                area += (p - mid).cross(q - mid).dot(*normal) * 0.5;
                let e = q - p;
                if e.size() > eps {
                    let e = e / e.size();
                    if !edges.iter().any(|f| f.dot(e).abs() > 1.0 - 1e-9) {
                        edges.push(e);
                    }
                }
                used.push(p);
            }
            volume += area * normal.dot(mid) / 3.0;
            rings.push(ring);
        }
        let mut corners: Vec<Vector> = Vec::new();
        for p in used {
            if !corners.iter().any(|c| (*c - p).size() <= eps) {
                corners.push(p);
            }
        }
        Ok(Hull {
            points: corners,
            normals,
            edges,
            volume,
            rings,
        })
    }

    /// Its volume, centroid and second moment, from the tetrahedra between
    /// a point inside it and its faces' triangles.
    pub(crate) fn spread(&self) -> crate::mass::Spread {
        let o = self.points.iter().fold(Vector::ZERO, |s, p| s + *p) / self.points.len() as f64;
        let mut volume = 0.0;
        let mut first = Vector::ZERO;
        let mut second = [[0.0; 3]; 3];
        for ring in &self.rings {
            let mid = ring.iter().fold(Vector::ZERO, |s, p| s + *p) / ring.len() as f64 - o;
            for w in 0..ring.len() {
                let (b, c) = (ring[w] - o, ring[(w + 1) % ring.len()] - o);
                let v = mid.cross(b).dot(c).abs() / 6.0;
                let sum = mid + b + c;
                volume += v;
                first = first + sum * (v / 4.0);
                for (i, row) in second.iter_mut().enumerate() {
                    for (j, out) in row.iter_mut().enumerate() {
                        let g = crate::mass::get;
                        *out += v / 20.0
                            * (g(mid, i) * g(mid, j)
                                + g(b, i) * g(b, j)
                                + g(c, i) * g(c, j)
                                + g(sum, i) * g(sum, j));
                    }
                }
            }
        }
        let c = first / volume;
        for (i, row) in second.iter_mut().enumerate() {
            for (j, out) in row.iter_mut().enumerate() {
                *out -= volume * crate::mass::get(c, i) * crate::mass::get(c, j);
            }
        }
        crate::mass::Spread {
            volume,
            centroid: c + o,
            second,
        }
    }

    /// Its corner points, in its own space.
    pub fn points(&self) -> &[Vector] {
        &self.points
    }

    /// Its faces' outlines, corners in order round each, in its own space.
    pub fn faces(&self) -> &[Vec<Vector>] {
        &self.rings
    }

    /// cm³.
    pub fn volume(&self) -> f64 {
        self.volume
    }
}

/// The corners of points lying in one plane, in order round it: Andrew's
/// monotone chain on their `u`, `v` coordinates, dropping points on an edge.
fn outline(points: &[Vector], mid: Vector, u: Vector, v: Vector, eps: f64) -> Vec<Vector> {
    let mut flat: Vec<(f64, f64, Vector)> = points
        .iter()
        .map(|p| ((*p - mid).dot(u), (*p - mid).dot(v), *p))
        .collect();
    flat.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let turn = |o: &(f64, f64, Vector), a: &(f64, f64, Vector), b: &(f64, f64, Vector)| {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    };
    let scale = flat
        .iter()
        .fold(0.0_f64, |m, p| m.max(p.0.abs()).max(p.1.abs()))
        .max(1e-300);
    let mut chain: Vec<(f64, f64, Vector)> = Vec::new();
    for pass in 0..2 {
        let start = chain.len();
        let order: Vec<_> = if pass == 0 {
            flat.clone()
        } else {
            flat.iter().rev().cloned().collect()
        };
        for p in order {
            while chain.len() >= start + 2
                && turn(&chain[chain.len() - 2], &chain[chain.len() - 1], &p) <= eps * scale
            {
                chain.pop();
            }
            chain.push(p);
        }
        chain.pop();
    }
    chain.into_iter().map(|p| p.2).collect()
}

/// A primitive collision shape in its component's local space.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Sphere {
        radius: f64,
    },
    /// Half extents along local X, Y, Z (`UBoxComponent::BoxExtent`).
    Box {
        half_extent: Vector,
    },
    /// Along local Z. `half_height` includes the hemispherical caps, as in Unreal.
    Capsule {
        radius: f64,
        half_height: f64,
    },
    /// A convex hull (a static mesh's `FKConvexElem`).
    Convex(Arc<Hull>),
    /// A static triangle mesh (a mesh's complex collision used as simple,
    /// `CTF_UseComplexAsSimple`). It blocks and overlaps but never simulates.
    Mesh(Arc<TriMesh>),
}

/// How a shape reacts to others. A pair interacts by the weaker of its two
/// responses, as with Unreal's collision channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CollisionResponse {
    Ignore,
    Overlap,
    Block,
}

impl CollisionResponse {
    pub fn name(self) -> &'static str {
        match self {
            CollisionResponse::Ignore => "Ignore",
            CollisionResponse::Overlap => "Overlap",
            CollisionResponse::Block => "Block",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "ignore" => Some(CollisionResponse::Ignore),
            "overlap" => Some(CollisionResponse::Overlap),
            "block" => Some(CollisionResponse::Block),
            _ => None,
        }
    }
}

/// A collision channel (`ECollisionChannel`): what a shape is, as an object
/// type, or what a trace looks along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    WorldStatic,
    WorldDynamic,
    Pawn,
    PhysicsBody,
    /// The trace channel Blueprint traces use by default.
    Visibility,
    Camera,
}

impl Channel {
    /// `pawn:ignore,visibility:block`: responses to channels.
    pub fn parse_responses(text: &str) -> Result<Vec<(Channel, CollisionResponse)>, String> {
        text.split(',')
            .filter(|p| !p.is_empty())
            .map(|pair| {
                let (c, r) = pair
                    .split_once(':')
                    .ok_or_else(|| format!("'{pair}' is not channel:response"))?;
                Ok((
                    Channel::parse(c).ok_or_else(|| {
                        format!("unknown channel '{c}' (WorldStatic, WorldDynamic, Pawn, PhysicsBody, Visibility, Camera)")
                    })?,
                    CollisionResponse::parse(r)
                        .ok_or_else(|| format!("unknown response '{r}' (Ignore, Overlap, Block)"))?,
                ))
            })
            .collect()
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().trim_start_matches("ecc_") {
            "worldstatic" => Self::WorldStatic,
            "worlddynamic" => Self::WorldDynamic,
            "pawn" => Self::Pawn,
            "physicsbody" => Self::PhysicsBody,
            "visibility" => Self::Visibility,
            "camera" => Self::Camera,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::WorldStatic => "WorldStatic",
            Self::WorldDynamic => "WorldDynamic",
            Self::Pawn => "Pawn",
            Self::PhysicsBody => "PhysicsBody",
            Self::Visibility => "Visibility",
            Self::Camera => "Camera",
        }
    }
}

/// How one shape responds to each channel: `response`, except where
/// `overrides` says otherwise; and what it is, as an object type.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Responses {
    pub response: CollisionResponse,
    pub overrides: Vec<(Channel, CollisionResponse)>,
    pub object: Channel,
}

impl Responses {
    pub fn to(&self, channel: Channel) -> CollisionResponse {
        self.overrides
            .iter()
            .find(|(c, _)| *c == channel)
            .map_or(self.response, |(_, r)| *r)
    }

    /// How two shapes interact: the weaker of each one's response to the
    /// other's object type, as with Unreal's collision channels.
    pub fn between(&self, other: &Responses) -> CollisionResponse {
        self.to(other.object).min(other.to(self.object))
    }
}

/// Who asks a collision query: a shape moving (its responses), or a trace
/// along a channel, which blocks on whatever responds Block to the channel.
#[derive(Clone, Debug)]
pub(crate) enum Querier {
    Mover(Responses),
    Trace(Channel),
}

impl Querier {
    /// How a shape with `target` responses meets this query.
    pub fn meets(&self, target: &Responses) -> CollisionResponse {
        match self {
            Querier::Mover(mover) => mover.between(target),
            Querier::Trace(channel) => target.to(*channel),
        }
    }
}

/// A shape placed in world space.
#[derive(Clone, Debug)]
pub(crate) enum Solid {
    /// Every point within `radius` of segment `a`-`b` (a sphere when `a == b`).
    Round { a: Vector, b: Vector, radius: f64 },
    Box {
        center: Vector,
        axes: [Vector; 3],
        half: [f64; 3],
    },
    /// A convex hull: its corners, face normals and edge directions in world space.
    Convex {
        center: Vector,
        points: Vec<Vector>,
        normals: Vec<Vector>,
        edges: Vec<Vector>,
    },
    /// A static triangle mesh in world space. Queries against it are made
    /// triangle by triangle (each a flat `Convex` of three corners) against
    /// the triangles near them (`Solid::mesh_parts`).
    Mesh(Arc<PlacedMesh>),
}

const EPS: f64 = 1e-12;

fn normalized_or(v: Vector, fallback: Vector) -> Vector {
    let size = v.size();
    if size > EPS {
        v / size
    } else {
        fallback
    }
}

/// The normal reported when a cast starts inside a shape: straight back along the cast.
fn back(d: Vector) -> Vector {
    normalized_or(-d, Vector::UP)
}

fn closest_on_segment(a: Vector, b: Vector, p: Vector) -> Vector {
    let ab = b - a;
    let len2 = ab.size_squared();
    if len2 < EPS {
        return a;
    }
    a + ab * ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
}

/// Squared distance between segments `p1`-`q1` and `p2`-`q2`.
fn segment_segment_dist2(p1: Vector, q1: Vector, p2: Vector, q2: Vector) -> f64 {
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.size_squared();
    let e = d2.size_squared();
    let f = d2.dot(r);
    let (s, t);
    if a < EPS && e < EPS {
        return r.size_squared();
    }
    if a < EPS {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e < EPS {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let s0 = if denom > EPS {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let t0 = (b * s0 + f) / e;
            if t0 < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t0 > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            } else {
                t = t0;
                s = s0;
            }
        }
    }
    ((p1 + d1 * s) - (p2 + d2 * t)).size_squared()
}

fn point_box_dist2(p: Vector, half: &[f64; 3]) -> f64 {
    let ex = (p.x.abs() - half[0]).max(0.0);
    let ey = (p.y.abs() - half[1]).max(0.0);
    let ez = (p.z.abs() - half[2]).max(0.0);
    ex * ex + ey * ey + ez * ez
}

/// Squared distance from a segment (in the box's local frame) to the box.
/// The distance is convex along the segment, so a ternary search converges.
fn segment_box_dist2(a: Vector, b: Vector, half: &[f64; 3]) -> f64 {
    let f = |t: f64| point_box_dist2(a + (b - a) * t, half);
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..80 {
        let m1 = lo + (hi - lo) / 3.0;
        let m2 = hi - (hi - lo) / 3.0;
        if f(m1) <= f(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    f((lo + hi) * 0.5)
}

fn to_local(center: Vector, axes: &[Vector; 3], p: Vector) -> Vector {
    let d = p - center;
    Vector::new(d.dot(axes[0]), d.dot(axes[1]), d.dot(axes[2]))
}

/// Separating-axis test for two oriented boxes.
fn boxes_overlap(
    (ca, aa, ha): (Vector, &[Vector; 3], &[f64; 3]),
    (cb, ab, hb): (Vector, &[Vector; 3], &[f64; 3]),
) -> bool {
    let mut r = [[0.0; 3]; 3];
    let mut abs_r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = aa[i].dot(ab[j]);
            abs_r[i][j] = r[i][j].abs() + 1e-9;
        }
    }
    let d = cb - ca;
    let t = [d.dot(aa[0]), d.dot(aa[1]), d.dot(aa[2])];
    for i in 0..3 {
        let rb = hb[0] * abs_r[i][0] + hb[1] * abs_r[i][1] + hb[2] * abs_r[i][2];
        if t[i].abs() > ha[i] + rb {
            return false;
        }
    }
    for j in 0..3 {
        let ra = ha[0] * abs_r[0][j] + ha[1] * abs_r[1][j] + ha[2] * abs_r[2][j];
        let proj = t[0] * r[0][j] + t[1] * r[1][j] + t[2] * r[2][j];
        if proj.abs() > ra + hb[j] {
            return false;
        }
    }
    for i in 0..3 {
        let (i1, i2) = ((i + 1) % 3, (i + 2) % 3);
        for j in 0..3 {
            let (j1, j2) = ((j + 1) % 3, (j + 2) % 3);
            let ra = ha[i1] * abs_r[i2][j] + ha[i2] * abs_r[i1][j];
            let rb = hb[j1] * abs_r[i][j2] + hb[j2] * abs_r[i][j1];
            if (t[i2] * r[i1][j] - t[i1] * r[i2][j]).abs() > ra + rb {
                return false;
            }
        }
    }
    true
}

type CastHit = Option<(f64, Vector)>;

fn nearer(a: CastHit, b: CastHit) -> CastHit {
    match (a, b) {
        (Some(x), Some(y)) => Some(if y.0 < x.0 { y } else { x }),
        (x, None) => x,
        (None, y) => y,
    }
}

/// Casts the segment `o + d*t`, `t` in 0..=1, against a sphere.
fn ray_sphere(o: Vector, d: Vector, center: Vector, radius: f64) -> CastHit {
    let m = o - center;
    let c = m.size_squared() - radius * radius;
    if c <= 0.0 {
        return Some((0.0, back(d)));
    }
    let a = d.size_squared();
    let b = m.dot(d);
    if a < EPS || b >= 0.0 {
        return None;
    }
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - disc.sqrt()) / a;
    (t <= 1.0).then(|| (t.max(0.0), normalized_or(m + d * t, back(d))))
}

fn ray_capsule(o: Vector, d: Vector, a: Vector, b: Vector, radius: f64) -> CastHit {
    if (o - closest_on_segment(a, b, o)).size_squared() <= radius * radius {
        return Some((0.0, back(d)));
    }
    let mut best = nearer(ray_sphere(o, d, a, radius), ray_sphere(o, d, b, radius));
    let axis = b - a;
    let len = axis.size();
    if len > 1e-9 {
        let n = axis / len;
        let m = o - a;
        let (md, dd) = (m.dot(n), d.dot(n));
        let mp = m - n * md;
        let dp = d - n * dd;
        let qa = dp.size_squared();
        if qa > EPS {
            let qb = mp.dot(dp);
            let qc = mp.size_squared() - radius * radius;
            let disc = qb * qb - qa * qc;
            if disc >= 0.0 {
                let t = (-qb - disc.sqrt()) / qa;
                let along = md + t * dd;
                if (0.0..=1.0).contains(&t) && (0.0..=len).contains(&along) {
                    best = nearer(best, Some((t, normalized_or(mp + dp * t, back(d)))));
                }
            }
        }
    }
    best
}

fn ray_box(o: Vector, d: Vector, center: Vector, axes: &[Vector; 3], half: &[f64; 3]) -> CastHit {
    let lo = to_local(center, axes, o);
    let ld = Vector::new(d.dot(axes[0]), d.dot(axes[1]), d.dot(axes[2]));
    let (lo, ld) = ([lo.x, lo.y, lo.z], [ld.x, ld.y, ld.z]);
    let mut enter = f64::NEG_INFINITY;
    let mut exit = f64::INFINITY;
    let mut normal = back(d);
    for i in 0..3 {
        if ld[i].abs() < EPS {
            if lo[i].abs() > half[i] {
                return None;
            }
            continue;
        }
        let t1 = (-half[i] - lo[i]) / ld[i];
        let t2 = (half[i] - lo[i]) / ld[i];
        let (near, far) = if t1 <= t2 { (t1, t2) } else { (t2, t1) };
        if near > enter {
            enter = near;
            normal = axes[i] * -ld[i].signum();
        }
        exit = exit.min(far);
    }
    if enter > exit || exit < 0.0 || enter > 1.0 {
        return None;
    }
    if enter <= 0.0 {
        return Some((0.0, back(d)));
    }
    Some((enter, normal))
}

impl Solid {
    pub(crate) fn new(shape: &Shape, t: &Transform) -> Solid {
        let (sx, sy, sz) = (t.scale.x.abs(), t.scale.y.abs(), t.scale.z.abs());
        let axis = |v: Vector| t.rotation.rotate_vector(v);
        match *shape {
            Shape::Mesh(ref mesh) => Solid::Mesh(mesh.placed(t)),
            Shape::Convex(ref hull) => {
                let s = t.scale;
                let points: Vec<Vector> = hull
                    .points
                    .iter()
                    .map(|p| t.translation + axis(Vector::new(p.x * s.x, p.y * s.y, p.z * s.z)))
                    .collect();
                let unit = |v: Vector| v / v.size().max(1e-300);
                let normals = hull
                    .normals
                    .iter()
                    .map(|n| unit(axis(Vector::new(n.x / s.x, n.y / s.y, n.z / s.z))))
                    .collect();
                let edges = hull
                    .edges
                    .iter()
                    .map(|e| unit(axis(Vector::new(e.x * s.x, e.y * s.y, e.z * s.z))))
                    .collect();
                let center = points.iter().fold(Vector::ZERO, |a, p| a + *p) / points.len() as f64;
                Solid::Convex {
                    center,
                    points,
                    normals,
                    edges,
                }
            }
            Shape::Sphere { radius } => Solid::Round {
                a: t.translation,
                b: t.translation,
                radius: radius * sx.min(sy).min(sz),
            },
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let radius = radius * sx.min(sy);
                let reach = axis(Vector::UP) * (half_height * sz - radius).max(0.0);
                Solid::Round {
                    a: t.translation - reach,
                    b: t.translation + reach,
                    radius,
                }
            }
            Shape::Box { half_extent } => Solid::Box {
                center: t.translation,
                axes: [axis(Vector::FORWARD), axis(Vector::RIGHT), axis(Vector::UP)],
                half: [half_extent.x * sx, half_extent.y * sy, half_extent.z * sz],
            },
        }
    }

    /// Whether a contact whose normal (pointing away from this solid) is `normal`
    /// is on an edge or corner of this solid: it has flat faces and `normal` is
    /// none of their outward normals. Never for a round solid.
    pub(crate) fn contact_on_edge(&self, normal: Vector) -> bool {
        const PARALLEL: f64 = 1.0 - 1e-6;
        match self {
            Solid::Round { .. } => false,
            Solid::Box { axes, .. } => axes.iter().all(|a| a.dot(normal).abs() <= PARALLEL),
            Solid::Convex { normals, .. } => normals.iter().all(|n| n.dot(normal) <= PARALLEL),
            // Whether a mesh's contact is on an edge depends on the triangle
            // hit, which a hit carries (`Hit::face`).
            Solid::Mesh(_) => false,
        }
    }

    pub(crate) fn overlaps(&self, other: &Solid) -> bool {
        match (self, other) {
            // Two triangle meshes never touch: neither moves or simulates.
            (Solid::Mesh(_), Solid::Mesh(_)) => false,
            (Solid::Mesh(_), solid) | (solid, Solid::Mesh(_)) => {
                let (mesh, bounds) = if matches!(self, Solid::Mesh(_)) {
                    (self, other.aabb())
                } else {
                    (other, self.aabb())
                };
                mesh.mesh_parts(&bounds)
                    .unwrap_or_default()
                    .iter()
                    .any(|(_, tri)| tri.overlaps(solid))
            }
            (Solid::Convex { .. }, _) | (_, Solid::Convex { .. }) => {
                core_distance(self, other).0 <= self.margin() + other.margin()
            }
            (
                Solid::Round {
                    a: a1,
                    b: b1,
                    radius: r1,
                },
                Solid::Round {
                    a: a2,
                    b: b2,
                    radius: r2,
                },
            ) => segment_segment_dist2(*a1, *b1, *a2, *b2) <= (r1 + r2) * (r1 + r2),
            (Solid::Round { a, b, radius }, Solid::Box { center, axes, half })
            | (Solid::Box { center, axes, half }, Solid::Round { a, b, radius }) => {
                let (la, lb) = (to_local(*center, axes, *a), to_local(*center, axes, *b));
                segment_box_dist2(la, lb, half) <= radius * radius
            }
            (
                Solid::Box {
                    center: c1,
                    axes: a1,
                    half: h1,
                },
                Solid::Box {
                    center: c2,
                    axes: a2,
                    half: h2,
                },
            ) => boxes_overlap((*c1, a1, h1), (*c2, a2, h2)),
        }
    }

    /// Sweeps a sphere of `radius` (0 for a line trace) from `o` along `d`.
    /// Returns the fraction of `d` travelled before touching, and the surface normal.
    pub(crate) fn sweep_sphere(&self, o: Vector, d: Vector, radius: f64) -> CastHit {
        match self {
            Solid::Mesh(_) => self
                .sweep_mesh(&Solid::Round { a: o, b: o, radius }, d)
                .map(|(t, n, _)| (t, n)),
            Solid::Convex { .. } => self.sweep_convex(&Solid::Round { a: o, b: o, radius }, d),
            Solid::Round { a, b, radius: r } => ray_capsule(o, d, *a, *b, r + radius),
            Solid::Box { center, axes, half } => {
                if radius <= 0.0 {
                    return ray_box(o, d, *center, axes, half);
                }
                // A box grown by a sphere is three slabs plus a capsule along each edge.
                let mut best = None;
                for k in 0..3 {
                    let mut grown = *half;
                    grown[k] += radius;
                    best = nearer(best, ray_box(o, d, *center, axes, &grown));
                    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                    for (si, sj) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                        let mid = *center + axes[i] * (si * half[i]) + axes[j] * (sj * half[j]);
                        let reach = axes[k] * half[k];
                        best = nearer(best, ray_capsule(o, d, mid - reach, mid + reach, radius));
                    }
                }
                best
            }
        }
    }
}

/// An axis-aligned bounding box, used to skip pairs that cannot touch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Aabb {
    pub(crate) min: Vector,
    pub(crate) max: Vector,
}

impl Aabb {
    pub(crate) fn overlaps(&self, o: &Aabb) -> bool {
        self.min.x <= o.max.x
            && o.min.x <= self.max.x
            && self.min.y <= o.max.y
            && o.min.y <= self.max.y
            && self.min.z <= o.max.z
            && o.min.z <= self.max.z
    }
    pub(crate) fn union(&self, o: &Aabb) -> Aabb {
        Aabb {
            min: Vector::new(
                self.min.x.min(o.min.x),
                self.min.y.min(o.min.y),
                self.min.z.min(o.min.z),
            ),
            max: Vector::new(
                self.max.x.max(o.max.x),
                self.max.y.max(o.max.y),
                self.max.z.max(o.max.z),
            ),
        }
    }
}

/// Sort-and-sweep broad phase: every pair `(i, j)`, `i < j`, whose boxes overlap.
pub(crate) fn overlapping_pairs(boxes: &[Aabb]) -> Vec<(usize, usize)> {
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&a, &b| boxes[a].min.x.total_cmp(&boxes[b].min.x));
    let mut pairs = Vec::new();
    for (n, &i) in order.iter().enumerate() {
        for &j in &order[n + 1..] {
            if boxes[j].min.x > boxes[i].max.x {
                break;
            }
            if boxes[i].overlaps(&boxes[j]) {
                pairs.push((i.min(j), i.max(j)));
            }
        }
    }
    pairs
}

/// Closest point to the origin on segment `a`-`b`, and the vertices that support it.
fn closest_on_edge(a: Vector, b: Vector) -> (Vector, Vec<Vector>) {
    let ab = b - a;
    let len2 = ab.size_squared();
    let t = if len2 < EPS { 0.0 } else { -a.dot(ab) / len2 };
    if t <= 0.0 {
        (a, vec![a])
    } else if t >= 1.0 {
        (b, vec![b])
    } else {
        (a + ab * t, vec![a, b])
    }
}

/// Closest point to the origin on triangle `abc`, and the vertices that support it.
fn closest_on_triangle(a: Vector, b: Vector, c: Vector) -> (Vector, Vec<Vector>) {
    let (ab, ac) = (b - a, c - a);
    let (d1, d2) = (-ab.dot(a), -ac.dot(a));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, vec![a]);
    }
    let (d3, d4) = (-ab.dot(b), -ac.dot(b));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, vec![b]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return closest_on_edge(a, b);
    }
    let (d5, d6) = (-ab.dot(c), -ac.dot(c));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, vec![c]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return closest_on_edge(a, c);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return closest_on_edge(b, c);
    }
    let sum = va + vb + vc;
    if sum.abs() < 1e-300 {
        // Degenerate (collinear) triangle: fall back to its longest edge.
        let edges = [
            closest_on_edge(a, b),
            closest_on_edge(a, c),
            closest_on_edge(b, c),
        ];
        return edges
            .into_iter()
            .min_by(|x, y| x.0.size_squared().total_cmp(&y.0.size_squared()))
            .unwrap_or((a, vec![a]));
    }
    (a + ab * (vb / sum) + ac * (vc / sum), vec![a, b, c])
}

/// Closest point to the origin on a simplex of 1 to 4 points, reducing the
/// simplex to the supporting feature. `None` means the origin is inside a tetrahedron.
fn closest_on_simplex(simplex: &mut Vec<Vector>) -> Option<Vector> {
    let (point, kept) = match simplex.as_slice() {
        [a] => (*a, vec![*a]),
        [a, b] => closest_on_edge(*a, *b),
        [a, b, c] => closest_on_triangle(*a, *b, *c),
        [a, b, c, d] => {
            let faces = [
                (*a, *b, *c, *d),
                (*a, *c, *d, *b),
                (*a, *d, *b, *c),
                (*b, *d, *c, *a),
            ];
            let mut best: Option<(Vector, Vec<Vector>)> = None;
            for (p, q, r, opposite) in faces {
                let normal = (q - p).cross(r - p);
                let side = (opposite - p).dot(normal);
                // The origin is beyond this face if it lies on the other side from the 4th vertex.
                let outside = side.abs() < EPS || (-p.dot(normal)) * side < 0.0;
                if outside {
                    let candidate = closest_on_triangle(p, q, r);
                    if best
                        .as_ref()
                        .is_none_or(|b| candidate.0.size_squared() < b.0.size_squared())
                    {
                        best = Some(candidate);
                    }
                }
            }
            best?
        }
        _ => return None,
    };
    *simplex = kept;
    Some(point)
}

/// GJK: distance between the cores (segment or box, without rounding radius) of
/// two solids, and the unit direction from `b`'s closest point to `a`'s.
/// Returns distance 0 and a zero direction when the cores intersect.
fn core_distance(a: &Solid, b: &Solid) -> (f64, Vector) {
    let support = |d: Vector| a.core_support(d) - b.core_support(-d);
    let mut simplex = vec![support(Vector::FORWARD)];
    let mut v = simplex[0];
    for _ in 0..64 {
        let vv = v.size_squared();
        if vv < 1e-18 {
            return (0.0, Vector::ZERO);
        }
        let w = support(-v);
        // `w` is the farthest the difference shape reaches toward the origin.
        if vv - v.dot(w) <= 1e-12 * vv + 1e-14 {
            break;
        }
        simplex.push(w);
        let Some(next) = closest_on_simplex(&mut simplex) else {
            return (0.0, Vector::ZERO);
        };
        if next.size_squared() >= vv {
            break;
        }
        v = next;
    }
    let dist = v.size();
    if dist < 1e-9 {
        (0.0, Vector::ZERO)
    } else {
        (dist, v / dist)
    }
}

impl Solid {
    fn margin(&self) -> f64 {
        match self {
            Solid::Round { radius, .. } => *radius,
            Solid::Box { .. } | Solid::Convex { .. } | Solid::Mesh(_) => 0.0,
        }
    }

    /// The farthest point of the core in direction `dir`.
    fn core_support(&self, dir: Vector) -> Vector {
        match self {
            Solid::Round { a, b, .. } => {
                if a.dot(dir) >= b.dot(dir) {
                    *a
                } else {
                    *b
                }
            }
            Solid::Box { center, axes, half } => {
                let mut p = *center;
                for i in 0..3 {
                    let sign = if axes[i].dot(dir) >= 0.0 { 1.0 } else { -1.0 };
                    p = p + axes[i] * (sign * half[i]);
                }
                p
            }
            Solid::Convex { points, .. } => points
                .iter()
                .copied()
                .max_by(|a, b| a.dot(dir).total_cmp(&b.dot(dir)))
                .unwrap_or(Vector::ZERO),
            Solid::Mesh(mesh) => mesh
                .tris
                .iter()
                .flatten()
                .copied()
                .max_by(|a, b| a.dot(dir).total_cmp(&b.dot(dir)))
                .unwrap_or(Vector::ZERO),
        }
    }

    /// How far `self` is inside `other`: the unit normal pointing out of
    /// `other` along which `self` must move, and the distance, or `None` if
    /// they do not overlap. Exact while the cores (segment or box) are apart;
    /// when they intersect, the shallowest of the separating-axis candidates
    /// (each box's axes, their cross products, a segment's cross products).
    pub(crate) fn penetration(&self, other: &Solid) -> Option<(Vector, f64)> {
        // Against a mesh, the deepest of its triangles'.
        match (self, other) {
            (Solid::Mesh(_), Solid::Mesh(_)) => return None,
            (Solid::Mesh(_), _) => return other.penetration(self).map(|(n, d)| (-n, d)),
            (_, Solid::Mesh(_)) => {
                return other
                    .mesh_parts(&self.aabb())?
                    .iter()
                    .filter_map(|(_, tri)| self.penetration(tri))
                    .fold(None, |best: Option<(Vector, f64)>, p| {
                        if best.is_none_or(|b| p.1 > b.1) {
                            Some(p)
                        } else {
                            best
                        }
                    });
            }
            _ => {}
        }
        let margins = self.margin() + other.margin();
        let (dist, dir) = core_distance(self, other);
        if dist > 0.0 {
            return (dist < margins).then_some((dir, margins - dist));
        }
        // Directions whose cross products may separate the two: a box's axes,
        // a hull's edges, a segment's direction.
        let axes_of = |s: &Solid| -> Vec<Vector> {
            match s {
                Solid::Box { axes, .. } => axes.to_vec(),
                Solid::Convex { edges, .. } => edges.clone(),
                Solid::Round { a, b, .. } => {
                    let d = *b - *a;
                    if d.size() > 1e-9 {
                        vec![d / d.size()]
                    } else {
                        Vec::new()
                    }
                }
                Solid::Mesh(_) => Vec::new(),
            }
        };
        let (mine, theirs) = (axes_of(self), axes_of(other));
        let mut candidates: Vec<Vector> = Vec::new();
        for solid in [self, other] {
            match solid {
                Solid::Box { axes, .. } => candidates.extend(axes.iter().copied()),
                Solid::Convex { normals, .. } => candidates.extend(normals.iter().copied()),
                Solid::Round { .. } | Solid::Mesh(_) => {}
            }
        }
        for a in &mine {
            for b in &theirs {
                let c = a.cross(*b);
                if c.size() > 1e-6 {
                    candidates.push(c / c.size());
                }
            }
        }
        if candidates.is_empty() {
            // Two spheres, or parallel segments, sharing a centre: push up.
            return Some((Vector::UP, margins));
        }
        let extent = |s: &Solid, d: Vector| s.core_support(d).dot(d) + s.margin();
        let center = |s: &Solid| match s {
            Solid::Round { a, b, .. } => (*a + *b) * 0.5,
            Solid::Box { center, .. } | Solid::Convex { center, .. } => *center,
            Solid::Mesh(mesh) => {
                let b = mesh.aabb();
                (b.min + b.max) * 0.5
            }
        };
        // A hull is not symmetric, so both senses of each axis are tried.
        let lopsided =
            matches!(self, Solid::Convex { .. }) || matches!(other, Solid::Convex { .. });
        let mut best: Option<(Vector, f64)> = None;
        for axis in candidates {
            // Point the axis from `other` toward `self`.
            let axis = if (center(self) - center(other)).dot(axis) < 0.0 {
                -axis
            } else {
                axis
            };
            let mut depth = extent(other, axis) + extent(self, -axis);
            let mut axis = axis;
            if lopsided {
                let flipped = extent(other, -axis) + extent(self, axis);
                if flipped < depth {
                    depth = flipped;
                    axis = -axis;
                }
            }
            if depth <= 0.0 {
                return None;
            }
            if best.is_none_or(|(_, d)| depth < d) {
                best = Some((axis, depth));
            }
        }
        best
    }

    pub(crate) fn translated(&self, by: Vector) -> Solid {
        match *self {
            Solid::Round { a, b, radius } => Solid::Round {
                a: a + by,
                b: b + by,
                radius,
            },
            Solid::Box { center, axes, half } => Solid::Box {
                center: center + by,
                axes,
                half,
            },
            Solid::Convex {
                center,
                ref points,
                ref normals,
                ref edges,
            } => Solid::Convex {
                center: center + by,
                points: points.iter().map(|p| *p + by).collect(),
                normals: normals.clone(),
                edges: edges.clone(),
            },
            Solid::Mesh(ref mesh) => Solid::Mesh(Arc::new(mesh.translated(by))),
        }
    }

    pub(crate) fn aabb(&self) -> Aabb {
        match self {
            Solid::Round { a, b, radius } => {
                let r = Vector::ONE * *radius;
                let low = Vector::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z));
                let high = Vector::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z));
                Aabb {
                    min: low - r,
                    max: high + r,
                }
            }
            Solid::Box { center, axes, half } => {
                let reach = |f: fn(&Vector) -> f64| {
                    f(&axes[0]).abs() * half[0]
                        + f(&axes[1]).abs() * half[1]
                        + f(&axes[2]).abs() * half[2]
                };
                let e = Vector::new(reach(|v| v.x), reach(|v| v.y), reach(|v| v.z));
                Aabb {
                    min: *center - e,
                    max: *center + e,
                }
            }
            Solid::Convex { points, center, .. } => points.iter().fold(
                Aabb {
                    min: *center,
                    max: *center,
                },
                |b, p| Aabb {
                    min: Vector::new(b.min.x.min(p.x), b.min.y.min(p.y), b.min.z.min(p.z)),
                    max: Vector::new(b.max.x.max(p.x), b.max.y.max(p.y), b.max.z.max(p.z)),
                },
            ),
            Solid::Mesh(mesh) => mesh.aabb(),
        }
    }

    /// Sweeps `mover` along `d` against this solid. Returns the fraction of `d`
    /// travelled before touching and the surface normal (pointing at the mover).
    pub(crate) fn sweep(&self, mover: &Solid, d: Vector) -> CastHit {
        match mover {
            // A triangle mesh is never swept (Unreal moves complex collision
            // without sweeping it).
            Solid::Mesh(_) => None,
            _ if matches!(self, Solid::Mesh(_)) => {
                self.sweep_mesh(mover, d).map(|(t, n, _)| (t, n))
            }
            // A sphere has an exact closed form.
            Solid::Round { a, b, radius } if a == b => self.sweep_sphere(*a, d, *radius),
            _ => self.sweep_convex(mover, d),
        }
    }

    /// Conservative advancement: step by the current gap divided by the closing
    /// speed along the separating direction, which can never overshoot contact.
    fn sweep_convex(&self, mover: &Solid, d: Vector) -> CastHit {
        const TOLERANCE: f64 = 1e-6;
        let margin = self.margin() + mover.margin();
        let mut t = 0.0;
        let mut normal = back(d);
        for step in 0..128 {
            let (dist, n) = core_distance(&mover.translated(d * t), self);
            let gap = dist - margin;
            if dist == 0.0 || gap <= TOLERANCE {
                let penetrating = step == 0 && (dist == 0.0 || gap < -TOLERANCE);
                return Some((
                    t,
                    if penetrating || dist == 0.0 {
                        normal
                    } else {
                        n
                    },
                ));
            }
            normal = n;
            let closing = -d.dot(n);
            if closing <= EPS {
                return None;
            }
            t += gap / closing;
            if t > 1.0 {
                return None;
            }
        }
        Some((t, normal))
    }
}

/// Where two overlapping solids touch: the normal out of the other solid
/// toward this one, and the contact points on this solid with how deep each
/// is (negative: that far short of touching).
#[derive(Clone, Debug)]
pub(crate) struct Manifold {
    pub normal: Vector,
    pub points: Vec<(Vector, f64)>,
    /// For a face on a face, the same points in the order a contact that
    /// goes on from the step before solves them (`settled_order`); empty
    /// when that is `points`' order.
    pub settled: Vec<(Vector, f64)>,
}

/// How much shallower than the deepest a face's corner may be and still be
/// a contact point: a box tilted on an edge touches with that edge only.
const MANIFOLD_GAP: f64 = 0.5;

/// cm: how far out of a hull's face plane its corners may lie and still be
/// corners of that face.
const FLAT_FACE: f64 = 0.05;

impl Solid {
    /// The contact points of `self` overlapping `other`, or within `reach` of
    /// it. A box or hull on a face (of a box or a hull) touches at the
    /// corners of its own face clipped to the other's; a capsule on a face at
    /// its deeper end, and at both ends while it lies nearly flat; a sphere,
    /// a capsule on a capsule or an edge crossing an edge at one point.
    pub(crate) fn manifold(&self, other: &Solid, reach: f64) -> Option<Manifold> {
        match (self, other) {
            (Solid::Mesh(_), _) => return None,
            (_, Solid::Mesh(_)) => return self.mesh_manifold(other, reach),
            _ => {}
        }
        let (n, depth) = match self {
            // A hull cannot be grown: within reach of touching, the gap
            // between them and its direction.
            Solid::Convex { .. } => match self.penetration(other) {
                Some(found) => found,
                None => {
                    let (gap, dir) = core_distance(self, other);
                    let gap = gap - other.margin();
                    if dir == Vector::ZERO || gap >= reach {
                        return None;
                    }
                    (dir, -gap)
                }
            },
            _ => {
                let (n, depth) = self.grown(reach).penetration(other)?;
                (n, depth - reach)
            }
        };
        let (n, depth) = self.prefer_face(other, n, depth);
        let single = |point: Vector| {
            Some(Manifold {
                normal: n,
                points: vec![(point, depth)],
                settled: Vec::new(),
            })
        };
        if let Solid::Round { a, b, radius } = *self {
            if a == b {
                return single(a - n * radius);
            }
        }
        if let Solid::Round { a, b, radius } = *other {
            if a == b {
                return single(a + n * (radius - depth));
            }
            if self.face_toward(-n).is_some() {
                // A box on a capsule (a character): the capsule's deepest
                // point, the middle of its axis where the axis lies flat
                // against the box. UE 5.8.4 (`push_drop.ues` `DropBox`): a
                // box dropped flat onto a standing character bounces
                // straight up and comes to rest on its head.
                let along = (b - a).dot(n);
                let end = if along.abs() <= 1e-6 * (b - a).size() {
                    (a + b) * 0.5
                } else if along > 0.0 {
                    b
                } else {
                    a
                };
                return single(end + n * (radius - depth));
            }
        }
        if let (Solid::Round { a, b, radius }, Some((face_n, face))) = (self, other.face_toward(n))
        {
            return Some(Manifold {
                normal: n,
                points: capsule_on_face(*a, *b, *radius, n, depth, face_n, &face),
                settled: Vec::new(),
            });
        }
        let (Some(mine), Some(theirs)) = (self.face_toward(-n), other.face_toward(n)) else {
            // A capsule: its deepest point.
            return single(self.core_support(-n) - n * self.margin());
        };
        let (mine_normal, mine_poly) = mine;
        let (theirs_normal, theirs_poly) = theirs;
        let mine_dot = -mine_normal.dot(n);
        let theirs_dot = theirs_normal.dot(n);
        const FACE: f64 = 1.0 - 1e-9;
        const NEAR_FACE: f64 = 1.0 - 1e-6;
        let mut points: Vec<(Vector, f64)> = Vec::new();
        // Face to face, the larger face is the reference and the smaller
        // one's corners the points, in that face's own order, whichever body
        // is which (UE 5.8.4, `rigid_fric_flat.ues` `F0`: a box landing flat
        // on a slab spawned before it turns as it does landing on the floor).
        let mine_larger = mine_dot >= FACE && area(&mine_poly) > area(&theirs_poly) * (1.0 + 1e-9);
        // An edge resting across a face, the edge's own faces turned off it
        // by a hair, touches the face along the edge's length: the face is
        // the reference (UE 5.8.4, `rigid_ledge.ues` `O35`: a box tipping
        // over a ledge, rolled 0.01 degrees, pivots on both ends of the
        // ledge's edge and falls straight off).
        let theirs_ref = theirs_dot >= FACE && theirs_dot + 1e-6 >= mine_dot && !mine_larger
            || mine_dot < NEAR_FACE && theirs_dot >= NEAR_FACE;
        if theirs_ref {
            // Their face is the reference: my face clipped to it.
            // Depth measured square to their face: a huge floor's far corner
            // is no reference along a normal tilted by a hair.
            let plane = plane_of(&theirs_poly, theirs_normal);
            for p in clip_to_face(&mine_poly, &theirs_poly, n) {
                points.push((p, (plane - p.dot(theirs_normal)) / theirs_dot));
            }
        } else if mine_dot >= NEAR_FACE {
            // My face is the reference: their face clipped to mine, each
            // point then on my face.
            let plane = plane_of(&mine_poly, mine_normal);
            for q in clip_to_face(&theirs_poly, &mine_poly, n) {
                let d = (q.dot(mine_normal) - plane) / -mine_dot;
                points.push((q - n * d, d));
            }
        } else {
            // Edge on edge: the closest points of my edge nearest to theirs;
            // two edges lying along each other touch at both ends of their
            // overlap.
            let ends = edge_contacts(&mine_poly, &theirs_poly);
            let p = ends[0];
            return Some(Manifold {
                normal: n,
                points: ends
                    .into_iter()
                    .map(|q| (q, depth - (q - p).dot(n)))
                    .collect(),
                settled: Vec::new(),
            });
        }
        // A hull's face nearest square to the normal can be one small facet
        // of many nearly flat ones (the engine's cone, whose base is split in
        // facets a few 1e-5 cm out of plane), away from its deepest corner:
        // that corner is a point too.
        let deepest = points.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        if matches!(self, Solid::Convex { .. }) {
            let support = self.core_support(-n);
            let overlap = (other.core_support(n) - support).dot(n) + other.margin();
            if overlap > deepest + MANIFOLD_GAP {
                points.push((support, overlap));
            }
        }
        // Only corners about as deep as the deepest touch.
        let deepest = points.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        points.retain(|p| p.1 > deepest - MANIFOLD_GAP);
        if points.is_empty() {
            return single(self.core_support(-n));
        }
        Some(Manifold {
            normal: n,
            settled: settled_order(&points),
            points: solve_order(points),
        })
    }

    /// A face's normal in place of an edge's cross product when the face
    /// is nearly as shallow: two boxes nearly face to face touch on faces.
    fn prefer_face(&self, other: &Solid, n: Vector, depth: f64) -> (Vector, f64) {
        let extent = |s: &Solid, d: Vector| s.core_support(d).dot(d) + s.margin();
        let mut best = (n, depth);
        let faces = [
            other.face_toward(n).map(|f| f.0),
            self.face_toward(-n).map(|f| -f.0),
        ];
        for u in faces.into_iter().flatten() {
            if u.dot(n) < 0.99 {
                continue;
            }
            let d = extent(other, u) + extent(self, -u);
            if d <= depth + 0.05 && (best.0 == n || d < best.1) {
                best = (u, d);
            }
        }
        best
    }

    /// The solid grown by `by` all round (a hull is left as it is).
    fn grown(&self, by: f64) -> Solid {
        match *self {
            Solid::Round { a, b, radius } => Solid::Round {
                a,
                b,
                radius: radius + by,
            },
            Solid::Box { center, axes, half } => Solid::Box {
                center,
                axes,
                half: [half[0] + by, half[1] + by, half[2] + by],
            },
            Solid::Convex { .. } | Solid::Mesh(_) => self.clone(),
        }
    }

    /// The face of a box or hull whose outward normal is nearest `dir`: that
    /// normal and the face's corners in order around it.
    fn face_toward(&self, dir: Vector) -> Option<(Vector, Vec<Vector>)> {
        match self {
            Solid::Round { .. } | Solid::Mesh(_) => None,
            Solid::Box { center, axes, half } => {
                let (i, sign) = (0..3)
                    .map(|i| (i, axes[i].dot(dir)))
                    .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                    .map(|(i, d)| (i, if d >= 0.0 { 1.0 } else { -1.0 }))?;
                let normal = axes[i] * sign;
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                let face = *center + normal * half[i];
                let (u, v) = (axes[j] * half[j], axes[k] * half[k]);
                // Counter-clockwise seen from outside, from the corner on
                // the low side of both other axes (the order UE 5.8.4 takes
                // a landing box's corners in: `rigid_land_air.ues`).
                let corners = if sign > 0.0 {
                    vec![face - u - v, face + u - v, face + u + v, face - u + v]
                } else {
                    vec![face - u - v, face - u + v, face + u + v, face + u - v]
                };
                Some((normal, corners))
            }
            Solid::Convex {
                points, normals, ..
            } => {
                let normal = *normals
                    .iter()
                    .max_by(|a, b| a.dot(dir).total_cmp(&b.dot(dir)))?;
                let top = points
                    .iter()
                    .map(|p| p.dot(normal))
                    .fold(f64::MIN, f64::max);
                // Facets this nearly level with it are one face: a mesh's
                // flat base is often split in facets a hair out of plane.
                let corners: Vec<Vector> = points
                    .iter()
                    .copied()
                    .filter(|p| p.dot(normal) > top - FLAT_FACE)
                    .collect();
                let mid = corners.iter().fold(Vector::ZERO, |a, p| a + *p) / corners.len() as f64;
                let u = normalized_or(corners[0] - mid, Vector::FORWARD);
                let v = normal.cross(u);
                let corners = if corners.len() < 3 {
                    corners
                } else {
                    outline(&corners, mid, u, v, 1e-9)
                };
                Some((normal, corners))
            }
        }
    }
}

/// A manifold's points in the order they are solved: the deepest (the
/// first of equals), the one farthest from it, the one spanning the largest
/// triangle with those two, then the rest as they come.
///
/// UE 5.8.4 (`rigid_land_air.ues` `B1`, `B4`): a box landing flat on its
/// face, frictionless, leaves spinning about 9 and 4 deg/s about its own x
/// and y axes per 300 cm/s of bounce, exactly what two passes over its
/// corners in this order give, each corner's bounce in turn tipping the box
/// under the others.
fn solve_order(mut points: Vec<(Vector, f64)>) -> Vec<(Vector, f64)> {
    const TIE: f64 = 1e-6;
    if points.len() < 3 {
        if points.len() == 2 && points[1].1 > points[0].1 + TIE {
            points.swap(0, 1);
        }
        return points;
    }
    let mut first = 0;
    for (i, p) in points.iter().enumerate() {
        if p.1 > points[first].1 + TIE {
            first = i;
        }
    }
    let (a, da) = points.remove(first);
    let pick = |points: &[(Vector, f64)], f: &dyn Fn(Vector) -> f64| {
        let mut best = 0;
        for (i, p) in points.iter().enumerate() {
            if f(p.0) > f(points[best].0) + TIE {
                best = i;
            }
        }
        best
    };
    let second = pick(&points, &|p| (p - a).size_squared());
    let (b, db) = points.remove(second);
    let third = pick(&points, &|p| (b - a).cross(p - a).size());
    let c = points.remove(third);
    let mut ordered = vec![(a, da), (b, db), c];
    ordered.extend(points);
    ordered
}

/// A face-on-face manifold's points, as clipping gave them (the incident
/// face's corners round it), in the order a contact that goes on from the
/// step before solves them: `solve_order`'s, as if every point were as deep,
/// so by place alone. A box's face on the floor is solved from its first
/// corner, then the opposite one, then the other two, every step, however
/// the solve leaves it tilted.
///
/// UE 5.8.4 (`rigid_box_slide.ues`): a box sliding on its face settles in a
/// few steps, and stays, tilted back and rolled by a few thousandths of a
/// degree and sunk a few thousandths of a centimetre, which one sweep over
/// its corners a position pass in this order gives to 0.0002 degrees and
/// 0.0001 cm (`R500F0`: pitch +0.0107, roll +0.0029, z 19.9978; `Slab`
/// +0.0027, +0.0004, 9.9976). Ordered by depth, the deepest corner changes
/// every step and the roll flips sign each step; ordered as last step, a box
/// rocked by a push takes its corners back in another order and tilts the
/// other way (`push_walk.ues` `BoxD_B`, whose tilt decides where the next
/// push meets it).
fn settled_order(points: &[(Vector, f64)]) -> Vec<(Vector, f64)> {
    solve_order(points.iter().map(|&(p, _)| (p, 0.0)).collect())
        .into_iter()
        .filter_map(|(q, _)| points.iter().find(|p| p.0 == q).copied())
        .collect()
}

/// Where a capsule (segment `a`-`b` grown by `radius`) touching a face
/// along `n` (out of the face) `depth` deep touches it: its deeper end, and
/// its other end too while that is nearly as deep, so a capsule lying on its
/// side rests on both ends and rolls about its axis rather than wobbling on
/// one. The part of the axis over the face is taken (clipped to its sides).
fn capsule_on_face(
    a: Vector,
    b: Vector,
    radius: f64,
    n: Vector,
    depth: f64,
    face_n: Vector,
    face: &[Vector],
) -> Vec<(Vector, f64)> {
    let deep = if a.dot(n) <= b.dot(n) { a } else { b };
    let single = vec![(deep - n * radius, depth)];
    if face_n.dot(n) < 1.0 - 1e-6 || face.len() < 3 || (b - a).size() < 1e-9 {
        return single;
    }
    // The axis clipped to the prism over the face.
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    let m = face.len();
    let winding = {
        let c = (face[1] - face[0]).cross(face[2 % m] - face[1]);
        if c.dot(n) >= 0.0 {
            1.0
        } else {
            -1.0
        }
    };
    for i in 0..m {
        let (p, q) = (face[i], face[(i + 1) % m]);
        let inward = n.cross(q - p) * winding;
        let (da, db) = ((a - p).dot(inward), (b - p).dot(inward));
        if da < 0.0 && db < 0.0 {
            return single;
        }
        if da < 0.0 {
            t0 = t0.max(da / (da - db));
        } else if db < 0.0 {
            t1 = t1.min(da / (da - db));
        }
    }
    if t0 >= t1 {
        return single;
    }
    let deepest = deep.dot(n);
    let points: Vec<(Vector, f64)> = [t0, t1]
        .into_iter()
        .map(|t| a + (b - a) * t)
        .map(|c| (c - n * radius, depth - (c.dot(n) - deepest)))
        .filter(|p| p.1 > depth - MANIFOLD_GAP)
        .collect();
    if points.len() == 2 && (points[0].0 - points[1].0).size() < 1e-6 {
        return single;
    }
    if points.is_empty() {
        return single;
    }
    solve_order(points)
}

/// Where a face lies along its normal: its outermost corner, so a hull's
/// face of facets a hair out of plane is taken as the facet it faces with.
fn plane_of(face: &[Vector], normal: Vector) -> f64 {
    face.iter().map(|p| p.dot(normal)).fold(f64::MIN, f64::max)
}

/// The area of a flat polygon.
fn area(poly: &[Vector]) -> f64 {
    let mut sum = Vector::ZERO;
    for i in 1..poly.len().saturating_sub(1) {
        sum = sum + (poly[i] - poly[0]).cross(poly[i + 1] - poly[0]);
    }
    0.5 * sum.size()
}

/// `poly` clipped to the prism over face `face` (corners counter-clockwise
/// about `n`) along `n`.
fn clip_to_face(poly: &[Vector], face: &[Vector], n: Vector) -> Vec<Vector> {
    let mut out: Vec<Vector> = poly.to_vec();
    let m = face.len();
    let winding = {
        let c = (face[1] - face[0]).cross(face[2 % m] - face[1]);
        if c.dot(n) >= 0.0 {
            1.0
        } else {
            -1.0
        }
    };
    for i in 0..m {
        if out.is_empty() {
            break;
        }
        let (a, b) = (face[i], face[(i + 1) % m]);
        // Inward normal of this side.
        let inward = n.cross(b - a) * winding;
        let inside = |p: Vector| (p - a).dot(inward);
        let input = std::mem::take(&mut out);
        let k = input.len();
        // A corner on a side counts as inside.
        const ON: f64 = 1e-6;
        for j in 0..k {
            let (p, q) = (input[j], input[(j + 1) % k]);
            let (dp, dq) = (inside(p), inside(q));
            if dp >= -ON {
                out.push(p);
            }
            if k > 1 && ((dp >= -ON && dq < -ON) || (dp < -ON && dq >= -ON)) {
                let t = (dp / (dp - dq)).clamp(0.0, 1.0);
                out.push(p + (q - p) * t);
            }
        }
        out.dedup_by(|x, y| (*x - *y).size() < 1e-9);
    }
    out
}

/// How nearly parallel (the sine of the angle between them) two edges must
/// lie to touch along their overlap rather than at one point.
const PARALLEL_EDGES: f64 = 1e-3;

/// Where my face's boundary touches theirs: the point of my edge closest to
/// theirs, or, where the two closest edges lie along each other, the two
/// ends of their overlap on my edge (the closest first).
///
/// UE 5.8.4 (`rigid_ledge.ues` `O35`): a box tipping over a ledge's edge,
/// its own bottom edge along the ledge's, pivots on both ends of that edge
/// and falls straight off, never turning in yaw.
fn edge_contacts(a: &[Vector], b: &[Vector]) -> Vec<Vector> {
    let mut best = (0, 0, a[0], f64::MAX);
    for i in 0..a.len() {
        let (a0, a1) = (a[i], a[(i + 1) % a.len()]);
        for j in 0..b.len() {
            let (b0, b1) = (b[j], b[(j + 1) % b.len()]);
            let (p, q) = segment_closest(a0, a1, b0, b1);
            let d = (p - q).size();
            if d < best.3 {
                best = (i, j, p, d);
            }
        }
    }
    let (i, j, p, _) = best;
    let (a0, a1) = (a[i], a[(i + 1) % a.len()]);
    let (b0, b1) = (b[j], b[(j + 1) % b.len()]);
    let (da, db) = (a1 - a0, b1 - b0);
    let (la, lb) = (da.size(), db.size());
    if la < 1e-9 || lb < 1e-9 || da.cross(db).size() > PARALLEL_EDGES * la * lb {
        return vec![p];
    }
    // The overlap along my edge: their ends projected onto it.
    let u = da * (1.0 / la);
    let (s0, s1) = ((b0 - a0).dot(u), (b1 - a0).dot(u));
    let lo = s0.min(s1).max(0.0);
    let hi = s0.max(s1).min(la);
    if hi - lo < 1e-6 {
        return vec![p];
    }
    let (e0, e1) = (a0 + u * lo, a0 + u * hi);
    if (e1 - p).size() < (e0 - p).size() {
        vec![e1, e0]
    } else {
        vec![e0, e1]
    }
}

fn segment_closest(p1: Vector, q1: Vector, p2: Vector, q2: Vector) -> (Vector, Vector) {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (s, t);
    if a <= EPS && e <= EPS {
        return (p1, p2);
    }
    if a <= EPS {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e <= EPS {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s0 = if denom > EPS {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t0 = (b * s0 + f) / e;
            if t0 < 0.0 {
                t0 = 0.0;
                s0 = (-c / a).clamp(0.0, 1.0);
            } else if t0 > 1.0 {
                t0 = 1.0;
                s0 = ((b - c) / a).clamp(0.0, 1.0);
            }
            s = s0;
            t = t0;
        }
    }
    (p1 + d1 * s, p2 + d2 * t)
}

/// How much later (as a fraction of a cast) a mesh triangle's face may be
/// touched than another triangle's edge and still count as the contact: a
/// cast that meets a shared edge and a face at once meets the face.
const MESH_TIE: f64 = 1e-9;

/// cm: contact points of a mesh's triangles nearer each other than this are one point.
const MESH_POINT_MERGE: f64 = 1e-3;

impl Solid {
    /// A triangle as a flat hull: its corners, its face normal both ways and
    /// its three edges. Queries against a hull hold for it unchanged.
    pub(crate) fn triangle(t: &[Vector; 3], normal: Vector) -> Solid {
        let unit = |v: Vector| normalized_or(v, Vector::FORWARD);
        Solid::Convex {
            center: (t[0] + t[1] + t[2]) / 3.0,
            points: t.to_vec(),
            normals: vec![normal, -normal],
            edges: vec![unit(t[1] - t[0]), unit(t[2] - t[1]), unit(t[0] - t[2])],
        }
    }

    /// For a mesh, its triangles whose bounds overlap `bounds`, with their
    /// indices; `None` for any other solid.
    pub(crate) fn mesh_parts(&self, bounds: &Aabb) -> Option<Vec<(usize, Solid)>> {
        let Solid::Mesh(mesh) = self else {
            return None;
        };
        Some(
            mesh.overlapping(bounds)
                .into_iter()
                .map(|i| (i, Solid::triangle(&mesh.tris[i], mesh.normals[i])))
                .collect(),
        )
    }

    /// For a mesh, the triangles `mover` may touch moving by `d`, with their
    /// indices; `None` for any other solid.
    pub(crate) fn mesh_parts_along(&self, mover: &Solid, d: Vector) -> Option<Vec<(usize, Solid)>> {
        let Solid::Mesh(mesh) = self else {
            return None;
        };
        Some(
            mesh.along(&mover.aabb(), d)
                .into_iter()
                .map(|i| (i, Solid::triangle(&mesh.tris[i], mesh.normals[i])))
                .collect(),
        )
    }

    /// A mesh triangle's unit face normal, `(c - a) x (b - a)`, if this is a mesh.
    pub(crate) fn mesh_face_normal(&self, index: usize) -> Option<Vector> {
        match self {
            Solid::Mesh(mesh) => mesh.normals.get(index).copied(),
            _ => None,
        }
    }

    /// Sweeps `mover` along `d` against a mesh: the first triangle it touches,
    /// with the fraction travelled, the normal and the triangle's index. Of
    /// triangles touched together (within `MESH_TIE`), one touched on its face
    /// is taken over one touched on an edge or corner.
    pub(crate) fn sweep_mesh(&self, mover: &Solid, d: Vector) -> Option<(f64, Vector, usize)> {
        let mut best: Option<(f64, Vector, usize, MeshContact)> = None;
        for (i, tri) in self.mesh_parts_along(mover, d)? {
            let Some((t, n)) = tri.sweep(mover, d) else {
                continue;
            };
            let contact = MeshContact::of(&tri, n, self.mesh_face_normal(i).unwrap_or(n));
            if mesh_hit_better(t, contact, best.map(|b| (b.0, b.3))) {
                best = Some((t, n, i, contact));
            }
        }
        best.map(|(t, n, i, _)| (t, n, i))
    }

    /// The contacts of `self` with a mesh within `reach`, on the front of its
    /// triangles: the deepest triangle's, with the points of every other triangle touched along
    /// nearly the same normal (a box resting across two triangles of a
    /// flat floor rests on all its corners), the points merged and only
    /// the corners of their outline kept.
    fn mesh_manifold(&self, mesh: &Solid, reach: f64) -> Option<Manifold> {
        let b = self.aabb();
        let bounds = Aabb {
            min: b.min - Vector::ONE * reach,
            max: b.max + Vector::ONE * reach,
        };
        // Bodies touch a triangle only from its front: a body on its back
        // falls through it (UE 5.8.4, `mesh_back_bounce.ues` `K*`).
        let found: Vec<Manifold> = mesh
            .mesh_parts(&bounds)?
            .iter()
            .filter_map(|(i, tri)| {
                let face = mesh.mesh_face_normal(*i)?;
                self.manifold(tri, reach)
                    .filter(|m| m.normal.dot(face) > 0.0)
            })
            .collect();
        let deepest = |m: &Manifold| m.points.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        let first = found
            .iter()
            .max_by(|a, b| deepest(a).total_cmp(&deepest(b)))?
            .clone();
        if found.len() == 1 {
            let settled = first
                .settled
                .iter()
                .map(|&(p, _)| (p, 0.0))
                .collect::<Vec<_>>();
            let settled = around_order(settled, first.normal)
                .into_iter()
                .filter_map(|(q, _)| first.settled.iter().find(|p| p.0 == q).copied())
                .collect();
            return Some(Manifold {
                normal: first.normal,
                points: around_order(first.points, first.normal),
                settled,
            });
        }
        let n = first.normal;
        let mut points: Vec<(Vector, f64)> = Vec::new();
        for m in found.iter().filter(|m| m.normal.dot(n) > 1.0 - 1e-6) {
            for &(p, depth) in &m.points {
                match points
                    .iter_mut()
                    .find(|q| (q.0 - p).size() < MESH_POINT_MERGE)
                {
                    Some(q) => q.1 = q.1.max(depth),
                    None => points.push((p, depth)),
                }
            }
        }
        if points.len() > 3 {
            let mid = points.iter().fold(Vector::ZERO, |a, p| a + p.0) / points.len() as f64;
            let u = normalized_or(points[0].0 - mid, Vector::FORWARD);
            let u = normalized_or(u - n * u.dot(n), Vector::FORWARD);
            let v = n.cross(u);
            let corners: Vec<Vector> = points.iter().map(|p| p.0).collect();
            let kept = outline(&corners, mid, u, v, 1e-9);
            points.retain(|p| kept.contains(&p.0));
        }
        Some(Manifold {
            normal: n,
            points: around_order(points, n),
            settled: Vec::new(),
        })
    }
}

/// A mesh contact's points in the order UE 5.8.4 solves them: the deepest
/// first, as `solve_order` picks it, then the rest round the outline,
/// clockwise seen from the side the normal points to. On a box the corner
/// opposite the first comes second (`solve_order`); on a triangle a cube
/// landing flat tilts as this order gives, to 0.001 degrees the frame after
/// (`mesh_rest_push.ues` `L1`, turned 30 degrees: pitch 0.12, roll -0.181;
/// `L6`: 0.031, -0.091; on a box `box_land_yaw.ues` `B30` 0.17, -0.575).
fn around_order(points: Vec<(Vector, f64)>, n: Vector) -> Vec<(Vector, f64)> {
    if points.len() < 3 {
        return solve_order(points);
    }
    let first = solve_order(points.clone())[0].0;
    let mid = points.iter().fold(Vector::ZERO, |a, p| a + p.0) / points.len() as f64;
    let u = normalized_or(first - mid, Vector::FORWARD);
    let u = normalized_or(u - n * u.dot(n), Vector::FORWARD);
    let v = n.cross(u);
    // Clockwise from the first: the angle about the normal falls.
    let turn = |p: Vector| {
        let d = p - mid;
        let a = -d.dot(v).atan2(d.dot(u));
        if a < 0.0 {
            a + std::f64::consts::TAU
        } else {
            a
        }
    };
    let mut ordered = points;
    ordered.sort_by(|a, b| {
        let first_a = a.0 == first;
        let first_b = b.0 == first;
        first_b.cmp(&first_a).then(turn(a.0).total_cmp(&turn(b.0)))
    });
    ordered
}

/// How a cast met a mesh triangle: on its face or on an edge or corner, and
/// how nearly its face normal (as wound) points along the hit's normal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshContact {
    pub(crate) on_edge: bool,
    pub(crate) alignment: f64,
}

impl MeshContact {
    pub(crate) fn of(tri: &Solid, normal: Vector, face_normal: Vector) -> MeshContact {
        MeshContact {
            on_edge: tri.contact_on_edge(normal),
            alignment: face_normal.dot(normal),
        }
    }
}

/// Whether a mesh triangle's hit at `time` is a better contact than `best`
/// (its time and contact). The first wins; of those met together (within
/// `MESH_TIE`), one met on its face over one met on an edge, and of two met
/// on an edge, the one whose face normal points most nearly along the hit's
/// normal. UE 5.8.4 reports so: a capsule against a stair's top edge has the
/// tread's face normal as its `ImpactNormal`, not the riser's
/// (`conformance/unreal/probes/mesh_back_walk.ues` `S1`, fitted from that one case).
pub(crate) fn mesh_hit_better(
    time: f64,
    contact: MeshContact,
    best: Option<(f64, MeshContact)>,
) -> bool {
    match best {
        None => true,
        Some((t, b)) => {
            time < t - MESH_TIE
                || (time <= t + MESH_TIE
                    && ((b.on_edge && !contact.on_edge)
                        || (b.on_edge == contact.on_edge
                            && contact.alignment > b.alignment + 1e-9)))
        }
    }
}

#[cfg(test)]
mod convex_tests {
    use super::*;
    use unrealrs_core::Rotator;

    /// A small deterministic generator, so the randomized checks need no crate.
    struct Rng(u64);
    impl Rng {
        fn unit(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
        }
        fn range(&mut self, low: f64, high: f64) -> f64 {
            low + (high - low) * self.unit()
        }
        fn vector(&mut self, reach: f64) -> Vector {
            Vector::new(
                self.range(-reach, reach),
                self.range(-reach, reach),
                self.range(-reach, reach),
            )
        }
        fn solid(&mut self, spread: f64) -> Solid {
            let rot = Rotator::new(
                self.range(-90.0, 90.0),
                self.range(-180.0, 180.0),
                self.range(-180.0, 180.0),
            );
            let t = Transform::new(rot, self.vector(spread), Vector::ONE);
            let shape = match (self.unit() * 3.0) as u32 {
                0 => Shape::Sphere {
                    radius: self.range(2.0, 20.0),
                },
                1 => Shape::Box {
                    half_extent: Vector::new(
                        self.range(2.0, 25.0),
                        self.range(2.0, 25.0),
                        self.range(2.0, 25.0),
                    ),
                },
                _ => {
                    let radius = self.range(2.0, 12.0);
                    Shape::Capsule {
                        radius,
                        half_height: radius + self.range(0.0, 30.0),
                    }
                }
            };
            Solid::new(&shape, &t)
        }
    }

    fn gap(a: &Solid, b: &Solid) -> f64 {
        core_distance(a, b).0 - a.margin() - b.margin()
    }

    #[test]
    fn gjk_distance_matches_closed_forms() {
        let ball = |x: f64, r: f64| Solid::Round {
            a: Vector::new(x, 0.0, 0.0),
            b: Vector::new(x, 0.0, 0.0),
            radius: r,
        };
        assert!((gap(&ball(0.0, 5.0), &ball(30.0, 10.0)) - 15.0).abs() < 1e-9);
        let cube = |x: f64, y: f64, z: f64, yaw: f64| {
            let shape = Shape::Box {
                half_extent: Vector::new(10.0, 10.0, 10.0),
            };
            Solid::new(
                &shape,
                &Transform::new(
                    Rotator::new(0.0, yaw, 0.0),
                    Vector::new(x, y, z),
                    Vector::ONE,
                ),
            )
        };
        // Face to face, edge to face (a cube yawed 45 degrees reaches 14.142), and corner to corner.
        assert!((gap(&cube(0.0, 0.0, 0.0, 0.0), &cube(50.0, 3.0, -4.0, 0.0)) - 30.0).abs() < 1e-9);
        let edge = 40.0 - 10.0 - 200.0_f64.sqrt();
        assert!((gap(&cube(0.0, 0.0, 0.0, 0.0), &cube(40.0, 0.0, 0.0, 45.0)) - edge).abs() < 1e-9);
        let corner = 3.0_f64.sqrt() * 10.0;
        assert!(
            (gap(&cube(0.0, 0.0, 0.0, 0.0), &cube(30.0, 30.0, 30.0, 0.0)) - corner).abs() < 1e-9
        );
        assert_eq!(
            core_distance(&cube(0.0, 0.0, 0.0, 0.0), &cube(5.0, 5.0, 5.0, 30.0)).0,
            0.0
        );
    }

    #[test]
    fn gjk_agrees_with_the_exact_overlap_tests_on_random_pairs() {
        let mut rng = Rng(7);
        let (mut touching, mut apart) = (0, 0);
        for _ in 0..4000 {
            let (a, b) = (rng.solid(22.0), rng.solid(22.0));
            let g = gap(&a, &b);
            if g.abs() < 1e-3 {
                continue; // too close to the boundary to compare two methods
            }
            assert_eq!(a.overlaps(&b), g < 0.0, "gap {g} for {a:?} vs {b:?}");
            if g < 0.0 {
                touching += 1;
            } else {
                apart += 1;
            }
        }
        assert!(
            touching > 500 && apart > 500,
            "{touching} touching, {apart} apart"
        );
    }

    #[test]
    fn convex_sweep_stops_exactly_at_first_contact() {
        let mut rng = Rng(11);
        let mut hits = 0;
        for _ in 0..3000 {
            let (from, target) = (rng.vector(120.0), rng.solid(30.0));
            let mover = rng.solid(0.0).translated(from);
            if mover.overlaps(&target) {
                continue;
            }
            // Aim roughly at the target so that a good share of sweeps connect.
            let d = from * -rng.range(0.6, 1.6) + rng.vector(40.0);
            match target.sweep_convex(&mover, d) {
                Some((t, normal)) => {
                    hits += 1;
                    assert!((0.0..=1.0).contains(&t));
                    // At the reported time the shapes just touch; a little earlier they are apart.
                    assert!(
                        gap(&mover.translated(d * t), &target).abs() < 1e-4,
                        "not in contact at t={t}"
                    );
                    for earlier in [0.0, 0.25, 0.5, 0.75, 0.999] {
                        let at = mover.translated(d * (t * earlier));
                        assert!(!at.overlaps(&target) || gap(&at, &target).abs() < 1e-3);
                    }
                    assert!((normal.size() - 1.0).abs() < 1e-6);
                    assert!(d.dot(normal) < 1e-6, "normal must oppose the motion");
                }
                None => {
                    for step in 0..=50 {
                        let at = mover.translated(d * (step as f64 / 50.0));
                        assert!(
                            !at.overlaps(&target) || gap(&at, &target).abs() < 1e-3,
                            "missed a hit"
                        );
                    }
                }
            }
        }
        assert!(hits > 500, "only {hits} hits");
    }

    #[test]
    fn convex_sweep_matches_the_exact_sphere_sweep() {
        let mut rng = Rng(23);
        let mut compared = 0;
        for _ in 0..3000 {
            let target = rng.solid(30.0);
            let (start, radius) = (rng.vector(120.0), rng.range(1.0, 15.0));
            let d = start * -rng.range(0.6, 1.6) + rng.vector(40.0);
            let ball = Solid::Round {
                a: start,
                b: start,
                radius,
            };
            if ball.overlaps(&target) {
                continue;
            }
            let (exact, general) = (
                target.sweep_sphere(start, d, radius),
                target.sweep_convex(&ball, d),
            );
            match (exact, general) {
                (Some((t1, n1)), Some((t2, n2))) => {
                    compared += 1;
                    assert!((t1 - t2).abs() < 1e-5, "{t1} vs {t2}");
                    assert!(n1.equals(n2, 1e-3), "{n1:?} vs {n2:?}");
                }
                (None, None) => {}
                // A grazing pass may be a hit for one method and a miss for the other.
                (Some((t, _)), None) | (None, Some((t, _))) => {
                    assert!(
                        gap(&ball.translated(d * t), &target).abs() < 1e-3,
                        "disagree on a clear hit"
                    );
                }
            }
        }
        assert!(compared > 500, "only {compared} compared");
    }

    #[test]
    fn broad_phase_finds_exactly_the_overlapping_boxes() {
        let mut rng = Rng(3);
        let boxes: Vec<Aabb> = (0..300).map(|_| rng.solid(300.0).aabb()).collect();
        let mut fast = overlapping_pairs(&boxes);
        fast.sort();
        let mut slow = Vec::new();
        for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                if boxes[i].overlaps(&boxes[j]) {
                    slow.push((i, j));
                }
            }
        }
        assert!(slow.len() > 20);
        assert_eq!(fast, slow);
    }

    #[test]
    fn bounding_boxes_contain_their_solids() {
        let mut rng = Rng(5);
        for _ in 0..500 {
            let solid = rng.solid(50.0);
            let bounds = solid.aabb();
            for _ in 0..20 {
                let dir = rng.vector(1.0);
                let reach =
                    solid.core_support(dir) + normalized_or(dir, Vector::UP) * solid.margin();
                let inside = |v: f64, lo: f64, hi: f64| v >= lo - 1e-9 && v <= hi + 1e-9;
                assert!(
                    inside(reach.x, bounds.min.x, bounds.max.x)
                        && inside(reach.y, bounds.min.y, bounds.max.y)
                        && inside(reach.z, bounds.min.z, bounds.max.z)
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unrealrs_core::Rotator;

    fn at(shape: Shape, loc: Vector, rot: Rotator) -> Solid {
        Solid::new(&shape, &Transform::new(rot, loc, Vector::ONE))
    }
    fn sphere(r: f64, x: f64, y: f64, z: f64) -> Solid {
        at(
            Shape::Sphere { radius: r },
            Vector::new(x, y, z),
            Rotator::ZERO,
        )
    }
    fn cube(h: f64, x: f64, y: f64, z: f64, yaw: f64) -> Solid {
        let shape = Shape::Box {
            half_extent: Vector::new(h, h, h),
        };
        at(shape, Vector::new(x, y, z), Rotator::new(0.0, yaw, 0.0))
    }
    fn capsule(x: f64, y: f64, z: f64, rot: Rotator) -> Solid {
        at(
            Shape::Capsule {
                radius: 10.0,
                half_height: 50.0,
            },
            Vector::new(x, y, z),
            rot,
        )
    }

    #[test]
    fn sphere_against_each_shape() {
        assert!(sphere(10.0, 0.0, 0.0, 0.0).overlaps(&sphere(10.0, 19.9, 0.0, 0.0)));
        assert!(!sphere(10.0, 0.0, 0.0, 0.0).overlaps(&sphere(10.0, 20.1, 0.0, 0.0)));
        // Box corner at (10,10,10): a sphere along the diagonal touches at distance r.
        let k = 10.0 + 5.0 / 3.0_f64.sqrt();
        assert!(sphere(5.0, k - 0.01, k - 0.01, k - 0.01).overlaps(&cube(10.0, 0.0, 0.0, 0.0, 0.0)));
        assert!(
            !sphere(5.0, k + 0.01, k + 0.01, k + 0.01).overlaps(&cube(10.0, 0.0, 0.0, 0.0, 0.0))
        );
        // Upright capsule spans z in -50..50, so a radius-5 sphere above it touches at z = 55.
        assert!(sphere(5.0, 0.0, 0.0, 54.9).overlaps(&capsule(0.0, 0.0, 0.0, Rotator::ZERO)));
        assert!(!sphere(5.0, 0.0, 0.0, 55.1).overlaps(&capsule(0.0, 0.0, 0.0, Rotator::ZERO)));
        assert!(sphere(5.0, 14.9, 0.0, 20.0).overlaps(&capsule(0.0, 0.0, 0.0, Rotator::ZERO)));
        assert!(!sphere(5.0, 15.1, 0.0, 20.0).overlaps(&capsule(0.0, 0.0, 0.0, Rotator::ZERO)));
    }

    #[test]
    fn rotated_boxes_use_separating_axes() {
        // A cube yawed 45 degrees reaches 10*sqrt(2) = 14.14 along X.
        let fixed = cube(10.0, 0.0, 0.0, 0.0, 0.0);
        assert!(fixed.overlaps(&cube(10.0, 24.0, 0.0, 0.0, 45.0)));
        assert!(!fixed.overlaps(&cube(10.0, 24.3, 0.0, 0.0, 45.0)));
        assert!(!fixed.overlaps(&cube(10.0, 20.1, 0.0, 0.0, 0.0)));
        // Crossed bars stacked 2.5 apart are each 1 thick, so they do not touch.
        let a = at(
            Shape::Box {
                half_extent: Vector::new(10.0, 1.0, 1.0),
            },
            Vector::ZERO,
            Rotator::ZERO,
        );
        let b = at(
            Shape::Box {
                half_extent: Vector::new(10.0, 1.0, 1.0),
            },
            Vector::new(0.0, 0.0, 2.5),
            Rotator::new(0.0, 90.0, 0.0),
        );
        assert!(!a.overlaps(&b));
    }

    #[test]
    fn capsule_against_box_and_capsule() {
        let lying = Rotator::new(90.0, 0.0, 0.0); // axis along X, spans x in -50..50
        assert!(capsule(0.0, 0.0, 19.9, lying).overlaps(&cube(10.0, 0.0, 0.0, 0.0, 0.0)));
        assert!(!capsule(0.0, 0.0, 20.1, lying).overlaps(&cube(10.0, 0.0, 0.0, 0.0, 0.0)));
        assert!(capsule(59.9, 0.0, 0.0, lying).overlaps(&cube(10.0, 0.0, 0.0, 0.0, 0.0)));
        assert!(!capsule(60.1, 0.0, 0.0, lying).overlaps(&cube(10.0, 0.0, 0.0, 0.0, 0.0)));
        // Crossed capsules pass 20 apart at their closest.
        let upright = capsule(0.0, 0.0, 0.0, Rotator::ZERO);
        assert!(upright.overlaps(&capsule(0.0, 19.9, 0.0, lying)));
        assert!(!upright.overlaps(&capsule(0.0, 20.1, 0.0, lying)));
    }

    fn cast(solid: &Solid, from: Vector, to: Vector, radius: f64) -> CastHit {
        solid.sweep_sphere(from, to - from, radius)
    }
    fn assert_hit(hit: CastHit, time: f64, normal: Vector) {
        let (t, n) = hit.expect("expected a hit");
        assert!((t - time).abs() < 1e-9, "time {t} != {time}");
        assert!(n.equals(normal, 1e-9), "normal {n:?} != {normal:?}");
    }

    #[test]
    fn line_traces_report_time_and_normal() {
        let from = Vector::new(-100.0, 0.0, 0.0);
        let to = Vector::new(100.0, 0.0, 0.0);
        let west = Vector::new(-1.0, 0.0, 0.0);
        assert_hit(
            cast(&sphere(10.0, 0.0, 0.0, 0.0), from, to, 0.0),
            0.45,
            west,
        );
        assert_hit(
            cast(&cube(10.0, 0.0, 0.0, 0.0, 0.0), from, to, 0.0),
            0.45,
            west,
        );
        assert_hit(
            cast(&capsule(0.0, 0.0, 0.0, Rotator::ZERO), from, to, 0.0),
            0.45,
            west,
        );
        // Misses: past the side, short of the target, and pointing away.
        assert!(cast(&sphere(10.0, 0.0, 10.1, 0.0), from, to, 0.0).is_none());
        assert!(cast(&cube(10.0, 150.0, 0.0, 0.0, 0.0), from, to, 0.0).is_none());
        assert!(cast(&sphere(10.0, 0.0, 0.0, 0.0), from, from * 2.0, 0.0).is_none());
        // Starting inside reports time 0 with the normal facing back along the cast.
        assert_hit(
            cast(&cube(10.0, 0.0, 0.0, 0.0, 0.0), Vector::ZERO, to, 0.0),
            0.0,
            west,
        );
        // From above onto a capsule's cap.
        let down = cast(
            &capsule(0.0, 0.0, 0.0, Rotator::ZERO),
            Vector::new(0.0, 0.0, 150.0),
            Vector::new(0.0, 0.0, -50.0),
            0.0,
        );
        assert_hit(down, 0.5, Vector::UP);
    }

    #[test]
    fn sphere_sweeps_round_box_edges() {
        let floor = cube(10.0, 0.0, 0.0, 0.0, 0.0);
        // Straight down onto the top face: stops with the centre one radius above it.
        let down = cast(
            &floor,
            Vector::new(0.0, 0.0, 115.0),
            Vector::new(0.0, 0.0, -85.0),
            5.0,
        );
        assert_hit(down, 0.5, Vector::UP);
        // Down past the edge at x = 10: the centre line x = 13 is 3 from the edge, so the
        // sphere touches when its centre is sqrt(25 - 9) = 4 above the top face.
        let edge = cast(
            &floor,
            Vector::new(13.0, 0.0, 114.0),
            Vector::new(13.0, 0.0, -86.0),
            5.0,
        );
        assert_hit(edge, 0.5, Vector::new(0.6, 0.0, 0.8));
        // Just outside the rounded edge the sweep passes.
        let clear = Vector::new(15.1, 0.0, 114.0);
        assert!(cast(&floor, clear, Vector::new(15.1, 0.0, -114.0), 5.0).is_none());
        // Sphere against sphere behaves like a ray against the summed radius.
        let hit = cast(
            &sphere(10.0, 0.0, 0.0, 0.0),
            Vector::new(-100.0, 0.0, 0.0),
            Vector::new(100.0, 0.0, 0.0),
            5.0,
        );
        assert_hit(hit, 0.425, Vector::new(-1.0, 0.0, 0.0));
    }
}

#[cfg(test)]
mod hull_tests {
    use super::*;
    use unrealrs_core::Rotator;

    fn at(shape: Shape, loc: Vector, rot: Rotator) -> Solid {
        Solid::new(&shape, &Transform::new(rot, loc, Vector::ONE))
    }

    #[test]
    fn a_hull_keeps_only_its_corners_and_measures_its_volume() {
        let mut points = Vec::new();
        for x in [-1.0, 1.0] {
            for y in [-2.0, 2.0] {
                for z in [-3.0, 3.0] {
                    points.push(Vector::new(x, y, z));
                }
            }
        }
        points.push(Vector::new(0.2, 0.1, -0.3)); // inside
        points.push(Vector::new(0.0, 2.0, 0.0)); // on a face
        let hull = Hull::new(&points).unwrap();
        assert_eq!(hull.points().len(), 8);
        assert!((hull.volume() - 48.0).abs() < 1e-9, "{}", hull.volume());
        assert_eq!(hull.normals.len(), 6);
        assert_eq!(hull.edges.len(), 3);
    }

    #[test]
    fn a_tetrahedron_pushes_a_sphere_out_through_its_nearest_face() {
        let hull = Hull::new(&[
            Vector::ZERO,
            Vector::new(10.0, 0.0, 0.0),
            Vector::new(0.0, 10.0, 0.0),
            Vector::new(0.0, 0.0, 10.0),
        ])
        .unwrap();
        let solid = Solid::new(&Shape::Convex(Arc::new(hull)), &Transform::IDENTITY);
        let ball = Solid::Round {
            a: Vector::new(2.0, 2.0, -1.0),
            b: Vector::new(2.0, 2.0, -1.0),
            radius: 1.5,
        };
        let (normal, depth) = ball.penetration(&solid).unwrap();
        assert!((normal - Vector::new(0.0, 0.0, -1.0)).size() < 1e-9);
        assert!((depth - 0.5).abs() < 1e-9);
        // A line trace down onto the slanted face x + y + z = 10.
        let (t, n) = solid
            .sweep_sphere(
                Vector::new(2.0, 2.0, 20.0),
                Vector::new(0.0, 0.0, -20.0),
                0.0,
            )
            .unwrap();
        assert!((t - 0.7).abs() < 1e-5, "{t}");
        assert!((n - Vector::ONE / 3f64.sqrt()).size() < 1e-5, "{n:?}");
    }

    fn floor() -> Solid {
        Solid::new(
            &Shape::Box {
                half_extent: Vector::new(500.0, 500.0, 10.0),
            },
            &Transform::new(
                unrealrs_core::Rotator::ZERO,
                Vector::new(0.0, 0.0, -10.0),
                Vector::ONE,
            ),
        )
    }

    fn capsule(x: f64, y: f64, z: f64, rot: unrealrs_core::Rotator) -> Solid {
        let shape = Shape::Capsule {
            radius: 10.0,
            half_height: 50.0,
        };
        Solid::new(
            &shape,
            &Transform::new(rot, Vector::new(x, y, z), Vector::ONE),
        )
    }

    #[test]
    fn a_capsule_lying_on_a_face_touches_at_both_ends() {
        use unrealrs_core::Rotator;
        let lying = capsule(0.0, 0.0, 9.9, Rotator::new(90.0, 0.0, 0.0));
        let m = lying.manifold(&floor(), 3.0).unwrap();
        assert_eq!(m.points.len(), 2, "{m:?}");
        for (p, depth) in &m.points {
            assert!(
                (p.x.abs() - 40.0).abs() < 1e-6 && (p.z + 0.1).abs() < 1e-6,
                "{m:?}"
            );
            assert!((depth - 0.1).abs() < 1e-9, "{m:?}");
        }
        // Hanging over the floor's edge, only the end over it touches.
        let over = capsule(520.0, 0.0, 9.9, Rotator::new(90.0, 0.0, 0.0));
        let m = over.manifold(&floor(), 3.0).unwrap();
        assert_eq!(m.points.len(), 2, "{m:?}");
        assert!(m.points.iter().all(|(p, _)| p.x <= 500.0 + 1e-6), "{m:?}");
        // Standing on end, it touches at its lower end only.
        let standing = capsule(0.0, 0.0, 49.9, Rotator::new(0.0, 0.0, 5.0));
        let m = standing.manifold(&floor(), 3.0).unwrap();
        assert_eq!(m.points.len(), 1, "{m:?}");
    }

    #[test]
    fn a_hull_within_reach_of_a_face_measures_its_gap() {
        use unrealrs_core::Rotator;
        let points: Vec<Vector> = (0..8)
            .map(|i| {
                let c = |b: usize| if i & b == 0 { -20.0 } else { 20.0 };
                Vector::new(c(1), c(2), c(4) + 21.0)
            })
            .collect();
        let hull = Solid::new(
            &Shape::Convex(Arc::new(Hull::new(&points).unwrap())),
            &Transform::IDENTITY,
        );
        // 1 cm above the floor: four corners 1 cm short of touching.
        let m = hull.manifold(&floor(), 3.0).unwrap();
        assert_eq!(m.points.len(), 4, "{m:?}");
        assert!(m.points.iter().all(|p| (p.1 + 1.0).abs() < 1e-9), "{m:?}");
        // Sunk 0.5 cm, tilted by a hair: still flat on the floor, 0.5 deep.
        let tilted = Solid::new(
            &Shape::Convex(Arc::new(Hull::new(&points).unwrap())),
            &Transform::new(
                Rotator::new(0.0, 0.0, 0.001),
                Vector::new(0.0, 0.0, -1.5),
                Vector::ONE,
            ),
        );
        let m = tilted.manifold(&floor(), 3.0).unwrap();
        assert_eq!(m.points.len(), 4, "{m:?}");
        assert!(m.points.iter().all(|p| (p.1 - 0.5).abs() < 1e-3), "{m:?}");
        assert!(hull
            .translated(Vector::new(0.0, 0.0, 3.5))
            .manifold(&floor(), 3.0)
            .is_none());
    }

    #[test]
    fn a_box_tipping_over_an_edge_rests_on_both_ends_of_it() {
        // `rigid_ledge.ues` `O35` in its third frame: a ledge whose top edge
        // runs along y, and a 40 cm box overhanging it by 15, pitched
        // forward 1.35 degrees and rolled by a hair, so the nearest axis is
        // the two edges' cross product: it touches the edge at both its
        // sides, not at one corner.
        let ledge = at(
            Shape::Box {
                half_extent: Vector::new(200.0, 4000.0, 50.0),
            },
            Vector::new(-6000.0, -3000.0, 50.0),
            Rotator::ZERO,
        );
        let cube = at(
            Shape::Box {
                half_extent: Vector::new(20.0, 20.0, 20.0),
            },
            Vector::new(-5785.0, -4800.0, 119.68),
            Rotator::new(-1.35, 0.003, 0.0107),
        );
        let m = cube.manifold(&ledge, 3.0).unwrap();
        let ys: Vec<f64> = m.points.iter().map(|p| p.0.y).collect();
        assert!(ys.iter().any(|y| *y < -4819.9), "{m:?}");
        assert!(ys.iter().any(|y| *y > -4780.1), "{m:?}");
    }

    #[test]
    fn parallel_edges_touch_along_their_overlap() {
        let a = [
            Vector::new(0.0, -20.0, 0.0),
            Vector::new(0.0, 20.0, 0.0),
            Vector::new(-5.0, 20.0, 5.0),
        ];
        let b = [
            Vector::new(0.0, -100.0, 0.0),
            Vector::new(0.0, 10.0, 0.0),
            Vector::new(5.0, 10.0, -5.0),
        ];
        let ends = edge_contacts(&a, &b);
        assert_eq!(ends.len(), 2, "{ends:?}");
        assert!(ends.iter().any(|p| (p.y + 20.0).abs() < 1e-9), "{ends:?}");
        assert!(ends.iter().any(|p| (p.y - 10.0).abs() < 1e-9), "{ends:?}");
    }
}
