//! Static triangle meshes: a static mesh's "complex" collision, used as its
//! simple collision (`CTF_UseComplexAsSimple`), as a `UProceduralMeshComponent`
//! with collision has it. Triangles are kept with a bounding volume hierarchy
//! so queries test only the triangles near them. A triangle mesh only ever
//! blocks or overlaps: like Unreal, which does not simulate bodies whose
//! collision is a triangle mesh, it never moves under physics.
//!
//! Meshes come from Wavefront OBJ text (`v` and `f` lines; polygons are cut
//! into fans of triangles) or from a list of triangles. Coordinates are taken
//! as they are, in Unreal's frame and units: x forward, y right, z up, cm.
//!
//! A triangle `a, b, c` faces along `(c - a) x (b - a)`: the face normal UE
//! 5.8.4 reports for it as a hit's `ImpactNormal` when a
//! `UProceduralMeshComponent` is given those corners in that order
//! (`conformance/unreal/probes/mesh_back_walk.ues`). Traces and sweeps meet
//! a triangle from either side; rigid bodies touch only its front.

use std::sync::{Arc, Mutex};

use unrealrs_core::{Transform, Vector};

use crate::collision::Aabb;

/// A triangle mesh in its component's local space.
pub struct TriMesh {
    points: Vec<Vector>,
    triangles: Vec<[usize; 3]>,
    /// The mesh last placed in the world, kept since static geometry is placed
    /// the same way query after query.
    placed: Mutex<Option<(Transform, Arc<PlacedMesh>)>>,
}

impl std::fmt::Debug for TriMesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TriMesh")
            .field("points", &self.points.len())
            .field("triangles", &self.triangles.len())
            .finish()
    }
}

impl PartialEq for TriMesh {
    fn eq(&self, other: &Self) -> bool {
        self.points == other.points && self.triangles == other.triangles
    }
}

/// Twice a triangle's area below which it is dropped as degenerate (cm²).
const DEGENERATE: f64 = 1e-9;

impl TriMesh {
    /// A mesh of `triangles`, each three indices into `points`. Triangles with
    /// no area are dropped; at least one must be left.
    pub fn new(points: Vec<Vector>, triangles: &[[usize; 3]]) -> Result<TriMesh, String> {
        if points
            .iter()
            .any(|p| !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()))
        {
            return Err("mesh: points must be finite".into());
        }
        let mut kept = Vec::with_capacity(triangles.len());
        for t in triangles {
            if t.iter().any(|&i| i >= points.len()) {
                return Err(format!(
                    "mesh: triangle {:?} refers past the {} points",
                    t,
                    points.len()
                ));
            }
            let (a, b, c) = (points[t[0]], points[t[1]], points[t[2]]);
            if (b - a).cross(c - a).size() > DEGENERATE {
                kept.push(*t);
            }
        }
        if kept.is_empty() {
            return Err("mesh: no triangles with any area".into());
        }
        Ok(TriMesh {
            points,
            triangles: kept,
            placed: Mutex::new(None),
        })
    }

    /// A mesh from Wavefront OBJ text: its `v x y z` points and `f` faces
    /// (`f 1 2 3`, `f 1/1/1 2/2/2 3/3/3`, negative indices counting back from
    /// the last point). A face of more than three corners is cut into a fan of
    /// triangles from its first corner. Other lines are ignored.
    pub fn from_obj(text: &str) -> Result<TriMesh, String> {
        let mut points = Vec::new();
        let mut triangles = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("");
            let mut words = line.split_whitespace();
            let bad = |what: &str| format!("obj line {}: {what}", n + 1);
            match words.next() {
                Some("v") => {
                    let xyz: Vec<f64> = words
                        .take(3)
                        .map(|w| w.parse::<f64>())
                        .collect::<Result<_, _>>()
                        .map_err(|_| bad("expected v x y z"))?;
                    match xyz[..] {
                        [x, y, z] => points.push(Vector::new(x, y, z)),
                        _ => return Err(bad("expected v x y z")),
                    }
                }
                Some("f") => {
                    let corners: Vec<usize> = words
                        .map(|w| {
                            let index: i64 = w
                                .split('/')
                                .next()
                                .unwrap_or("")
                                .parse()
                                .map_err(|_| bad("expected f i j k ..."))?;
                            let resolved = match index {
                                i if i > 0 => i - 1,
                                i if i < 0 => points.len() as i64 + i,
                                _ => return Err(bad("face index 0")),
                            };
                            if resolved < 0 || resolved as usize >= points.len() {
                                return Err(bad("face index out of range"));
                            }
                            Ok(resolved as usize)
                        })
                        .collect::<Result<_, _>>()?;
                    if corners.len() < 3 {
                        return Err(bad("a face needs three corners"));
                    }
                    for i in 1..corners.len() - 1 {
                        triangles.push([corners[0], corners[i], corners[i + 1]]);
                    }
                }
                _ => {}
            }
        }
        TriMesh::new(points, &triangles)
    }

    /// A mesh from triangles written as `x,y,z;x,y,z;x,y,z;...`, three corners
    /// per triangle (the form `tris=` takes and scenes are saved in).
    pub fn from_soup(text: &str) -> Result<TriMesh, String> {
        let mut points = Vec::new();
        for corner in text.split(';').filter(|c| !c.trim().is_empty()) {
            let p = Vector::parse(corner)
                .filter(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite())
                .ok_or_else(|| format!("tris: expected x,y,z, got '{corner}'"))?;
            points.push(p);
        }
        if points.is_empty() || points.len() % 3 != 0 {
            return Err("tris: expected three corners per triangle".into());
        }
        let triangles: Vec<[usize; 3]> = (0..points.len() / 3)
            .map(|i| [3 * i, 3 * i + 1, 3 * i + 2])
            .collect();
        TriMesh::new(points, &triangles)
    }

    /// The triangles as `x,y,z;x,y,z;x,y,z;...` (see `from_soup`).
    pub fn to_soup(&self) -> String {
        self.triangles
            .iter()
            .flat_map(|t| t.iter().map(|&i| self.points[i]))
            .map(|p| format!("{},{},{}", p.x, p.y, p.z))
            .collect::<Vec<_>>()
            .join(";")
    }

    pub fn points(&self) -> &[Vector] {
        &self.points
    }

    /// Each triangle's corners as indices into `points`, in the mesh's order
    /// (a hit's face index counts in it).
    pub fn triangles(&self) -> &[[usize; 3]] {
        &self.triangles
    }

    /// The mesh placed by `transform`: its triangles in world space.
    pub(crate) fn placed(&self, transform: &Transform) -> Arc<PlacedMesh> {
        let mut cache = self.placed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((t, placed)) = cache.as_ref() {
            if t == transform {
                return placed.clone();
            }
        }
        // A mirroring scale turns the triangles over: their corners are swapped
        // back so each face keeps facing the same way out of the mesh.
        let s = transform.scale;
        let mirrored = s.x * s.y * s.z < 0.0;
        let tris = self
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| transform.transform_position(self.points[i]));
                if mirrored {
                    [a, c, b]
                } else {
                    [a, b, c]
                }
            })
            .collect();
        let placed = Arc::new(PlacedMesh::new(tris));
        *cache = Some((*transform, placed.clone()));
        placed
    }
}

/// A triangle mesh in world space, with its triangles' face normals and a
/// bounding volume hierarchy over them.
#[derive(Debug)]
pub(crate) struct PlacedMesh {
    pub(crate) tris: Vec<[Vector; 3]>,
    /// Unit face normals, `(c - a) x (b - a)` (see the module's notes).
    pub(crate) normals: Vec<Vector>,
    bvh: Bvh,
}

impl PlacedMesh {
    pub(crate) fn new(tris: Vec<[Vector; 3]>) -> PlacedMesh {
        let normals = tris
            .iter()
            .map(|t| {
                let n = (t[2] - t[0]).cross(t[1] - t[0]);
                n / n.size().max(1e-300)
            })
            .collect();
        let bvh = Bvh::new(&tris.iter().map(tri_bounds).collect::<Vec<_>>());
        PlacedMesh { tris, normals, bvh }
    }

    pub(crate) fn aabb(&self) -> Aabb {
        self.bvh.nodes[0].bounds
    }

    /// The mesh moved by `by`.
    pub(crate) fn translated(&self, by: Vector) -> PlacedMesh {
        PlacedMesh::new(self.tris.iter().map(|t| t.map(|p| p + by)).collect())
    }

    /// The triangles whose bounding boxes overlap `bounds`, in index order.
    pub(crate) fn overlapping(&self, bounds: &Aabb) -> Vec<usize> {
        let mut found = Vec::new();
        self.bvh.overlapping(bounds, &mut found);
        found.sort_unstable();
        found
    }

    /// The triangles a box of `bounds` might touch while it moves by `d`: those
    /// whose bounding boxes the moving box crosses, in index order.
    pub(crate) fn along(&self, bounds: &Aabb, d: Vector) -> Vec<usize> {
        let mut found = Vec::new();
        self.bvh.along(bounds, d, &mut found);
        found.sort_unstable();
        found
    }
}

fn tri_bounds(t: &[Vector; 3]) -> Aabb {
    let min = Vector::new(
        t[0].x.min(t[1].x).min(t[2].x),
        t[0].y.min(t[1].y).min(t[2].y),
        t[0].z.min(t[1].z).min(t[2].z),
    );
    let max = Vector::new(
        t[0].x.max(t[1].x).max(t[2].x),
        t[0].y.max(t[1].y).max(t[2].y),
        t[0].z.max(t[1].z).max(t[2].z),
    );
    Aabb { min, max }
}

/// Bounding boxes are grown by this much (cm) so that a query touching a
/// triangle exactly still finds it.
const SLACK: f64 = 1e-6;

#[derive(Debug)]
struct Node {
    bounds: Aabb,
    /// A leaf's first index in `Bvh::order` and count, or an inner node's
    /// children (`count == 0`: `start` and `start + 1` are not used, see `left`).
    start: usize,
    count: usize,
    left: usize,
    right: usize,
}

/// A bounding volume hierarchy over boxes, split at the median along the
/// longest axis of the boxes' centres, at most `LEAF` boxes per leaf.
#[derive(Debug)]
struct Bvh {
    nodes: Vec<Node>,
    order: Vec<usize>,
    /// Each item's own box, grown by `SLACK`.
    boxes: Vec<Aabb>,
}

const LEAF: usize = 4;

impl Bvh {
    fn new(boxes: &[Aabb]) -> Bvh {
        let boxes: Vec<Aabb> = boxes
            .iter()
            .map(|b| Aabb {
                min: b.min - Vector::ONE * SLACK,
                max: b.max + Vector::ONE * SLACK,
            })
            .collect();
        let mut bvh = Bvh {
            nodes: Vec::with_capacity(2 * boxes.len() / LEAF + 1),
            order: (0..boxes.len()).collect(),
            boxes: Vec::new(),
        };
        bvh.build(&boxes, 0, boxes.len());
        bvh.boxes = boxes;
        bvh
    }

    fn build(&mut self, boxes: &[Aabb], start: usize, end: usize) -> usize {
        let items = &mut self.order[start..end];
        let bounds = items[1..]
            .iter()
            .fold(boxes[items[0]], |b, &i| b.union(&boxes[i]));
        let index = self.nodes.len();
        self.nodes.push(Node {
            bounds,
            start,
            count: end - start,
            left: 0,
            right: 0,
        });
        if end - start <= LEAF {
            return index;
        }
        let centre = |i: usize| (boxes[i].min + boxes[i].max) * 0.5;
        let (lo, hi) =
            items[1..]
                .iter()
                .fold((centre(items[0]), centre(items[0])), |(lo, hi), &i| {
                    let c = centre(i);
                    (
                        Vector::new(lo.x.min(c.x), lo.y.min(c.y), lo.z.min(c.z)),
                        Vector::new(hi.x.max(c.x), hi.y.max(c.y), hi.z.max(c.z)),
                    )
                });
        let span = hi - lo;
        let key: fn(Vector) -> f64 = if span.x >= span.y && span.x >= span.z {
            |v| v.x
        } else if span.y >= span.z {
            |v| v.y
        } else {
            |v| v.z
        };
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |&a, &b| {
            key(centre(a)).total_cmp(&key(centre(b))).then(a.cmp(&b))
        });
        let left = self.build(boxes, start, start + mid);
        let right = self.build(boxes, start + mid, end);
        let node = &mut self.nodes[index];
        node.count = 0;
        node.left = left;
        node.right = right;
        index
    }

    fn overlapping(&self, bounds: &Aabb, out: &mut Vec<usize>) {
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            let node = &self.nodes[i];
            if !node.bounds.overlaps(bounds) {
                continue;
            }
            if node.count > 0 {
                let items = &self.order[node.start..node.start + node.count];
                out.extend(items.iter().filter(|&&i| self.boxes[i].overlaps(bounds)));
            } else {
                stack.push(node.right);
                stack.push(node.left);
            }
        }
    }

    fn along(&self, bounds: &Aabb, d: Vector, out: &mut Vec<usize>) {
        // The box's centre swept along `d` against each node grown by the
        // box's half size: a segment against a box, by slabs.
        let c = (bounds.min + bounds.max) * 0.5;
        let half = (bounds.max - bounds.min) * 0.5;
        let crosses = |b: &Aabb| {
            let (lo, hi) = (b.min - half, b.max + half);
            let (mut enter, mut exit) = (0.0_f64, 1.0_f64);
            for (o, d, lo, hi) in [
                (c.x, d.x, lo.x, hi.x),
                (c.y, d.y, lo.y, hi.y),
                (c.z, d.z, lo.z, hi.z),
            ] {
                if d.abs() < 1e-300 {
                    if o < lo || o > hi {
                        return false;
                    }
                    continue;
                }
                let (t1, t2) = ((lo - o) / d, (hi - o) / d);
                enter = enter.max(t1.min(t2));
                exit = exit.min(t1.max(t2));
                if enter > exit {
                    return false;
                }
            }
            true
        };
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            let node = &self.nodes[i];
            if !crosses(&node.bounds) {
                continue;
            }
            if node.count > 0 {
                let items = &self.order[node.start..node.start + node.count];
                out.extend(items.iter().filter(|&&i| crosses(&self.boxes[i])));
            } else {
                stack.push(node.right);
                stack.push(node.left);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic generator (xorshift), so the cases repeat.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn range(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next()
        }
        fn point(&mut self, r: f64) -> Vector {
            Vector::new(self.range(-r, r), self.range(-r, r), self.range(-r, r))
        }
    }

    fn random_mesh(rng: &mut Rng, count: usize) -> PlacedMesh {
        let tris = (0..count)
            .map(|_| {
                let a = rng.point(500.0);
                [a, a + rng.point(40.0), a + rng.point(40.0)]
            })
            .collect();
        PlacedMesh::new(tris)
    }

    #[test]
    fn bvh_overlap_queries_match_brute_force() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mesh = random_mesh(&mut rng, 700);
        for _ in 0..300 {
            let c = rng.point(550.0);
            let h = Vector::new(
                rng.range(0.0, 80.0),
                rng.range(0.0, 80.0),
                rng.range(0.0, 80.0),
            );
            let q = Aabb {
                min: c - h,
                max: c + h,
            };
            let brute: Vec<usize> = (0..mesh.tris.len())
                .filter(|&i| tri_bounds(&mesh.tris[i]).overlaps(&q))
                .collect();
            assert_eq!(mesh.overlapping(&q), brute);
        }
    }

    #[test]
    fn bvh_along_finds_every_box_crossed() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mesh = random_mesh(&mut rng, 500);
        for _ in 0..200 {
            let c = rng.point(600.0);
            let h = Vector::ONE * rng.range(0.0, 30.0);
            let d = rng.point(700.0);
            let q = Aabb {
                min: c - h,
                max: c + h,
            };
            let found = mesh.along(&q, d);
            // Every triangle box the moving box touches at one of many points
            // along the way is found; none found is far from the path.
            for k in 0..=200 {
                let at = d * (k as f64 / 200.0);
                let moved = Aabb {
                    min: q.min + at,
                    max: q.max + at,
                };
                for i in mesh.overlapping(&moved) {
                    assert!(found.contains(&i), "missed triangle {i}");
                }
            }
            let swept = q.union(&Aabb {
                min: q.min + d,
                max: q.max + d,
            });
            assert!(found
                .iter()
                .all(|&i| tri_bounds(&mesh.tris[i]).overlaps(&Aabb {
                    min: swept.min - Vector::ONE * 1e-3,
                    max: swept.max + Vector::ONE * 1e-3,
                })));
        }
    }

    #[test]
    fn obj_faces_are_cut_into_fans() {
        let text = "# a quad and a triangle\nv 0 0 0\nv 100 0 0\nv 100 100 0\nv 0 100 0\n\
                    vt 0 0\nf 1/1 2/1 3/1 4/1\nf -4 -3 -1\n";
        let mesh = TriMesh::from_obj(text).unwrap();
        assert_eq!(mesh.points().len(), 4);
        assert_eq!(mesh.triangles(), &[[0, 1, 2], [0, 2, 3], [0, 1, 3]]);
        assert!(TriMesh::from_obj("v 0 0 0\nf 1 2 3\n").is_err());
        assert!(TriMesh::from_obj("v 0 0 0\nv 1 0 0\nv 2 0 0\nf 1 2 3\n").is_err());
    }

    #[test]
    fn soup_round_trips() {
        let mesh = TriMesh::from_soup("0,0,0;100,0,0;0,100,0;0,0,0;0,100,0;-50,0,20").unwrap();
        assert_eq!(mesh.triangles().len(), 2);
        assert_eq!(TriMesh::from_soup(&mesh.to_soup()).unwrap(), mesh);
    }

    #[test]
    fn mirrored_placement_keeps_faces_outward() {
        let mesh = TriMesh::from_soup("0,0,0;0,100,0;100,0,0").unwrap();
        let up = mesh.placed(&Transform::IDENTITY).normals[0];
        let flipped = Transform {
            scale: Vector::new(-1.0, 1.0, 1.0),
            ..Transform::IDENTITY
        };
        assert!(up.z > 0.99);
        assert!(mesh.placed(&flipped).normals[0].z > 0.99);
    }
}
