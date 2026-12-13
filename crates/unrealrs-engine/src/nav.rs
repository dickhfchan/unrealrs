//! A navigation mesh and path queries over it, in the roles of Unreal's
//! `ARecastNavMesh` and its path finding (`FindPathToLocationSynchronously`).
//!
//! Clean-room: written from general algorithms and Unreal's public docs, and
//! checked against UE 5.8.4 recordings (`conformance/unreal/probes/nav_*.ues`),
//! not from Unreal's or Recast's source.
//!
//! The mesh is built the way voxel navmeshes generally are:
//!
//! 1. The static blocking collision inside the bounds is cut into triangles and
//!    rasterised into a height field of columns `cell_size` wide, made of solid
//!    spans `cell_height` thick. A span is walkable where the surface that tops it
//!    is no steeper than `max_slope`.
//! 2. Spans are filtered: an obstacle low enough to step onto becomes walkable, a
//!    walkable span next to a drop of more than `max_step_height` (or the end of
//!    the geometry) is a ledge and is not, nor is one without `agent_height` of room
//!    above it.
//! 3. The open space above each walkable span is joined to its four neighbours
//!    where the agent can step between them, and the walkable area is eroded by
//!    `agent_radius` with a chamfer distance transform, so the mesh keeps the
//!    agent's centre that far from walls and edges.
//! 4. The area is cut into square tiles (`tile_size`, at a whole number of cells,
//!    from the world origin) and, in each, into connected regions without holes
//!    (a region around an obstacle is split along a row through it). Each region's
//!    outline is traced along cell edges and simplified, keeping the points where
//!    it meets another region or tile and letting walls deviate by at most
//!    `max_simplification_error` cells; the outline is cut into triangles and
//!    those are merged into convex polygons of up to six corners.
//! 5. Polygons are joined where their edges overlap, within a tile and across
//!    tile borders.
//!
//! A path is found with A* over the polygons, each reached at the middle of the
//! edge it is entered by, then pulled straight through the corridor of polygon
//! edges (the funnel algorithm): its points are the start, the corners it turns
//! round and the end, all on the mesh.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::sync::Arc;

use unrealrs_core::{Transform, Vector};

use crate::collision::{CollisionResponse, Shape};
use crate::gameplay::CharacterMovementComponent;
use crate::physics::RigidBodyComponent;
use crate::world::World;

/// The `ARecastNavMesh` generation settings this mesh uses, by their Unreal names.
#[derive(Clone, Debug, PartialEq)]
pub struct NavMeshSettings {
    /// `AgentRadius`: how far (cm) the mesh keeps from walls and drops.
    pub agent_radius: f64,
    /// `AgentHeight`: the room (cm) an agent needs above the floor.
    pub agent_height: f64,
    /// `AgentMaxStepHeight`: the highest step (cm) between neighbouring floors.
    pub max_step_height: f64,
    /// `AgentMaxSlope`: the steepest walkable surface, in degrees.
    pub max_slope: f64,
    /// `CellSize`: the horizontal size (cm) of the height field's cells.
    pub cell_size: f64,
    /// `CellHeight`: the vertical size (cm) of its spans.
    pub cell_height: f64,
    /// `TileSizeUU`: the size (cm) of a tile, rounded down to whole cells.
    pub tile_size: f64,
    /// `MaxSimplificationError`: how far (in cells) a simplified wall may stray.
    pub max_simplification_error: f64,
    /// `DefaultQueryExtent`: half the size of the box a point is looked for in.
    pub query_extent: Vector,
}

impl Default for NavMeshSettings {
    /// UE 5.8.4's defaults for a navmesh with no supported agents configured.
    fn default() -> Self {
        Self {
            agent_radius: 35.0,
            agent_height: 144.0,
            max_step_height: 35.0,
            max_slope: 44.0,
            cell_size: 19.0,
            cell_height: 10.0,
            tile_size: 1000.0,
            max_simplification_error: 1.3,
            query_extent: Vector::new(50.0, 50.0, 250.0),
        }
    }
}

impl NavMeshSettings {
    /// Sets a setting by its Unreal name; false if there is none such or the
    /// value is out of range.
    pub fn set(&mut self, name: &str, value: f64) -> bool {
        let positive = value > 0.0 && value.is_finite();
        let slot = match name {
            "AgentRadius" if value >= 0.0 => &mut self.agent_radius,
            "AgentHeight" if positive => &mut self.agent_height,
            "AgentMaxStepHeight" if value >= 0.0 => &mut self.max_step_height,
            "AgentMaxSlope" if (0.0..=89.0).contains(&value) => &mut self.max_slope,
            "CellSize" if positive => &mut self.cell_size,
            "CellHeight" if positive => &mut self.cell_height,
            "TileSizeUU" if positive => &mut self.tile_size,
            "MaxSimplificationError" if value >= 0.0 => &mut self.max_simplification_error,
            _ => return false,
        };
        *slot = value;
        true
    }

    /// Spans of room an agent needs above a floor.
    fn walkable_height(&self) -> i32 {
        (self.agent_height / self.cell_height - 1e-9).ceil() as i32
    }
    /// Spans an agent can step up or down.
    fn walkable_climb(&self) -> i32 {
        (self.max_step_height / self.cell_height + 1e-9).floor() as i32
    }
    /// Cells the walkable area is eroded by.
    fn walkable_radius(&self) -> i32 {
        (self.agent_radius / self.cell_size - 1e-9).ceil() as i32
    }
    /// Cells along a tile's side.
    fn tile_cells(&self) -> i32 {
        ((self.tile_size / self.cell_size + 1e-9).floor() as i32).max(1)
    }
}

/// A convex polygon of the mesh.
#[derive(Clone, Debug)]
pub struct NavPoly {
    /// Corners, counter-clockwise seen from above (x right, y up).
    pub verts: Vec<Vector>,
    /// The tile the polygon belongs to.
    pub tile: (i32, i32),
    links: Vec<Link>,
}

/// A way from one polygon into another: the stretch of edge they share.
#[derive(Clone, Copy, Debug)]
struct Link {
    to: usize,
    /// The shared stretch, in the order of the polygon's own edge (so `b` is on
    /// the left and `a` on the right of an agent leaving through it).
    a: Vector,
    b: Vector,
}

/// A path over the mesh (`FNavigationPath`).
#[derive(Clone, Debug, PartialEq)]
pub struct NavPath {
    /// Start, the corners turned round, and the end, all on the mesh.
    pub points: Vec<Vector>,
    /// The goal could not be reached: the path ends as near it as the mesh allows.
    pub partial: bool,
}

/// A built navigation mesh.
#[derive(Clone, Debug)]
pub struct NavMesh {
    pub settings: NavMeshSettings,
    pub polys: Vec<NavPoly>,
}

/// A triangle of collision, in world space.
pub type Triangle = [Vector; 3];

/// Triangles covering a collision shape's surface, placed by `transform`, each
/// wound so that `(b - a) x (c - a)` points out of the shape.
pub fn shape_triangles(shape: &Shape, transform: &Transform) -> Vec<Triangle> {
    let place = |p: Vector| transform.transform_position(p);
    let tris = match shape {
        Shape::Box { half_extent: h } => {
            let corner = |i: usize| {
                let s = |bit: usize| if i & bit != 0 { 1.0 } else { -1.0 };
                place(Vector::new(h.x * s(1), h.y * s(2), h.z * s(4)))
            };
            // The six faces as corner indices (bit 1: +x, bit 2: +y, bit 4: +z).
            const FACES: [[usize; 4]; 6] = [
                [0, 2, 6, 4],
                [1, 3, 7, 5],
                [0, 1, 5, 4],
                [2, 3, 7, 6],
                [0, 1, 3, 2],
                [4, 5, 7, 6],
            ];
            FACES
                .iter()
                .flat_map(|f| {
                    let q = f.map(corner);
                    [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]
                })
                .collect()
        }
        Shape::Sphere { radius } => round_triangles(*radius, 0.0, &place),
        Shape::Capsule {
            radius,
            half_height,
        } => round_triangles(*radius, (half_height - radius).max(0.0), &place),
        Shape::Convex(hull) => {
            hull_triangles(&hull.points().iter().map(|&p| place(p)).collect::<Vec<_>>())
        }
    };
    outward(tris)
}

/// A sphere (`half_length` 0) or capsule as a latitude-longitude mesh.
fn round_triangles(
    radius: f64,
    half_length: f64,
    place: &dyn Fn(Vector) -> Vector,
) -> Vec<Triangle> {
    const SEGMENTS: usize = 16;
    const HALF_RINGS: usize = 4;
    // Rings from the bottom pole to the top: the lower hemisphere shifted down by
    // `half_length`, the upper one up.
    let mut rings: Vec<Vec<Vector>> = Vec::new();
    for (from, shift) in [(-0.5, -half_length), (0.0, half_length)] {
        for r in 0..=HALF_RINGS {
            let lat = std::f64::consts::PI * (from + 0.5 * r as f64 / HALF_RINGS as f64);
            let z = radius * lat.sin() + shift;
            let ring_radius = radius * lat.cos();
            rings.push(
                (0..SEGMENTS)
                    .map(|s| {
                        let lon = std::f64::consts::TAU * s as f64 / SEGMENTS as f64;
                        place(Vector::new(
                            ring_radius * lon.cos(),
                            ring_radius * lon.sin(),
                            z,
                        ))
                    })
                    .collect(),
            );
        }
    }
    let mut tris = Vec::new();
    for pair in rings.windows(2) {
        for s in 0..SEGMENTS {
            let t = (s + 1) % SEGMENTS;
            tris.push([pair[0][s], pair[0][t], pair[1][t]]);
            tris.push([pair[0][s], pair[1][t], pair[1][s]]);
        }
    }
    tris.retain(|t| (t[1] - t[0]).cross(t[2] - t[0]).size_squared() > 1e-12);
    tris
}

/// The faces of the convex hull of `points`, as triangles.
fn hull_triangles(points: &[Vector]) -> Vec<Triangle> {
    let n = points.len();
    let scale = points.iter().map(|p| p.size()).fold(1.0_f64, f64::max);
    let eps = 1e-7 * scale;
    let mut tris = Vec::new();
    let mut seen: Vec<(Vector, f64)> = Vec::new();
    for i in 0..n {
        for j in i + 1..n {
            for k in j + 1..n {
                let normal = (points[j] - points[i]).cross(points[k] - points[i]);
                let len = normal.size();
                if len < eps * scale {
                    continue;
                }
                let normal = normal / len;
                let d = normal.dot(points[i]);
                let (mut above, mut below) = (false, false);
                for p in points {
                    let s = normal.dot(*p) - d;
                    above |= s > eps;
                    below |= s < -eps;
                }
                if above && below {
                    continue;
                }
                let normal = if above { normal * -1.0 } else { normal };
                let d = normal.dot(points[i]);
                if seen
                    .iter()
                    .any(|(m, e)| m.dot(normal) > 1.0 - 1e-9 && (e - d).abs() < eps)
                {
                    continue;
                }
                seen.push((normal, d));
                // Every point on this face plane, in order round it.
                let face: Vec<Vector> = points
                    .iter()
                    .copied()
                    .filter(|p| (normal.dot(*p) - d).abs() <= eps)
                    .collect();
                let centre = face.iter().fold(Vector::ZERO, |a, &p| a + p) / face.len() as f64;
                let u = (face[0] - centre) / (face[0] - centre).size().max(1e-12);
                let v = normal.cross(u);
                let mut ordered = face.clone();
                ordered.sort_by(|a, b| {
                    let aa = (*a - centre).dot(v).atan2((*a - centre).dot(u));
                    let bb = (*b - centre).dot(v).atan2((*b - centre).dot(u));
                    aa.partial_cmp(&bb).unwrap_or(Ordering::Equal)
                });
                for w in 1..ordered.len().saturating_sub(1) {
                    tris.push([ordered[0], ordered[w], ordered[w + 1]]);
                }
            }
        }
    }
    tris
}

/// Winds every triangle of a convex solid so its normal points away from the
/// solid's centre.
fn outward(mut tris: Vec<Triangle>) -> Vec<Triangle> {
    if tris.is_empty() {
        return tris;
    }
    let count = (tris.len() * 3) as f64;
    let centre = tris
        .iter()
        .flat_map(|t| t.iter())
        .fold(Vector::ZERO, |a, &p| a + p)
        / count;
    for t in &mut tris {
        let normal = (t[1] - t[0]).cross(t[2] - t[0]);
        let mid = (t[0] + t[1] + t[2]) / 3.0;
        if normal.dot(mid - centre) < 0.0 {
            t.swap(1, 2);
        }
    }
    tris
}

// ---- the height field ------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Span {
    smin: i32,
    smax: i32,
    walkable: bool,
}

/// Columns of solid spans over a grid of cells, cell `(ox, oy)` first.
struct Heightfield {
    ox: i32,
    oy: i32,
    w: i32,
    h: i32,
    /// World z of span height 0.
    bz: f64,
    max_height: i32,
    cols: Vec<Vec<Span>>,
}

/// The four directions between cells: -x, +y, +x, -y (clockwise seen from above).
const DIRS: [(i32, i32); 4] = [(-1, 0), (0, 1), (1, 0), (0, -1)];

impl Heightfield {
    fn column(&self, cx: i32, cy: i32) -> Option<usize> {
        let (x, y) = (cx - self.ox, cy - self.oy);
        (x >= 0 && y >= 0 && x < self.w && y < self.h).then(|| (y * self.w + x) as usize)
    }

    /// Adds a span, merging it with any it overlaps or touches. The merged span
    /// is walkable if one of the merged spans whose top is within `climb` of the
    /// merged top is.
    fn add_span(&mut self, col: usize, smin: i32, smax: i32, walkable: bool, climb: i32) {
        let column = &mut self.cols[col];
        let mut merged = Span {
            smin,
            smax,
            walkable,
        };
        let mut tops = vec![(smax, walkable)];
        let mut i = 0;
        while i < column.len() {
            let cur = column[i];
            if cur.smin > merged.smax {
                break;
            }
            if cur.smax < merged.smin {
                i += 1;
                continue;
            }
            merged.smin = merged.smin.min(cur.smin);
            merged.smax = merged.smax.max(cur.smax);
            tops.push((cur.smax, cur.walkable));
            column.remove(i);
        }
        merged.walkable = tops.iter().any(|&(top, w)| w && merged.smax - top <= climb);
        column.insert(i, merged);
    }
}

/// Splits a polygon by the line `coord = at` along `axis` (0: x, 1: y): the
/// part on the low side and the part on the high side. Points on the line
/// belong to both.
fn divide(poly: &[Vector], axis: usize, at: f64) -> (Vec<Vector>, Vec<Vector>) {
    let coord = |p: &Vector| if axis == 0 { p.x } else { p.y };
    let mut low = Vec::new();
    let mut high = Vec::new();
    let n = poly.len();
    for i in 0..n {
        let j = (i + n - 1) % n;
        let (pi, pj) = (poly[i], poly[j]);
        let (di, dj) = (coord(&pi) - at, coord(&pj) - at);
        if (di < 0.0 && dj > 0.0) || (di > 0.0 && dj < 0.0) {
            let t = dj / (dj - di);
            let cross = pj + (pi - pj) * t;
            low.push(cross);
            high.push(cross);
        }
        if di <= 0.0 {
            low.push(pi);
        }
        if di >= 0.0 {
            high.push(pi);
        }
    }
    (low, high)
}

fn rasterize(hf: &mut Heightfield, settings: &NavMeshSettings, tri: &Triangle) {
    let cs = settings.cell_size;
    let ch = settings.cell_height;
    let normal = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
    let len = normal.size();
    if len <= 0.0 {
        return;
    }
    let walkable = normal.z / len >= settings.max_slope.to_radians().cos();
    let min_x = tri.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let max_x = tri.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let min_y = tri.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let max_y = tri.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    let x0 = ((min_x / cs).floor() as i32).max(hf.ox);
    let x1 = ((max_x / cs).floor() as i32).min(hf.ox + hf.w - 1);
    let y0 = ((min_y / cs).floor() as i32).max(hf.oy);
    let y1 = ((max_y / cs).floor() as i32).min(hf.oy + hf.h - 1);
    if x0 > x1 || y0 > y1 {
        return;
    }
    let climb = settings.walkable_climb();
    // Cut off what lies before the first row and column.
    let (_, mut rest) = divide(tri, 1, y0 as f64 * cs);
    rest = divide(&rest, 0, x0 as f64 * cs).1;
    for cy in y0..=y1 {
        let (row, next) = divide(&rest, 1, (cy + 1) as f64 * cs);
        rest = next;
        if row.len() < 3 {
            continue;
        }
        let mut row_rest = row;
        for cx in x0..=x1 {
            let (cell, next) = divide(&row_rest, 0, (cx + 1) as f64 * cs);
            row_rest = next;
            if cell.len() < 3 {
                continue;
            }
            let zmin = cell.iter().map(|p| p.z).fold(f64::INFINITY, f64::min);
            let zmax = cell.iter().map(|p| p.z).fold(f64::NEG_INFINITY, f64::max);
            let smin = ((zmin - hf.bz) / ch + 1e-9).floor() as i32;
            let smax = ((zmax - hf.bz) / ch - 1e-9).ceil() as i32;
            if smax < 0 || smin > hf.max_height {
                continue;
            }
            let (smin, smax) = (smin.max(0), smax.min(hf.max_height));
            if let Some(col) = hf.column(cx, cy) {
                hf.add_span(col, smin, smax.max(smin), walkable, climb);
            }
        }
    }
}

/// An obstacle low enough to step onto, on a walkable span, becomes walkable.
fn filter_low_hanging_obstacles(hf: &mut Heightfield, climb: i32) {
    for column in &mut hf.cols {
        let mut previous: Option<Span> = None;
        for span in column.iter_mut() {
            let original = *span;
            if let Some(p) = previous {
                if !span.walkable && p.walkable && span.smax - p.smax <= climb {
                    span.walkable = true;
                }
            }
            previous = Some(original);
        }
    }
}

/// A walkable span beside a drop deeper than `climb`, or among neighbours whose
/// floors differ by more than that, is a ledge: not walkable.
fn filter_ledges(hf: &mut Heightfield, height: i32, climb: i32) {
    const TOP: i32 = i32::MAX / 4;
    let mut ledges = Vec::new();
    for y in 0..hf.h {
        for x in 0..hf.w {
            let col = (y * hf.w + x) as usize;
            let column = &hf.cols[col];
            for (i, span) in column.iter().enumerate() {
                if !span.walkable {
                    continue;
                }
                let bot = span.smax;
                let top = column.get(i + 1).map_or(TOP, |s| s.smin);
                let mut min_drop = TOP;
                let (mut lowest, mut highest) = (bot, bot);
                for (dx, dy) in DIRS {
                    let Some(ncol) = hf.column(hf.ox + x + dx, hf.oy + y + dy) else {
                        min_drop = min_drop.min(-climb - 1);
                        continue;
                    };
                    let neighbour = &hf.cols[ncol];
                    // The space below the neighbour's first span reaches down forever.
                    let first = neighbour.first().map_or(TOP, |s| s.smin);
                    if top.min(first) - bot.max(-TOP) > height {
                        min_drop = min_drop.min(-climb - 1);
                    }
                    for (j, ns) in neighbour.iter().enumerate() {
                        let nbot = ns.smax;
                        let ntop = neighbour.get(j + 1).map_or(TOP, |s| s.smin);
                        if top.min(ntop) - bot.max(nbot) > height {
                            min_drop = min_drop.min(nbot - bot);
                            if (nbot - bot).abs() <= climb {
                                lowest = lowest.min(nbot);
                                highest = highest.max(nbot);
                            }
                        }
                    }
                }
                if min_drop < -climb || highest - lowest > climb {
                    ledges.push((col, i));
                }
            }
        }
    }
    for (col, i) in ledges {
        hf.cols[col][i].walkable = false;
    }
}

/// A walkable span with less than `height` of room above it is not walkable.
fn filter_low_height(hf: &mut Heightfield, height: i32) {
    for column in &mut hf.cols {
        for i in 0..column.len() {
            let top = column.get(i + 1).map_or(i32::MAX / 4, |s| s.smin);
            if top - column[i].smax < height {
                column[i].walkable = false;
            }
        }
    }
}

// ---- open spans, erosion, regions -------------------------------------------

/// The open space above a walkable span.
#[derive(Clone, Debug)]
struct Open {
    cx: i32,
    cy: i32,
    floor: i32,
    ceil: i32,
    links: [Option<usize>; 4],
    region: usize,
}

const NO_REGION: usize = usize::MAX;

struct OpenField {
    spans: Vec<Open>,
    /// Per column of the height field: the range of its open spans.
    columns: Vec<(usize, usize)>,
}

fn open_spans(hf: &Heightfield, height: i32, climb: i32) -> OpenField {
    const TOP: i32 = i32::MAX / 4;
    let mut spans = Vec::new();
    let mut columns = Vec::with_capacity(hf.cols.len());
    for y in 0..hf.h {
        for x in 0..hf.w {
            let column = &hf.cols[(y * hf.w + x) as usize];
            let start = spans.len();
            for (i, s) in column.iter().enumerate() {
                if s.walkable {
                    spans.push(Open {
                        cx: hf.ox + x,
                        cy: hf.oy + y,
                        floor: s.smax,
                        ceil: column.get(i + 1).map_or(TOP, |n| n.smin),
                        links: [None; 4],
                        region: NO_REGION,
                    });
                }
            }
            columns.push((start, spans.len()));
        }
    }
    let mut field = OpenField { spans, columns };
    for i in 0..field.spans.len() {
        let (cx, cy, floor, ceil) = {
            let s = &field.spans[i];
            (s.cx, s.cy, s.floor, s.ceil)
        };
        for (d, (dx, dy)) in DIRS.iter().enumerate() {
            let Some(col) = hf.column(cx + dx, cy + dy) else {
                continue;
            };
            let (a, b) = field.columns[col];
            field.spans[i].links[d] = (a..b).find(|&j| {
                let n = &field.spans[j];
                (n.floor - floor).abs() <= climb && ceil.min(n.ceil) - floor.max(n.floor) >= height
            });
        }
    }
    field
}

/// Removes walkable spans nearer than `radius` cells to the edge of the walkable
/// area, by a chamfer distance (2 along a side, 3 diagonally).
fn erode(field: &mut OpenField, hf: &Heightfield, radius: i32) {
    if radius <= 0 {
        return;
    }
    let n = field.spans.len();
    let mut dist = vec![u16::MAX; n];
    for (i, s) in field.spans.iter().enumerate() {
        if s.links.iter().any(Option::is_none) {
            dist[i] = 0;
        }
    }
    let step = |dist: &mut Vec<u16>, i: usize, j: usize, add: u16| {
        let nd = dist[j].saturating_add(add);
        if nd < dist[i] {
            dist[i] = nd;
        }
    };
    // Forward pass: from -x and -y (and the diagonals through them).
    for col in 0..field.columns.len() {
        let (a, b) = field.columns[col];
        for i in a..b {
            if let Some(w) = field.spans[i].links[0] {
                step(&mut dist, i, w, 2);
                if let Some(sw) = field.spans[w].links[3] {
                    step(&mut dist, i, sw, 3);
                }
            }
            if let Some(s) = field.spans[i].links[3] {
                step(&mut dist, i, s, 2);
                if let Some(se) = field.spans[s].links[2] {
                    step(&mut dist, i, se, 3);
                }
            }
        }
    }
    // Backward pass: from +x and +y.
    for col in (0..field.columns.len()).rev() {
        let (a, b) = field.columns[col];
        for i in (a..b).rev() {
            if let Some(e) = field.spans[i].links[2] {
                step(&mut dist, i, e, 2);
                if let Some(ne) = field.spans[e].links[1] {
                    step(&mut dist, i, ne, 3);
                }
            }
            if let Some(nn) = field.spans[i].links[1] {
                step(&mut dist, i, nn, 2);
                if let Some(nw) = field.spans[nn].links[0] {
                    step(&mut dist, i, nw, 3);
                }
            }
        }
    }
    let threshold = (radius * 2) as u16;
    let keep: Vec<bool> = dist.iter().map(|&d| d >= threshold).collect();
    let _ = hf;
    retain(field, &keep);
}

/// Keeps only the spans of `field` marked in `keep`, with the links between them.
fn retain(field: &mut OpenField, keep: &[bool]) {
    let n = field.spans.len();
    let mut index = vec![usize::MAX; n];
    let mut spans = Vec::new();
    let mut columns = Vec::with_capacity(field.columns.len());
    for &(a, b) in &field.columns {
        let start = spans.len();
        for i in a..b {
            if keep[i] {
                index[i] = spans.len();
                spans.push(field.spans[i].clone());
            }
        }
        columns.push((start, spans.len()));
    }
    for s in &mut spans {
        for l in &mut s.links {
            *l = l.and_then(|j| (index[j] != usize::MAX).then_some(index[j]));
        }
    }
    field.spans = spans;
    field.columns = columns;
}

/// What lies across a contour edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Across {
    Wall,
    Region(usize),
    /// Another tile, on the given side (an index into `DIRS`): corners where
    /// the side changes are kept like any other change of neighbour.
    Border(usize),
}

/// A raw contour corner: grid corner coordinates, floor height, and what lies
/// across the edge that ends at it.
#[derive(Clone, Copy, Debug)]
struct Corner {
    x: i32,
    y: i32,
    floor: i32,
    across: Across,
}

struct Regions<'a> {
    field: &'a OpenField,
    tile_cells: i32,
}

impl Regions<'_> {
    fn tile_of(&self, s: &Open) -> (i32, i32) {
        (
            s.cx.div_euclid(self.tile_cells),
            s.cy.div_euclid(self.tile_cells),
        )
    }

    fn across(&self, i: usize, d: usize) -> Across {
        let s = &self.field.spans[i];
        match s.links[d] {
            None => Across::Wall,
            Some(j) => {
                let n = &self.field.spans[j];
                if self.tile_of(n) != self.tile_of(s) {
                    Across::Border(d)
                } else if n.region != s.region {
                    Across::Region(n.region)
                } else {
                    Across::Region(s.region)
                }
            }
        }
    }

    fn is_boundary(&self, i: usize, d: usize) -> bool {
        self.across(i, d) != Across::Region(self.field.spans[i].region)
    }

    /// The floor at the corner an edge ends at: the highest of the spans round it.
    fn corner_floor(&self, i: usize, d: usize) -> i32 {
        let spans = &self.field.spans;
        let mut floor = spans[i].floor;
        let d2 = (d + 1) % 4;
        if let Some(a) = spans[i].links[d] {
            floor = floor.max(spans[a].floor);
            if let Some(c) = spans[a].links[d2] {
                floor = floor.max(spans[c].floor);
            }
        }
        if let Some(b) = spans[i].links[d2] {
            floor = floor.max(spans[b].floor);
            if let Some(c) = spans[b].links[d] {
                floor = floor.max(spans[c].floor);
            }
        }
        floor
    }

    /// Every boundary loop of a region (its spans given), clockwise seen from above
    /// round the region, anticlockwise round a hole.
    fn loops(&self, members: &[usize]) -> Vec<Vec<Corner>> {
        let mut visited: HashMap<(usize, usize), ()> = HashMap::new();
        let mut loops = Vec::new();
        for &start in members {
            for d0 in 0..4 {
                if !self.is_boundary(start, d0) || visited.contains_key(&(start, d0)) {
                    continue;
                }
                let mut corners = Vec::new();
                let (mut i, mut d) = (start, d0);
                for _ in 0..1_000_000 {
                    if self.is_boundary(i, d) {
                        visited.insert((i, d), ());
                        let s = &self.field.spans[i];
                        let (x, y) = match d {
                            0 => (s.cx, s.cy + 1),
                            1 => (s.cx + 1, s.cy + 1),
                            2 => (s.cx + 1, s.cy),
                            _ => (s.cx, s.cy),
                        };
                        corners.push(Corner {
                            x,
                            y,
                            floor: self.corner_floor(i, d),
                            across: self.across(i, d),
                        });
                        d = (d + 1) % 4;
                    } else {
                        let Some(j) = self.field.spans[i].links[d] else {
                            break;
                        };
                        i = j;
                        d = (d + 3) % 4;
                    }
                    if i == start && d == d0 {
                        break;
                    }
                }
                if corners.len() >= 3 {
                    loops.push(corners);
                }
            }
        }
        loops
    }
}

/// Twice the signed area of a corner loop (positive anticlockwise seen from above).
fn loop_area(corners: &[Corner]) -> i64 {
    let n = corners.len();
    (0..n)
        .map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % n]);
            a.x as i64 * b.y as i64 - b.x as i64 * a.y as i64
        })
        .sum()
}

/// Simplifies a raw contour: keeps the corners where what lies across changes,
/// then adds back the corner furthest from each wall segment while it is more
/// than `max_error` cells away.
fn simplify(raw: &[Corner], max_error: f64) -> Vec<usize> {
    let n = raw.len();
    let mut kept: Vec<usize> = (0..n)
        .filter(|&i| raw[i].across != raw[(i + 1) % n].across)
        .collect();
    if kept.is_empty() {
        // An island: start from its lower-left and upper-right corners.
        let mut ll = 0;
        let mut ur = 0;
        for i in 0..n {
            let (p, l, u) = (raw[i], raw[ll], raw[ur]);
            if p.x < l.x || (p.x == l.x && p.y < l.y) {
                ll = i;
            }
            if p.x > u.x || (p.x == u.x && p.y > u.y) {
                ur = i;
            }
        }
        kept = vec![ll, ur];
        kept.sort_unstable();
        kept.dedup();
    }
    let limit = max_error * max_error;
    let mut i = 0;
    while i < kept.len() {
        let ai = kept[i];
        let bi = kept[(i + 1) % kept.len()];
        let (a, b) = (raw[ai], raw[bi]);
        // Walk the raw corners between them in a direction that depends only on
        // the two ends, so a segment shared by two contours splits the same way.
        let (forward, start, end) = if b.x > a.x || (b.x == a.x && b.y > a.y) {
            (true, (ai + 1) % n, bi)
        } else {
            (false, (bi + n - 1) % n, ai)
        };
        let (pa, pb) = if forward { (a, b) } else { (b, a) };
        let mut best = None;
        let mut best_d = 0.0;
        if raw[(ai + 1) % n].across == Across::Wall {
            let mut c = start;
            while c != end {
                let d = dist_to_segment(raw[c], pa, pb);
                if d > best_d {
                    best_d = d;
                    best = Some(c);
                }
                c = if forward {
                    (c + 1) % n
                } else {
                    (c + n - 1) % n
                };
            }
        }
        match best {
            Some(c) if best_d > limit && kept.len() < n => kept.insert(i + 1, c),
            _ => i += 1,
        }
    }
    kept
}

/// Squared distance, in cells, from a corner to a segment.
fn dist_to_segment(p: Corner, a: Corner, b: Corner) -> f64 {
    let (px, py) = (p.x as f64, p.y as f64);
    let (ax, ay) = (a.x as f64, a.y as f64);
    let (dx, dy) = (b.x as f64 - ax, b.y as f64 - ay);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (ex, ey) = (ax + t * dx - px, ay + t * dy - py);
    ex * ex + ey * ey
}

// ---- polygons ----------------------------------------------------------------

fn cross2(o: Vector, a: Vector, b: Vector) -> f64 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// Whether `p` is inside or on triangle `abc` (anticlockwise).
fn in_triangle(p: Vector, a: Vector, b: Vector, c: Vector) -> bool {
    cross2(a, b, p) >= -1e-9 && cross2(b, c, p) >= -1e-9 && cross2(c, a, p) >= -1e-9
}

/// Cuts a simple anticlockwise polygon into triangles (indices into `verts`),
/// each time clipping the ear with the shortest new edge.
fn triangulate(verts: &[Vector]) -> Vec<[usize; 3]> {
    let mut ring: Vec<usize> = (0..verts.len()).collect();
    let mut tris = Vec::new();
    while ring.len() > 3 {
        let m = ring.len();
        let mut best: Option<(usize, f64)> = None;
        for k in 0..m {
            let (ia, ib, ic) = (ring[(k + m - 1) % m], ring[k], ring[(k + 1) % m]);
            let (a, b, c) = (verts[ia], verts[ib], verts[ic]);
            if cross2(a, b, c) <= 1e-9 {
                continue;
            }
            let blocked = ring.iter().any(|&o| {
                o != ia
                    && o != ib
                    && o != ic
                    && !verts[o].equals(a, 1e-9)
                    && !verts[o].equals(b, 1e-9)
                    && !verts[o].equals(c, 1e-9)
                    && in_triangle(verts[o], a, b, c)
            });
            if blocked {
                continue;
            }
            let len = (c - a).size_squared();
            if best.is_none_or(|(_, l)| len < l) {
                best = Some((k, len));
            }
        }
        let Some((k, _)) = best else {
            // Only flat corners are left (a sliver): drop one.
            match (0..m).find(|&k| {
                let (a, b, c) = (
                    verts[ring[(k + m - 1) % m]],
                    verts[ring[k]],
                    verts[ring[(k + 1) % m]],
                );
                cross2(a, b, c).abs() <= 1e-9
            }) {
                Some(k) => {
                    ring.remove(k);
                    continue;
                }
                None => break,
            }
        };
        tris.push([ring[(k + m - 1) % m], ring[k], ring[(k + 1) % m]]);
        ring.remove(k);
    }
    if ring.len() == 3 {
        let (a, b, c) = (verts[ring[0]], verts[ring[1]], verts[ring[2]]);
        if cross2(a, b, c) > 1e-9 {
            tris.push([ring[0], ring[1], ring[2]]);
        }
    }
    tris
}

/// Merges triangles into convex polygons of up to `max_verts` corners, each time
/// joining the pair that share the longest edge.
fn merge_polys(verts: &[Vector], mut polys: Vec<Vec<usize>>, max_verts: usize) -> Vec<Vec<usize>> {
    loop {
        let mut best: Option<(usize, usize, usize, usize, f64)> = None;
        for p in 0..polys.len() {
            for q in p + 1..polys.len() {
                let (a, b) = (&polys[p], &polys[q]);
                if a.len() + b.len() - 2 > max_verts {
                    continue;
                }
                for i in 0..a.len() {
                    let (u, v) = (a[i], a[(i + 1) % a.len()]);
                    let Some(j) = (0..b.len()).find(|&j| b[j] == v && b[(j + 1) % b.len()] == u)
                    else {
                        continue;
                    };
                    let merged = join(a, i, b, j);
                    if !convex(verts, &merged) {
                        continue;
                    }
                    let len = (verts[u] - verts[v]).size_squared();
                    if best.is_none_or(|(.., l)| len > l) {
                        best = Some((p, q, i, j, len));
                    }
                }
            }
        }
        let Some((p, q, i, j, _)) = best else {
            return polys;
        };
        let merged = join(&polys[p], i, &polys[q], j);
        polys[p] = merged;
        polys.remove(q);
    }
}

/// Joins polygon `a` (sharing its edge `i`) and `b` (sharing its edge `j`).
fn join(a: &[usize], i: usize, b: &[usize], j: usize) -> Vec<usize> {
    let mut out = Vec::with_capacity(a.len() + b.len() - 2);
    for k in 0..a.len() - 1 {
        out.push(a[(i + 1 + k) % a.len()]);
    }
    for k in 0..b.len() - 1 {
        out.push(b[(j + 1 + k) % b.len()]);
    }
    out
}

fn convex(verts: &[Vector], poly: &[usize]) -> bool {
    let n = poly.len();
    (0..n).all(|k| {
        cross2(
            verts[poly[(k + n - 1) % n]],
            verts[poly[k]],
            verts[poly[(k + 1) % n]],
        ) > 1e-9
    })
}

// ---- building ----------------------------------------------------------------

impl NavMesh {
    /// Builds a mesh over the box `min`..`max` from collision triangles.
    pub fn build(
        settings: &NavMeshSettings,
        min: Vector,
        max: Vector,
        tris: &[Triangle],
    ) -> NavMesh {
        let cs = settings.cell_size;
        let ch = settings.cell_height;
        let height = settings.walkable_height();
        let climb = settings.walkable_climb();
        // The mesh covers the cells the bounds touch, but the geometry is taken
        // from a border of cells round them too, so its edge there is not eroded
        // (UE 5.8.4 cuts the mesh off at the bounds: `nav_bounds.ues`).
        let (cx0, cy0) = ((min.x / cs).floor() as i32, (min.y / cs).floor() as i32);
        let (cx1, cy1) = (
            ((max.x / cs).ceil() as i32).max(cx0 + 1),
            ((max.y / cs).ceil() as i32).max(cy0 + 1),
        );
        let border = settings.walkable_radius() + 3;
        let ox = cx0 - border;
        let oy = cy0 - border;
        let w = cx1 - cx0 + 2 * border;
        let h = cy1 - cy0 + 2 * border;
        let (lo, hi) = (
            Vector::new(ox as f64 * cs, oy as f64 * cs, min.z),
            Vector::new((ox + w) as f64 * cs, (oy + h) as f64 * cs, max.z),
        );
        let mut hf = Heightfield {
            ox,
            oy,
            w,
            h,
            bz: min.z,
            max_height: ((max.z - min.z) / ch).ceil() as i32,
            cols: vec![Vec::new(); (w * h) as usize],
        };
        for tri in tris {
            let mut poly = tri.to_vec();
            for (axis, low, high) in [(0, lo.x, hi.x), (1, lo.y, hi.y)] {
                poly = divide(&poly, axis, low).1;
                if poly.len() < 3 {
                    break;
                }
                poly = divide(&poly, axis, high).0;
                if poly.len() < 3 {
                    break;
                }
            }
            if poly.len() < 3 {
                continue;
            }
            for k in 1..poly.len() - 1 {
                let piece = [poly[0], poly[k], poly[k + 1]];
                // Keep the original winding's slope.
                let n0 = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
                let n1 = (piece[1] - piece[0]).cross(piece[2] - piece[0]);
                let piece = if n0.dot(n1) < 0.0 {
                    [piece[0], piece[2], piece[1]]
                } else {
                    piece
                };
                rasterize(&mut hf, settings, &piece);
            }
        }
        filter_low_hanging_obstacles(&mut hf, climb);
        filter_ledges(&mut hf, height, climb);
        filter_low_height(&mut hf, height);
        let mut field = open_spans(&hf, height, climb);
        erode(&mut field, &hf, settings.walkable_radius());
        let inside: Vec<bool> = field
            .spans
            .iter()
            .map(|s| s.cx >= cx0 && s.cx < cx1 && s.cy >= cy0 && s.cy < cy1)
            .collect();
        retain(&mut field, &inside);
        let tile_cells = settings.tile_cells();
        assign_regions(&mut field, tile_cells);

        let to_world = |c: &Corner| {
            Vector::new(
                c.x as f64 * cs,
                c.y as f64 * cs,
                hf.bz + (c.floor + 1) as f64 * ch,
            )
        };
        let mut region_members: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, s) in field.spans.iter().enumerate() {
            region_members.entry(s.region).or_default().push(i);
        }
        let mut ids: Vec<usize> = region_members.keys().copied().collect();
        ids.sort_unstable();
        let regions = Regions {
            field: &field,
            tile_cells,
        };
        let mut polys = Vec::new();
        for id in ids {
            let members = &region_members[&id];
            let tile = regions.tile_of(&field.spans[members[0]]);
            for raw in regions.loops(members) {
                if loop_area(&raw) >= 0 {
                    continue;
                }
                let kept = simplify(&raw, settings.max_simplification_error);
                // Anticlockwise, without repeated points.
                let mut verts: Vec<Vector> =
                    kept.iter().rev().map(|&k| to_world(&raw[k])).collect();
                verts.dedup_by(|a, b| a.x == b.x && a.y == b.y);
                while verts.len() > 1
                    && verts[0].x == verts[verts.len() - 1].x
                    && verts[0].y == verts[verts.len() - 1].y
                {
                    verts.pop();
                }
                if verts.len() < 3 {
                    continue;
                }
                let tris = triangulate(&verts);
                let merged = merge_polys(&verts, tris.iter().map(|t| t.to_vec()).collect(), 6);
                for p in merged {
                    polys.push(NavPoly {
                        verts: p.iter().map(|&k| verts[k]).collect(),
                        tile,
                        links: Vec::new(),
                    });
                }
            }
        }
        polys.sort_by_key(|p| (p.tile.1, p.tile.0));
        let mut mesh = NavMesh {
            settings: settings.clone(),
            polys,
        };
        mesh.connect();
        mesh
    }

    /// Joins polygons whose edges overlap, in the same tile or neighbouring ones.
    fn connect(&mut self) {
        let mut by_tile: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, p) in self.polys.iter().enumerate() {
            by_tile.entry(p.tile).or_default().push(i);
        }
        let step = self.settings.max_step_height + self.settings.cell_height;
        let mut links = vec![Vec::new(); self.polys.len()];
        for (i, p) in self.polys.iter().enumerate() {
            let (tx, ty) = p.tile;
            let candidates: Vec<usize> = [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)]
                .iter()
                .filter_map(|(dx, dy)| by_tile.get(&(tx + dx, ty + dy)))
                .flatten()
                .copied()
                .filter(|&j| j != i)
                .collect();
            let n = p.verts.len();
            for e in 0..n {
                let (a, b) = (p.verts[e], p.verts[(e + 1) % n]);
                let ab = b - a;
                let len2 = ab.x * ab.x + ab.y * ab.y;
                if len2 <= 0.0 {
                    continue;
                }
                for &j in &candidates {
                    let q = &self.polys[j];
                    let m = q.verts.len();
                    for f in 0..m {
                        let (c, d) = (q.verts[f], q.verts[(f + 1) % m]);
                        let tol = 1e-3 * len2.sqrt();
                        if cross2(a, b, c).abs() > tol || cross2(a, b, d).abs() > tol {
                            continue;
                        }
                        let cd = d - c;
                        if ab.x * cd.x + ab.y * cd.y >= 0.0 {
                            continue;
                        }
                        let t = |p: Vector| ((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len2;
                        let (tc, td) = (t(c), t(d));
                        let lo = tc.min(td).max(0.0);
                        let hi = tc.max(td).min(1.0);
                        if (hi - lo) * len2.sqrt() < 0.5 {
                            continue;
                        }
                        let pa = a + ab * lo;
                        let pb = a + ab * hi;
                        let other = |p: Vector| {
                            let s = ((p.x - c.x) * cd.x + (p.y - c.y) * cd.y)
                                / (cd.x * cd.x + cd.y * cd.y);
                            c.z + (d.z - c.z) * s.clamp(0.0, 1.0)
                        };
                        if (other(pa) - pa.z).abs() > step || (other(pb) - pb.z).abs() > step {
                            continue;
                        }
                        links[i].push(Link {
                            to: j,
                            a: pa,
                            b: pb,
                        });
                    }
                }
            }
        }
        for (p, l) in self.polys.iter_mut().zip(links) {
            p.links = l;
        }
    }

    /// Whether the mesh has no polygons.
    pub fn is_empty(&self) -> bool {
        self.polys.is_empty()
    }

    // ---- queries -------------------------------------------------------------

    /// The mesh height under `(x, y)` on a polygon (its corners' plane, piece by piece).
    fn height_on(&self, poly: usize, x: f64, y: f64) -> f64 {
        let v = &self.polys[poly].verts;
        let p = Vector::new(x, y, 0.0);
        for k in 1..v.len() - 1 {
            let (a, b, c) = (v[0], v[k], v[k + 1]);
            if in_triangle(p, a, b, c) {
                let area = cross2(a, b, c);
                if area.abs() < 1e-12 {
                    continue;
                }
                let wa = cross2(b, c, p) / area;
                let wb = cross2(c, a, p) / area;
                return a.z * wa + b.z * wb + c.z * (1.0 - wa - wb);
            }
        }
        v.iter().map(|p| p.z).sum::<f64>() / v.len() as f64
    }

    fn inside(&self, poly: usize, p: Vector) -> bool {
        let v = &self.polys[poly].verts;
        let n = v.len();
        (0..n).all(|k| cross2(v[k], v[(k + 1) % n], p) >= -1e-9)
    }

    /// The point of a polygon nearest `p` (horizontally), on its surface, and
    /// whether `p` is over the polygon.
    fn closest_point(&self, poly: usize, p: Vector) -> (Vector, bool) {
        if self.inside(poly, p) {
            return (Vector::new(p.x, p.y, self.height_on(poly, p.x, p.y)), true);
        }
        let v = &self.polys[poly].verts;
        let n = v.len();
        let mut best = (v[0], f64::INFINITY);
        for k in 0..n {
            let (a, b) = (v[k], v[(k + 1) % n]);
            let ab = b - a;
            let len2 = ab.x * ab.x + ab.y * ab.y;
            let t = if len2 > 0.0 {
                (((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = a + ab * t;
            let d = (q.x - p.x).powi(2) + (q.y - p.y).powi(2);
            if d < best.1 {
                best = (q, d);
            }
        }
        (best.0, false)
    }

    /// The polygon nearest `p` within the query extent, and the point on it
    /// nearest `p` (`ProjectPointToNavigation`).
    pub fn find_nearest(&self, p: Vector) -> Option<(usize, Vector)> {
        let e = self.settings.query_extent;
        let climb = self.settings.walkable_climb() as f64 * self.settings.cell_height;
        let mut best: Option<(usize, Vector, f64)> = None;
        for (i, poly) in self.polys.iter().enumerate() {
            let (lo, hi) = poly.verts.iter().fold(
                (
                    Vector::new(f64::MAX, f64::MAX, f64::MAX),
                    Vector::new(f64::MIN, f64::MIN, f64::MIN),
                ),
                |(lo, hi), v| {
                    (
                        Vector::new(lo.x.min(v.x), lo.y.min(v.y), lo.z.min(v.z)),
                        Vector::new(hi.x.max(v.x), hi.y.max(v.y), hi.z.max(v.z)),
                    )
                },
            );
            if p.x + e.x < lo.x || p.x - e.x > hi.x || p.y + e.y < lo.y || p.y - e.y > hi.y {
                continue;
            }
            if p.z + e.z < lo.z || p.z - e.z > hi.z {
                continue;
            }
            let (q, over) = self.closest_point(i, p);
            let d = if over {
                let dz = (q.z - p.z).abs() - climb;
                if dz > 0.0 {
                    dz * dz
                } else {
                    0.0
                }
            } else {
                (q - p).size_squared()
            };
            // Polygons are in tile order (by rows, then columns): of equally
            // near ones, the last is taken (UE 5.8.4 puts a point on a tile
            // border in the tile above or right of it: `nav_actor.ues`).
            if best.as_ref().is_none_or(|b| d <= b.2) {
                best = Some((i, q, d));
            }
        }
        best.map(|(i, q, _)| (i, q))
    }

    /// A path from `start` to `end`, both looked for on the mesh within the query
    /// extent. `None` if either is off the mesh, or the goal cannot be reached
    /// and `allow_partial` is false.
    pub fn find_path(&self, start: Vector, end: Vector, allow_partial: bool) -> Option<NavPath> {
        let (sp, start_pt) = self.find_nearest(start)?;
        let (ep, end_pt) = self.find_nearest(end)?;
        let (corridor, reached) = self.search(sp, start_pt, ep, end_pt);
        if !reached && !allow_partial {
            return None;
        }
        let last = *corridor.last()?;
        let goal = if reached {
            end_pt
        } else {
            self.closest_point(last, end_pt).0
        };
        Some(NavPath {
            points: self.straighten(&corridor, start_pt, goal),
            partial: !reached,
        })
    }

    /// A* over polygons, each entered at the middle of the edge it is entered by.
    /// Returns the corridor of polygons to the goal, or to the polygon found
    /// nearest it, and whether the goal was reached.
    fn search(&self, sp: usize, start: Vector, ep: usize, end: Vector) -> (Vec<usize>, bool) {
        const H_SCALE: f64 = 0.999;
        struct Node {
            pos: Vector,
            cost: f64,
            total: f64,
            parent: Option<usize>,
            closed: bool,
        }
        #[derive(PartialEq)]
        struct Entry(f64, u64, usize);
        impl Eq for Entry {}
        impl PartialOrd for Entry {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for Entry {
            fn cmp(&self, other: &Self) -> Ordering {
                other
                    .0
                    .partial_cmp(&self.0)
                    .unwrap_or(Ordering::Equal)
                    .then(other.1.cmp(&self.1))
            }
        }
        if sp == ep {
            return (vec![sp], true);
        }
        let mut nodes: HashMap<usize, Node> = HashMap::new();
        let mut open = BinaryHeap::new();
        let mut seq = 0u64;
        let h0 = Vector::dist(start, end) * H_SCALE;
        nodes.insert(
            sp,
            Node {
                pos: start,
                cost: 0.0,
                total: h0,
                parent: None,
                closed: false,
            },
        );
        open.push(Entry(h0, seq, sp));
        let (mut best, mut best_h) = (sp, h0);
        let mut reached = false;
        while let Some(Entry(total, _, cur)) = open.pop() {
            let node = &nodes[&cur];
            if node.closed || total > node.total {
                continue;
            }
            if cur == ep {
                reached = true;
                best = ep;
                break;
            }
            let (pos, cost, parent) = (node.pos, node.cost, node.parent);
            nodes.get_mut(&cur).expect("open node").closed = true;
            for link in &self.polys[cur].links {
                let nb = link.to;
                if Some(nb) == parent {
                    continue;
                }
                // Each way in is costed at the middle of its own edge.
                let npos = (link.a + link.b) * 0.5;
                let (ncost, heuristic) = if nb == ep {
                    (
                        cost + Vector::dist(pos, npos) + Vector::dist(npos, end),
                        0.0,
                    )
                } else {
                    (
                        cost + Vector::dist(pos, npos),
                        Vector::dist(npos, end) * H_SCALE,
                    )
                };
                let ntotal = ncost + heuristic;
                if let Some(n) = nodes.get(&nb) {
                    if ntotal >= n.total {
                        continue;
                    }
                }
                nodes.insert(
                    nb,
                    Node {
                        pos: npos,
                        cost: ncost,
                        total: ntotal,
                        parent: Some(cur),
                        closed: false,
                    },
                );
                seq += 1;
                open.push(Entry(ntotal, seq, nb));
                if heuristic < best_h {
                    best_h = heuristic;
                    best = nb;
                }
            }
        }
        let mut corridor = vec![best];
        let mut at = best;
        while let Some(p) = nodes.get(&at).and_then(|n| n.parent) {
            corridor.push(p);
            at = p;
        }
        corridor.reverse();
        (corridor, reached)
    }

    /// Pulls a path straight through a corridor of polygons (the funnel algorithm).
    fn straighten(&self, corridor: &[usize], start: Vector, end: Vector) -> Vec<Vector> {
        // Each portal as (left, right) for an agent passing through it.
        let mut portals = vec![(start, start)];
        for w in corridor.windows(2) {
            if let Some(link) = self.polys[w[0]].links.iter().find(|l| l.to == w[1]) {
                portals.push((link.b, link.a));
            }
        }
        portals.push((end, end));
        let mut points = vec![start];
        let (mut apex, mut left, mut right) = (start, start, start);
        let (mut left_i, mut right_i) = (0, 0);
        let same = |a: Vector, b: Vector| (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6;
        let mut i = 1;
        while i < portals.len() {
            let (l, r) = portals[i];
            if cross2(apex, right, r) >= 0.0 {
                if same(apex, right) || cross2(apex, left, r) < 0.0 {
                    right = r;
                    right_i = i;
                } else {
                    apex = left;
                    let apex_i = left_i;
                    if !same(*points.last().expect("start"), apex) {
                        points.push(apex);
                    }
                    (left, right, left_i, right_i) = (apex, apex, apex_i, apex_i);
                    i = apex_i + 1;
                    continue;
                }
            }
            if cross2(apex, left, l) <= 0.0 {
                if same(apex, left) || cross2(apex, right, l) > 0.0 {
                    left = l;
                    left_i = i;
                } else {
                    apex = right;
                    let apex_i = right_i;
                    if !same(*points.last().expect("start"), apex) {
                        points.push(apex);
                    }
                    (left, right, left_i, right_i) = (apex, apex, apex_i, apex_i);
                    i = apex_i + 1;
                    continue;
                }
            }
            i += 1;
        }
        if !same(*points.last().expect("start"), end) || points.len() == 1 {
            points.push(end);
        }
        // A corner the path runs straight through, seen from above (where it
        // crosses onto a slope), is not a turn.
        let mut k = 1;
        while k + 1 < points.len() {
            let (a, p, b) = (points[k - 1], points[k], points[k + 1]);
            let ab = Vector::new(b.x - a.x, b.y - a.y, 0.0);
            let ap = Vector::new(p.x - a.x, p.y - a.y, 0.0);
            if cross2(a, p, b).abs() <= 1e-6 * ab.size().max(1.0) && ap.dot(ab) > 0.0 {
                points.remove(k);
            } else {
                k += 1;
            }
        }
        points
    }

    /// Every polygon's corners, one line each, by tile (for comparing with the
    /// recorder's dump of a UE navmesh).
    pub fn describe(&self) -> Vec<String> {
        self.polys
            .iter()
            .map(|p| {
                let corners: Vec<String> = p
                    .verts
                    .iter()
                    .map(|v| format!("{},{},{}", round(v.x), round(v.y), round(v.z)))
                    .collect();
                format!("tile {},{} poly {}", p.tile.0, p.tile.1, corners.join(" "))
            })
            .collect()
    }
}

/// A world's navigation: the bounds and settings of its navmesh
/// (`ANavMeshBoundsVolume`, `ARecastNavMesh`), and the mesh once built.
#[derive(Clone, Debug)]
pub(crate) struct Navigation {
    pub settings: NavMeshSettings,
    pub min: Vector,
    pub max: Vector,
    pub mesh: Option<Arc<NavMesh>>,
}

impl World {
    /// Gives the world a navmesh over the box `min`..`max`, built from its static
    /// collision when a path or the mesh is first asked for, and not rebuilt
    /// after that (scene files do not save it).
    pub fn set_navmesh(&mut self, settings: NavMeshSettings, min: Vector, max: Vector) {
        self.navigation = Some(Navigation {
            settings,
            min: Vector::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z)),
            max: Vector::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z)),
            mesh: None,
        });
    }

    /// The world's navmesh, built now if it has not been yet; `None` without a
    /// `set_navmesh`.
    pub fn navmesh(&mut self) -> Option<Arc<NavMesh>> {
        let nav = self.navigation.as_ref()?;
        if let Some(mesh) = &nav.mesh {
            return Some(mesh.clone());
        }
        let (settings, min, max) = (nav.settings.clone(), nav.min, nav.max);
        let tris = self.static_collision();
        let mesh = Arc::new(NavMesh::build(&settings, min, max, &tris));
        if let Some(nav) = &mut self.navigation {
            nav.mesh = Some(mesh.clone());
        }
        Some(mesh)
    }

    /// The triangles of every blocking shape that can shape the navmesh: those of
    /// actors that are not characters or simulated bodies (a character's capsule
    /// does not affect navigation in UE 5.8.4, and an overlapping shape does not
    /// either: `nav_actor_goal.ues`).
    fn static_collision(&self) -> Vec<Triangle> {
        let mut tris = Vec::new();
        for id in self.actor_ids() {
            if self.component::<CharacterMovementComponent>(id).is_some()
                || self.component::<RigidBodyComponent>(id).is_some()
            {
                continue;
            }
            for (shape, placed) in self.shapes(id) {
                if shape.response != CollisionResponse::Block {
                    continue;
                }
                if let Some(t) = placed {
                    tris.extend(shape_triangles(&shape.shape, &t));
                }
            }
        }
        tris
    }
}

fn round(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    format!("{}", r + 0.0)
}

/// Assigns each open span a region: connected spans of one tile, split until no
/// region surrounds a hole.
fn assign_regions(field: &mut OpenField, tile_cells: i32) {
    let tile = |s: &Open| (s.cx.div_euclid(tile_cells), s.cy.div_euclid(tile_cells));
    // Spans are flooded by tile and by a "band" key a split can change.
    let mut band = vec![0i32; field.spans.len()];
    let mut next = 0usize;
    let flood = |field: &mut OpenField, band: &[i32], members: &[usize], next: &mut usize| {
        let set: HashMap<usize, ()> = members.iter().map(|&m| (m, ())).collect();
        for &m in members {
            field.spans[m].region = NO_REGION;
        }
        let mut made = Vec::new();
        for &m in members {
            if field.spans[m].region != NO_REGION {
                continue;
            }
            let id = *next;
            *next += 1;
            made.push(id);
            field.spans[m].region = id;
            let mut stack = vec![m];
            while let Some(i) = stack.pop() {
                for d in 0..4 {
                    let Some(j) = field.spans[i].links[d] else {
                        continue;
                    };
                    if set.contains_key(&j)
                        && field.spans[j].region == NO_REGION
                        && tile(&field.spans[j]) == tile(&field.spans[i])
                        && band[j] == band[i]
                    {
                        field.spans[j].region = id;
                        stack.push(j);
                    }
                }
            }
        }
        made
    };
    let all: Vec<usize> = (0..field.spans.len()).collect();
    let mut pending = flood(field, &band, &all, &mut next);
    let mut splits = 0;
    while let Some(id) = pending.pop() {
        let members: Vec<usize> = (0..field.spans.len())
            .filter(|&i| field.spans[i].region == id)
            .collect();
        if members.is_empty() {
            continue;
        }
        let regions = Regions { field, tile_cells };
        let hole = regions
            .loops(&members)
            .into_iter()
            .find(|l| loop_area(l) > 0);
        let Some(hole) = hole else {
            continue;
        };
        splits += 1;
        if splits > 100_000 {
            break;
        }
        let ymin = hole.iter().map(|c| c.y).min().unwrap_or(0);
        let ymax = hole.iter().map(|c| c.y).max().unwrap_or(0);
        let split = ymin + (ymax - ymin) / 2;
        let fresh = band.iter().copied().max().unwrap_or(0) + 1;
        for &m in &members {
            if field.spans[m].cy >= split {
                band[m] = fresh;
            }
        }
        pending.extend(flood(field, &band, &members, &mut next));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unrealrs_core::Rotator;

    fn floor(half: f64) -> Vec<Triangle> {
        shape_triangles(
            &Shape::Box {
                half_extent: Vector::new(half, half, 10.0),
            },
            &Transform::from_location(Vector::new(0.0, 0.0, -10.0)),
        )
    }

    fn block(at: Vector, half: Vector, yaw: f64) -> Vec<Triangle> {
        shape_triangles(
            &Shape::Box { half_extent: half },
            &Transform::new(Rotator::new(0.0, yaw, 0.0), at, Vector::ONE),
        )
    }

    fn settings() -> NavMeshSettings {
        NavMeshSettings {
            agent_radius: 34.0,
            agent_height: 176.0,
            ..NavMeshSettings::default()
        }
    }

    fn build(tris: &[Triangle], half: f64) -> NavMesh {
        NavMesh::build(
            &settings(),
            Vector::new(-half, -half, -100.0),
            Vector::new(half, half, 600.0),
            tris,
        )
    }

    #[test]
    fn settings_derive_cells_as_recast_style_meshes_do() {
        let s = settings();
        assert_eq!(s.walkable_radius(), 2);
        assert_eq!(s.walkable_height(), 18);
        assert_eq!(s.walkable_climb(), 3);
        assert_eq!(s.tile_cells(), 52);
        let mut t = NavMeshSettings::default();
        assert!(t.set("AgentRadius", 50.0) && t.agent_radius == 50.0);
        assert!(!t.set("CellSize", 0.0));
        assert!(!t.set("Nonsense", 1.0));
    }

    #[test]
    fn open_floor_is_one_square_per_tile_inset_by_the_agent_radius() {
        // UE 5.8.4 (nav_open.ues with a 2000 cm floor): one polygon per 988 cm
        // tile, the outer edge 2 cells (38 cm) plus the cut-off partial cell in.
        let mesh = build(&floor(2000.0), 2000.0);
        assert_eq!(mesh.polys.len(), 16);
        let xs: Vec<f64> = mesh
            .polys
            .iter()
            .flat_map(|p| p.verts.iter().map(|v| v.x))
            .collect();
        let max = xs.iter().copied().fold(f64::MIN, f64::max);
        let min = xs.iter().copied().fold(f64::MAX, f64::min);
        assert_eq!((min, max), (-1957.0, 1957.0));
        assert!(mesh
            .polys
            .iter()
            .all(|p| p.verts.iter().all(|v| v.z == 10.0)));
        assert!(mesh.polys.iter().all(|p| p.verts.len() == 4));
    }

    #[test]
    fn bounds_inside_the_floor_cut_the_mesh_off_without_insetting_it() {
        // UE 5.8.4 (nav_bounds.ues): bounds at 1500 end the mesh at 1501, the edge
        // of the cells they touch; a goal 29 cm past that is still found.
        let mesh = build(&floor(2000.0), 1500.0);
        let xs: Vec<f64> = mesh
            .polys
            .iter()
            .flat_map(|p| p.verts.iter().map(|v| v.x))
            .collect();
        assert_eq!(xs.iter().copied().fold(f64::MIN, f64::max), 1501.0);
        assert_eq!(xs.iter().copied().fold(f64::MAX, f64::min), -1501.0);
        let path = mesh
            .find_path(
                Vector::new(0.0, -500.0, 0.0),
                Vector::new(1530.0, -500.0, 0.0),
                false,
            )
            .expect("path");
        assert_eq!(
            path.points.last().map(|p| (p.x, p.y)),
            Some((1501.0, -500.0))
        );
    }

    #[test]
    fn a_box_is_cut_out_and_its_top_is_walkable() {
        let mut tris = floor(2000.0);
        tris.extend(block(
            Vector::new(0.0, -1200.0, 100.0),
            Vector::new(100.0, 100.0, 100.0),
            0.0,
        ));
        let mesh = build(&tris, 2000.0);
        // Nowhere on the floor within 52 cm of the box's sides (2 eroded cells
        // plus the cell the side is in) ...
        let floor_hit = mesh.find_nearest(Vector::new(-130.0, -1200.0, 10.0));
        assert!(floor_hit.is_none_or(|(_, q)| q.x <= -152.0 + 1e-6 || q.z > 100.0));
        // ... but the top, at 210 (one cell above the surface), is mesh.
        let (_, top) = mesh
            .find_nearest(Vector::new(-20.0, -1200.0, 205.0))
            .expect("top");
        assert_eq!(top.z, 210.0);
        // The corners UE 5.8.4 turns round (nav_box.ues `C`).
        let path = mesh
            .find_path(
                Vector::new(-700.0, -1250.0, 2.15),
                Vector::new(700.0, -1150.0, 0.0),
                true,
            )
            .expect("path");
        assert!(!path.partial);
        assert_eq!(
            path.points.first().map(|p| (p.x, p.y)),
            Some((-700.0, -1250.0))
        );
        assert_eq!(
            path.points.last().map(|p| (p.x, p.y)),
            Some((700.0, -1150.0))
        );
        // Round one side of the box, 52 cm off it, through the tile border on x = 0.
        let side = path.points[2];
        assert_eq!(side.x, 0.0, "{:?}", path.points);
        assert!(side.y == -1349.0 || side.y == -1045.0, "{:?}", path.points);
    }

    #[test]
    fn a_path_round_a_wall_keeps_to_the_mesh_and_turns_at_its_corners() {
        let mut tris = floor(1000.0);
        tris.extend(block(
            Vector::new(0.0, 0.0, 100.0),
            Vector::new(20.0, 400.0, 100.0),
            0.0,
        ));
        let mesh = build(&tris, 1000.0);
        let path = mesh
            .find_path(
                Vector::new(-300.0, 0.0, 0.0),
                Vector::new(300.0, 0.0, 0.0),
                false,
            )
            .expect("path");
        assert!(path.points.len() >= 3, "{:?}", path.points);
        // Every turn is beyond the wall's end, plus the agent radius.
        for p in &path.points[1..path.points.len() - 1] {
            assert!(p.y.abs() >= 400.0 + 34.0 - 20.0, "{p:?}");
        }
        // Each leg stays on the mesh.
        for w in path.points.windows(2) {
            for k in 0..=20 {
                let p = w[0] + (w[1] - w[0]) * (k as f64 / 20.0);
                assert!(
                    mesh.polys
                        .iter()
                        .enumerate()
                        .any(|(i, _)| mesh.inside(i, p)),
                    "{p:?}"
                );
            }
        }
    }

    #[test]
    fn an_unreachable_goal_gives_a_partial_path_or_none() {
        let mut tris = floor(1000.0);
        // A 200 cm platform with no way up.
        tris.extend(block(
            Vector::new(500.0, 0.0, 100.0),
            Vector::new(150.0, 150.0, 100.0),
            0.0,
        ));
        let mesh = build(&tris, 1000.0);
        let goal = Vector::new(500.0, 0.0, 200.0);
        assert!(mesh
            .find_path(Vector::new(-500.0, 0.0, 0.0), goal, false)
            .is_none());
        let path = mesh
            .find_path(Vector::new(-500.0, 0.0, 0.0), goal, true)
            .expect("partial");
        assert!(path.partial);
        let end = path.points[path.points.len() - 1];
        assert!(end.z < 50.0 && (end.x - 500.0).abs() < 300.0, "{end:?}");
        // Far off the mesh: nothing to find.
        assert!(mesh
            .find_path(
                Vector::new(-500.0, 0.0, 0.0),
                Vector::new(5000.0, 0.0, 0.0),
                true
            )
            .is_none());
        assert!(mesh
            .find_path(
                Vector::new(-500.0, 0.0, 0.0),
                Vector::new(-500.0, 0.0, 300.0),
                true
            )
            .is_none());
    }

    #[test]
    fn steps_within_the_step_height_join_and_higher_ones_do_not() {
        let mut tris = floor(1000.0);
        tris.extend(block(
            Vector::new(300.0, 300.0, 12.5),
            Vector::new(150.0, 150.0, 12.5),
            0.0,
        ));
        tris.extend(block(
            Vector::new(300.0, -300.0, 25.0),
            Vector::new(150.0, 150.0, 25.0),
            0.0,
        ));
        let mesh = build(&tris, 1000.0);
        let low = mesh
            .find_path(
                Vector::new(-500.0, 300.0, 0.0),
                Vector::new(300.0, 300.0, 25.0),
                false,
            )
            .expect("onto the 25 cm step");
        assert!(!low.partial);
        assert!(mesh
            .find_path(
                Vector::new(-500.0, -300.0, 0.0),
                Vector::new(300.0, -300.0, 50.0),
                false
            )
            .is_none());
    }

    #[test]
    fn a_ramp_is_walkable_and_a_steep_one_is_not() {
        let mut tris = floor(1000.0);
        let slope = |deg: f64, y: f64| {
            let len = 200.0 / deg.to_radians().sin();
            let centre = Vector::new(
                -200.0 / deg.to_radians().tan() / 2.0 + 10.0 * deg.to_radians().sin(),
                y,
                100.0 - 10.0 * deg.to_radians().cos(),
            );
            shape_triangles(
                &Shape::Box {
                    half_extent: Vector::new(len / 2.0, 150.0, 10.0),
                },
                &Transform::new(Rotator::new(deg, 0.0, 0.0), centre, Vector::ONE),
            )
        };
        tris.extend(slope(18.4, 300.0));
        tris.extend(slope(50.0, -300.0));
        tris.extend(block(
            Vector::new(200.0, 0.0, 100.0),
            Vector::new(200.0, 600.0, 100.0),
            0.0,
        ));
        let mesh = build(&tris, 1000.0);
        assert!(mesh
            .find_path(
                Vector::new(-900.0, 300.0, 0.0),
                Vector::new(200.0, 300.0, 200.0),
                false
            )
            .is_some());
        let steep = mesh.find_path(
            Vector::new(-900.0, -300.0, 0.0),
            Vector::new(200.0, -300.0, 200.0),
            false,
        );
        // The top is reached by the gentle ramp instead, round the side.
        if let Some(path) = steep {
            assert!(path.points.iter().any(|p| p.y > 100.0), "{:?}", path.points);
        }
    }

    #[test]
    fn the_funnel_cuts_straight_across_open_tiles() {
        let mesh = build(&floor(2000.0), 2000.0);
        let path = mesh
            .find_path(
                Vector::new(-1000.0, -500.0, 0.0),
                Vector::new(800.0, 600.0, 0.0),
                false,
            )
            .expect("path");
        assert_eq!(path.points.len(), 2, "{:?}", path.points);
        assert_eq!(path.points[0], Vector::new(-1000.0, -500.0, 10.0));
    }

    #[test]
    fn simplification_keeps_corners_where_neighbours_change() {
        let c = |x, y, across| Corner {
            x,
            y,
            floor: 0,
            across,
        };
        // A square with one side on a tile border and a dent of one cell.
        let raw = [
            c(0, 4, Across::Wall),
            c(4, 4, Across::Wall),
            c(4, 0, Across::Border(2)),
            c(1, 0, Across::Wall),
            c(1, 1, Across::Wall),
            c(0, 1, Across::Wall),
        ];
        let kept = simplify(&raw, 1.3);
        assert!(kept.contains(&1) && kept.contains(&2), "{kept:?}");
        // The dent is less than 1.3 cells off the straight edge: dropped.
        assert!(!kept.contains(&4), "{kept:?}");
    }
}
