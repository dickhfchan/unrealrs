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
//!    spans `cell_height` thick, each topped at the cell height at or below the
//!    highest point of its surface. A span is walkable where the surface that
//!    tops it is no steeper than `max_slope`; a cell takes in its upper
//!    boundary, not its lower one, so a face exactly on a boundary marks the
//!    cell below it.
//! 2. Spans are filtered: an obstacle low enough to step onto becomes walkable, a
//!    walkable span next to a drop of more than `max_step_height` (or the end of
//!    the geometry) is a ledge and is not, nor is one without `agent_height` of room
//!    above it. Heights are compared in whole cells, the step rounded up.
//! 3. The open space above each walkable span is joined to its four neighbours
//!    where the agent can step between them, and the walkable area is eroded by
//!    `agent_radius` with a chamfer distance transform, so the mesh keeps the
//!    agent's centre that far from walls and edges.
//! 4. The area is cut into square tiles (`tile_size`, at a whole number of cells,
//!    from the world origin) and each tile into regions by a watershed: over the
//!    distance of each span from the edge of the tile's walkable area (the tile's
//!    own edge counting as one), regions start at the furthest spans and grow
//!    outwards level by level, spans visited from the last back; what no
//!    region reaches starts regions of its own, dropped where they reach the
//!    tile's edge; regions smaller than `merge_region_size` squared are merged
//!    into the smallest neighbour they meet along a single stretch of border,
//!    and islands smaller than `min_region_area` squared dropped. Each region's outline is traced along cell edges and
//!    simplified, keeping the points where it meets another region or tile and
//!    letting walls deviate by at most `max_simplification_error` cells; holes
//!    are joined to the outline, which is cut into triangles that are merged
//!    into convex polygons of up to six corners.
//! 5. Polygons are joined where their edges overlap, within a tile and across
//!    tile borders (across one, to the nearest 255th of the edge).
//!
//! When the static collision changes (an actor spawned, destroyed or moved),
//! the tiles it touched and touches are built again and used six frames later;
//! a path over them is then dropped and found again two frames after that, the
//! pawn going on as it was meanwhile. UE builds in the background, time-sliced,
//! so a larger change there takes longer and is applied tile by tile.
//!
//! Heights on a polygon are those of the triangles it is cut into by its
//! shortest diagonals (an even pair through the higher corner).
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
use crate::nav_areas::{
    AreaCosts, LinkDirection, NavLinkDef, NavModifier, DEFAULT_AREA, NULL_AREA,
};
use crate::physics::RigidBodyComponent;
use crate::world::{ActorId, World};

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
    /// `MinRegionArea`: the size (cm) below which an island of regions away
    /// from a tile's edge is dropped (as an area, this squared).
    pub min_region_area: f64,
    /// `MergeRegionSize`: the size (cm) below which a region is merged into a
    /// neighbour (as an area, this squared).
    pub merge_region_size: f64,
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
            min_region_area: 0.0,
            merge_region_size: 400.0,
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
            "MinRegionArea" if value >= 0.0 => &mut self.min_region_area,
            "MergeRegionSize" if value >= 0.0 => &mut self.merge_region_size,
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
        (self.max_step_height / self.cell_height - 1e-9).ceil() as i32
    }
    /// Cells the walkable area is eroded by.
    fn walkable_radius(&self) -> i32 {
        (self.agent_radius / self.cell_size - 1e-9).ceil() as i32
    }
    /// The region settings in cells.
    fn region_params(&self) -> RegionParams {
        let area = |size: f64| {
            let cells = size / self.cell_size;
            (cells * cells + 1e-9).floor() as usize
        };
        RegionParams {
            min_area: area(self.min_region_area),
            merge_area: area(self.merge_region_size),
        }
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
    /// Its navigation area (an index into the world's areas; 0 is the default).
    pub area: usize,
    links: Vec<Link>,
}

/// A simple navigation link joined to the mesh: its ends, moved onto the
/// polygons they are joined to.
#[derive(Clone, Debug, PartialEq)]
pub struct OffMeshLink {
    /// The link's left end and the polygon it joins there.
    pub start: Vector,
    pub start_poly: usize,
    /// Its right end and the polygon it joins there.
    pub end: Vector,
    pub end_poly: usize,
    /// Whether it may be crossed from right to left, and from left to right.
    pub backward: bool,
    pub forward: bool,
    pub area: usize,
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
    /// The tiles of the polygons the path crosses (a rebuild of any of them
    /// invalidates it).
    pub tiles: Vec<(i32, i32)>,
}

/// A built navigation mesh.
#[derive(Clone, Debug)]
pub struct NavMesh {
    pub settings: NavMeshSettings,
    pub polys: Vec<NavPoly>,
    /// The links joined to the mesh.
    pub links: Vec<OffMeshLink>,
    /// The links the mesh was built with, joined or not.
    link_defs: Vec<NavLinkDef>,
    /// Area names for [`NavMesh::describe`], by area index.
    pub area_names: Vec<String>,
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
        // A mesh's triangles face the way they are wound, not out of a centre.
        Shape::Mesh(mesh) => return mesh.placed(transform).tris.clone(),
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
        // A point within rounding of the line is on it (a face exactly on a
        // cell boundary marks the cells on both sides: `nav_unreachable.ues`).
        let snap = |d: f64| {
            if d.abs() <= 1e-9 * at.abs().max(1.0) {
                0.0
            } else {
                d
            }
        };
        let (di, dj) = (snap(coord(&pi) - at), snap(coord(&pj) - at));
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
    // A cell takes in its upper boundary, not its lower one (UE 5.8.4: a wall
    // face at x = 380, a multiple of the 19 cm cell, blocks the cell below it,
    // `nav_unreachable.ues`; one at y = 190 does not block the cell above it,
    // `nav_corridor.ues`).
    let x0 = (((min_x / cs - 1e-9).ceil() as i32) - 1).max(hf.ox);
    let x1 = (((max_x / cs - 1e-9).ceil() as i32) - 1).min(hf.ox + hf.w - 1);
    let y0 = (((min_y / cs - 1e-9).ceil() as i32) - 1).max(hf.oy);
    let y1 = (((max_y / cs - 1e-9).ceil() as i32) - 1).min(hf.oy + hf.h - 1);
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
            let smax = ((zmax - hf.bz) / ch + 1e-9).floor() as i32;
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
    /// The navigation area the span is marked with.
    area: usize,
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
                        area: DEFAULT_AREA,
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

/// Marks the walkable spans inside each modifier with its area, in order (a
/// later one wins); the null area removes them. A span is inside where its
/// cell overlaps the footprint (UE 5.8.4 marks every cell a 184 cm box
/// overlaps, out to 190 and 1197 cm: `nav_obstacles.ues`) and its floor is
/// between the modifier's bottom and top. Marking comes after erosion, so a
/// null area leaves a hole no wider than itself.
fn mark_areas(
    field: &mut OpenField,
    hf: &Heightfield,
    settings: &NavMeshSettings,
    modifiers: &[NavModifier],
) {
    if modifiers.is_empty() {
        return;
    }
    let (cs, ch) = (settings.cell_size, settings.cell_height);
    for m in modifiers {
        // A modifier marks as far round it as the agent's radius (UE 5.8.4:
        // a 150 cm obstacle box marks to 184 cm, `nav_obstacles.ues`, and a
        // 300 cm modifier volume to 334 cm, `nav_areas.ues`).
        let m = m.grown(settings.agent_radius);
        // An axis-aligned footprint marks every cell it overlaps, which is
        // where the cell's centre is inside it grown by half a cell; a turned
        // one only the cells whose centres are inside (fitted to `nav_areas.ues`).
        let cells = if m.axis_aligned() {
            m.squared(cs * 0.5)
        } else {
            m.clone()
        };
        for s in &mut field.spans {
            let (x, y) = ((s.cx as f64 + 0.5) * cs, (s.cy as f64 + 0.5) * cs);
            let z = hf.bz + (s.floor + 1) as f64 * ch;
            if z >= m.zmin && z <= m.zmax && cells.strictly_covers(x, y) {
                s.area = m.area;
            }
        }
    }
    let keep: Vec<bool> = field.spans.iter().map(|s| s.area != NULL_AREA).collect();
    if keep.iter().any(|k| !k) {
        retain(field, &keep);
    }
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
    /// Whether the edge ending here is simplified as a wall is: a wall, or
    /// the border of a region of another area.
    walled: bool,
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

    /// Whether an edge is a wall, or borders a span of another area (UE 5.8.4
    /// keeps the corners of an area as it keeps a wall's: `nav_obstacles.ues`).
    fn walled(&self, i: usize, d: usize) -> bool {
        let s = &self.field.spans[i];
        s.links[d].is_none_or(|j| {
            let n = &self.field.spans[j];
            n.area != s.area && self.tile_of(n) == self.tile_of(s)
        })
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
                            walled: self.walled(i, d),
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
        if raw[(ai + 1) % n].walled {
            let mut c = start;
            while c != end {
                let d = dist_to_segment(raw[c], pa, pb);
                if d >= best_d && d > 0.0 {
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

/// A convex polygon cut into triangles for its heights: each cut is the
/// shortest (in plan) diagonal left, an even pair going through the higher
/// corner (UE 5.8.4: `nav_ramp.ues`, S; `nav_rampfoot.ues`, B and C).
fn cut_into_triangles(v: &[Vector]) -> Vec<[usize; 3]> {
    let mut left: Vec<usize> = (0..v.len()).collect();
    let mut tris = Vec::new();
    while left.len() > 3 {
        let n = left.len();
        let key = |k: usize| {
            let (a, c) = (v[left[(k + n - 1) % n]], v[left[(k + 1) % n]]);
            let d = ((c.x - a.x).powi(2) + (c.y - a.y).powi(2)).sqrt();
            (d, -a.z.max(c.z))
        };
        let mut best = 0;
        for k in 1..n {
            let (d, h) = key(k);
            let (bd, bh) = key(best);
            if d < bd - 1e-6 || (d < bd + 1e-6 && h < bh - 1e-9) {
                best = k;
            }
        }
        tris.push([left[(best + n - 1) % n], left[best], left[(best + 1) % n]]);
        left.remove(best);
    }
    tris.push([left[0], left[1], left[2]]);
    tris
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

/// Joins each hole (clockwise) into the outline (anticlockwise) by a cut from
/// the hole's leftmost corner to the nearest outline corner it can see, so the
/// outline goes round the hole and back along the cut.
fn bridge_holes(mut outline: Vec<Vector>, mut holes: Vec<Vec<Vector>>) -> Vec<Vector> {
    let leftmost = |h: &[Vector]| {
        (0..h.len())
            .min_by(|&a, &b| {
                (h[a].x, h[a].y)
                    .partial_cmp(&(h[b].x, h[b].y))
                    .unwrap_or(Ordering::Equal)
            })
            .unwrap_or(0)
    };
    holes.sort_by(|a, b| {
        let (pa, pb) = (a[leftmost(a)], b[leftmost(b)]);
        (pa.x, pa.y)
            .partial_cmp(&(pb.x, pb.y))
            .unwrap_or(Ordering::Equal)
    });
    for (hi, hole) in holes.iter().enumerate() {
        let h = leftmost(hole);
        let p = hole[h];
        // Every edge the cut must not cross: the outline's and the other holes'.
        let mut edges: Vec<(Vector, Vector)> = Vec::new();
        for ring in std::iter::once(&outline).chain(holes.iter().skip(hi)) {
            for k in 0..ring.len() {
                edges.push((ring[k], ring[(k + 1) % ring.len()]));
            }
        }
        let crosses = |a: Vector, b: Vector| {
            edges.iter().any(|&(c, d)| {
                let same = |u: Vector, v: Vector| u.x == v.x && u.y == v.y;
                if same(a, c) || same(a, d) || same(b, c) || same(b, d) {
                    return false;
                }
                let (d1, d2) = (cross2(a, b, c), cross2(a, b, d));
                let (d3, d4) = (cross2(c, d, a), cross2(c, d, b));
                ((d1 > 0.0) != (d2 > 0.0)) && ((d3 > 0.0) != (d4 > 0.0))
            })
        };
        let n = outline.len();
        let mut best: Option<(usize, f64)> = None;
        for k in 0..n {
            let o = outline[k];
            // The cut must leave the outline corner into the region.
            let (prev, next) = (outline[(k + n - 1) % n], outline[(k + 1) % n]);
            let inside = if cross2(prev, o, next) >= 0.0 {
                cross2(prev, o, p) >= 0.0 && cross2(o, next, p) >= 0.0
            } else {
                !(cross2(prev, o, p) < 0.0 && cross2(o, next, p) < 0.0)
            };
            if !inside || crosses(o, p) {
                continue;
            }
            let d = (o.x - p.x).powi(2) + (o.y - p.y).powi(2);
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((k, d));
            }
        }
        let Some((k, _)) = best else {
            continue;
        };
        let mut joined = Vec::with_capacity(n + hole.len() + 2);
        joined.extend_from_slice(&outline[..=k]);
        for j in 0..=hole.len() {
            joined.push(hole[(h + j) % hole.len()]);
        }
        joined.extend_from_slice(&outline[k..]);
        outline = joined;
    }
    outline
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
        Self::build_with(settings, min, max, tris, &[], &[])
    }

    /// Builds a mesh over the box `min`..`max` from collision triangles, its
    /// floor marked by `modifiers` and joined by `links`.
    pub fn build_with(
        settings: &NavMeshSettings,
        min: Vector,
        max: Vector,
        tris: &[Triangle],
        modifiers: &[NavModifier],
        links: &[NavLinkDef],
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
        mark_areas(&mut field, &hf, settings, modifiers);
        let inside: Vec<bool> = field
            .spans
            .iter()
            .map(|s| s.cx >= cx0 && s.cx < cx1 && s.cy >= cy0 && s.cy < cy1)
            .collect();
        let tile_cells = settings.tile_cells();
        assign_regions(
            &mut field,
            (ox, oy, w),
            tile_cells,
            &inside,
            settings.region_params(),
        );
        let keep: Vec<bool> = field.spans.iter().map(|s| s.region != NO_REGION).collect();
        retain(&mut field, &keep);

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
            let area = field.spans[members[0]].area;
            // The outline anticlockwise and any holes clockwise, simplified and
            // without repeated points.
            let mut outline: Vec<Vector> = Vec::new();
            let mut holes: Vec<Vec<Vector>> = Vec::new();
            for raw in regions.loops(members) {
                let kept = simplify(&raw, settings.max_simplification_error);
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
                if loop_area(&raw) < 0 {
                    outline = verts;
                } else {
                    holes.push(verts);
                }
            }
            if outline.len() < 3 {
                continue;
            }
            let verts = bridge_holes(outline, holes);
            // Triangles over the outline, with the corners a bridge repeats welded.
            let weld: Vec<usize> = (0..verts.len())
                .map(|k| {
                    (0..k)
                        .find(|&j| verts[j].x == verts[k].x && verts[j].y == verts[k].y)
                        .unwrap_or(k)
                })
                .collect();
            let tris: Vec<Vec<usize>> = triangulate(&verts)
                .iter()
                .map(|t| t.iter().map(|&k| weld[k]).collect())
                .collect();
            let merged = merge_polys(&verts, tris, 6);
            for p in merged {
                polys.push(NavPoly {
                    verts: p.iter().map(|&k| verts[k]).collect(),
                    tile,
                    area,
                    links: Vec::new(),
                });
            }
        }
        polys.sort_by_key(|p| (p.tile.1, p.tile.0));
        let mut mesh = NavMesh {
            settings: settings.clone(),
            polys,
            links: Vec::new(),
            link_defs: links.to_vec(),
            area_names: Vec::new(),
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
                        let mut lo = tc.min(td).max(0.0);
                        let mut hi = tc.max(td).min(1.0);
                        if (hi - lo) * len2.sqrt() < 0.5 {
                            continue;
                        }
                        // A way into another tile covers the stretch of edge to
                        // the nearest 255th of the edge (UE 5.8.4 turns a partial
                        // path at 132/255 of a 988 cm tile edge, 511.44 cm, not
                        // at the corner at 513: `nav_unreachable.ues`, `Part`).
                        if q.tile != p.tile {
                            lo = (lo * 255.0).round() / 255.0;
                            hi = (hi * 255.0).round() / 255.0;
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
        self.join_links();
    }

    /// Joins each simple link's ends to the polygons nearest them within its
    /// snap radius; a link with an end that joins none is left out.
    fn join_links(&mut self) {
        let defs = std::mem::take(&mut self.link_defs);
        self.links = defs
            .iter()
            .filter_map(|d| {
                let (sp, start) = self.snap(d.left, d.snap_radius)?;
                let (ep, end) = self.snap(d.right, d.snap_radius)?;
                Some(OffMeshLink {
                    start,
                    start_poly: sp,
                    end,
                    end_poly: ep,
                    forward: d.direction != LinkDirection::RightToLeft,
                    backward: d.direction != LinkDirection::LeftToRight,
                    area: d.area,
                })
            })
            .collect();
        self.link_defs = defs;
    }

    /// The polygon nearest `p` within `radius` (in plan, and within the
    /// agent's height above or below), and the point on it nearest `p`.
    fn snap(&self, p: Vector, radius: f64) -> Option<(usize, Vector)> {
        let height = self.settings.agent_height;
        let mut best: Option<(usize, Vector, f64)> = None;
        for i in 0..self.polys.len() {
            let (q, _) = self.closest_point(i, p);
            let d = (q.x - p.x).powi(2) + (q.y - p.y).powi(2);
            if d > radius * radius || (q.z - p.z).abs() > height {
                continue;
            }
            if best.as_ref().is_none_or(|b| d < b.2) {
                best = Some((i, q, d));
            }
        }
        best.map(|(i, q, _)| (i, q))
    }

    /// Whether the mesh has no polygons.
    pub fn is_empty(&self) -> bool {
        self.polys.is_empty()
    }

    // ---- queries -------------------------------------------------------------

    /// The mesh height under `(x, y)` on a polygon: the plane of the triangle
    /// it is over, the polygon cut by [`cut_into_triangles`].
    fn height_on(&self, poly: usize, x: f64, y: f64) -> f64 {
        let v = &self.polys[poly].verts;
        let p = Vector::new(x, y, 0.0);
        for [a, b, c] in cut_into_triangles(v) {
            let (a, b, c) = (v[a], v[b], v[c]);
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
        self.find_nearest_with(p, None)
    }

    /// [`NavMesh::find_nearest`] among the polygons a filter lets a path cross.
    fn find_nearest_with(&self, p: Vector, costs: Option<&AreaCosts>) -> Option<(usize, Vector)> {
        let e = self.settings.query_extent;
        let climb = self.settings.walkable_climb() as f64 * self.settings.cell_height;
        let mut best: Option<(usize, Vector, f64)> = None;
        for (i, poly) in self.polys.iter().enumerate() {
            if costs.is_some_and(|c| !c.passable(poly.area)) {
                continue;
            }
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
        let areas = self.polys.iter().map(|p| p.area).max().unwrap_or(0) + 1;
        let defaults: Vec<crate::nav_areas::NavArea> = (0..areas)
            .map(|i| {
                crate::nav_areas::NavDefinitions::default()
                    .areas
                    .get(i)
                    .cloned()
            })
            .map(|a| {
                a.unwrap_or_else(|| crate::nav_areas::NavDefinitions::default().areas[0].clone())
            })
            .collect();
        self.find_path_with(start, end, allow_partial, &AreaCosts::new(&defaults, None))
    }

    /// [`NavMesh::find_path`] with the area costs of a query filter.
    pub fn find_path_with(
        &self,
        start: Vector,
        end: Vector,
        allow_partial: bool,
        costs: &AreaCosts,
    ) -> Option<NavPath> {
        let (sp, start_pt) = self.find_nearest_with(start, Some(costs))?;
        let (ep, end_pt) = self.find_nearest_with(end, Some(costs))?;
        let (corridor, reached) = self.search(sp, start_pt, ep, end_pt, costs);
        if !reached && !allow_partial {
            return None;
        }
        let last = *corridor.last()?;
        let goal = if reached {
            end_pt
        } else {
            self.closest_point(last, end_pt).0
        };
        let n = self.polys.len();
        let mut tiles: Vec<(i32, i32)> = corridor
            .iter()
            .filter(|&&p| p < n)
            .map(|&p| self.polys[p].tile)
            .collect();
        tiles.dedup();
        // Pulled straight between links: each link's ends are path points.
        let mut points: Vec<Vector> = Vec::new();
        let mut from = start_pt;
        let mut run: Vec<usize> = Vec::new();
        for &node in &corridor {
            if node < n {
                run.push(node);
                continue;
            }
            let (a, b) = self.link_ends(node);
            let part = self.straighten(&run, from, a);
            points.extend(part.into_iter().skip(usize::from(!points.is_empty())));
            points.push(b);
            from = b;
            run.clear();
        }
        let part = self.straighten(&run, from, goal);
        points.extend(part.into_iter().skip(usize::from(!points.is_empty())));
        Some(NavPath {
            points,
            partial: !reached,
            tiles,
        })
    }

    /// The node standing for crossing link `k` forward (from its left end) or
    /// backward.
    fn link_node(&self, k: usize, forward: bool) -> usize {
        self.polys.len() + 2 * k + usize::from(!forward)
    }

    /// Where a link node is entered and left.
    fn link_ends(&self, node: usize) -> (Vector, Vector) {
        let k = (node - self.polys.len()) / 2;
        let l = &self.links[k];
        if (node - self.polys.len()).is_multiple_of(2) {
            (l.start, l.end)
        } else {
            (l.end, l.start)
        }
    }

    /// The ways on from a node: (next node, where it is entered, its area).
    fn neighbours(&self, node: usize) -> Vec<(usize, Vector, usize)> {
        let n = self.polys.len();
        if node >= n {
            let k = (node - n) / 2;
            let l = &self.links[k];
            let (to, at) = if (node - n).is_multiple_of(2) {
                (l.end_poly, l.end)
            } else {
                (l.start_poly, l.start)
            };
            return vec![(to, at, self.polys[to].area)];
        }
        let mut out: Vec<(usize, Vector, usize)> = self.polys[node]
            .links
            .iter()
            .map(|link| (link.to, (link.a + link.b) * 0.5, self.polys[link.to].area))
            .collect();
        for (k, l) in self.links.iter().enumerate() {
            if l.forward && l.start_poly == node {
                out.push((self.link_node(k, true), l.start, l.area));
            }
            if l.backward && l.end_poly == node {
                out.push((self.link_node(k, false), l.end, l.area));
            }
        }
        out
    }

    /// The area of a node (a polygon's, or a link's).
    fn node_area(&self, node: usize) -> usize {
        let n = self.polys.len();
        if node < n {
            self.polys[node].area
        } else {
            self.links[(node - n) / 2].area
        }
    }

    /// A* over polygons, each entered at the middle of the edge it is entered by.
    /// Returns the corridor of polygons to the goal, or to the polygon found
    /// nearest it, and whether the goal was reached.
    fn search(
        &self,
        sp: usize,
        start: Vector,
        ep: usize,
        end: Vector,
        costs: &AreaCosts,
    ) -> (Vec<usize>, bool) {
        let h_scale = 0.999 * costs.lowest_travel();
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
        let h0 = Vector::dist(start, end) * h_scale;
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
            let cur_area = self.node_area(cur);
            for (nb, npos, nb_area) in self.neighbours(cur) {
                if Some(nb) == parent || !costs.passable(nb_area) {
                    continue;
                }
                // Each way in is costed at the middle of its own edge, the
                // stretch to it at the travel cost of the area it crosses,
                // plus the entering cost of a new area.
                let step = Vector::dist(pos, npos) * costs.travel(cur_area)
                    + if nb_area != cur_area {
                        costs.entering(nb_area)
                    } else {
                        0.0
                    };
                let (ncost, heuristic) = if nb == ep {
                    (
                        cost + step + Vector::dist(npos, end) * costs.travel(nb_area),
                        0.0,
                    )
                } else {
                    (cost + step, Vector::dist(npos, end) * h_scale)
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
        self.mark_area_crossings(corridor, points)
    }

    /// Adds a point where the path crosses from one area into another (UE
    /// 5.8.4, `nav_filters.ues`: a path straight over a patch of another
    /// area has points where it goes on and off it).
    fn mark_area_crossings(&self, corridor: &[usize], mut points: Vec<Vector>) -> Vec<Vector> {
        let mut seg = 0;
        for w in corridor.windows(2) {
            if self.polys[w[0]].area == self.polys[w[1]].area {
                continue;
            }
            let Some(link) = self.polys[w[0]].links.iter().find(|l| l.to == w[1]) else {
                continue;
            };
            let (pa, pb) = (link.a, link.b);
            while seg + 1 < points.len() {
                let (a, b) = (points[seg], points[seg + 1]);
                let (da, db) = (cross2(pa, pb, a), cross2(pa, pb, b));
                let (dp, dq) = (cross2(a, b, pa), cross2(a, b, pb));
                if (da <= 0.0) != (db <= 0.0) && (dp <= 0.0) != (dq <= 0.0) {
                    let t = da / (da - db);
                    let x = a + (b - a) * t;
                    let near = |p: Vector| (p.x - x.x).abs() < 1e-3 && (p.y - x.y).abs() < 1e-3;
                    if !near(a) && !near(b) {
                        points.insert(seg + 1, x);
                        seg += 1;
                    }
                    break;
                }
                seg += 1;
            }
        }
        points
    }

    /// Every polygon's corners, one line each, by tile (for comparing with the
    /// recorder's dump of a UE navmesh).
    pub fn describe(&self) -> Vec<String> {
        let point = |v: &Vector| format!("{},{},{}", round(v.x), round(v.y), round(v.z));
        let area = |a: usize| match self.area_names.get(a) {
            _ if a == DEFAULT_AREA => String::new(),
            Some(name) => format!(" area {name}"),
            None => format!(" area {a}"),
        };
        let mut lines: Vec<String> = self
            .polys
            .iter()
            .map(|p| {
                let corners: Vec<String> = p.verts.iter().map(point).collect();
                format!(
                    "tile {},{} poly {}{}",
                    p.tile.0,
                    p.tile.1,
                    corners.join(" "),
                    area(p.area)
                )
            })
            .collect();
        // Each link as Unreal lists it: a joined one from its right end to its
        // left on the mesh, one left out between its own two points.
        lines.extend(self.link_defs.iter().map(|d| {
            let ends = self
                .snap(d.left, d.snap_radius)
                .zip(self.snap(d.right, d.snap_radius));
            let (a, b) = match ends {
                Some(((_, l), (_, r))) => (r, l),
                None => (d.left, d.right),
            };
            format!("link {} {}{}", point(&a), point(&b), area(d.area))
        }));
        lines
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
    /// The static collision the mesh was built from, by actor.
    shapes: Vec<(ActorId, Vec<Triangle>)>,
    /// The modifiers and links it was built with.
    modifiers: Vec<(ActorId, NavModifier)>,
    links: Vec<(ActorId, NavLinkDef)>,
    /// The frame the collision was last compared with `shapes`.
    checked: Option<u64>,
    /// How many times the mesh has been rebuilt, and the tiles rebuilt last.
    generation: u64,
    rebuilt: Vec<(i32, i32)>,
    /// A rebuild under way: the mesh it makes, its tiles, and the frame it is
    /// done in.
    pending: Option<PendingRebuild>,
}

/// A rebuilt mesh, the tiles rebuilt, and the frame it is used from.
type PendingRebuild = (NavMesh, Vec<(i32, i32)>, u64);

/// Frames from the one in which a change of the static collision is first
/// seen to the one in which the rebuilt tiles are used. UE 5.8.4 builds them
/// in the background, time-sliced: a wall destroyed between frames 30 and 31
/// is gone from the mesh in frame 37 (`nav_rebuild.ues`, `A`), but a gate moved
/// in over more tiles takes until frame 92 to 108, tile by tile (`B`).
const REBUILD_FRAMES: u64 = 6;

impl NavMesh {
    /// The tiles a box (with `margin` round it) overlaps.
    fn tiles_over(&self, lo: Vector, hi: Vector, margin: f64) -> Vec<(i32, i32)> {
        let size = self.settings.tile_cells() as f64 * self.settings.cell_size;
        let span = |a: f64, b: f64| {
            ((a - margin) / size).floor() as i32..=((b + margin) / size - 1e-9).floor() as i32
        };
        let mut tiles = Vec::new();
        for ty in span(lo.y, hi.y) {
            for tx in span(lo.x, hi.x) {
                tiles.push((tx, ty));
            }
        }
        tiles
    }

    /// This mesh with the polygons of `tiles` replaced by those of `fresh`.
    fn with_tiles(&self, fresh: &NavMesh, tiles: &[(i32, i32)]) -> NavMesh {
        let mut polys: Vec<NavPoly> = self
            .polys
            .iter()
            .filter(|p| !tiles.contains(&p.tile))
            .chain(fresh.polys.iter().filter(|p| tiles.contains(&p.tile)))
            .cloned()
            .collect();
        polys.sort_by_key(|p| (p.tile.1, p.tile.0));
        let mut mesh = NavMesh {
            settings: self.settings.clone(),
            polys,
            links: Vec::new(),
            link_defs: fresh.link_defs.clone(),
            area_names: fresh.area_names.clone(),
        };
        mesh.connect();
        mesh
    }
}

impl World {
    /// Gives the world a navmesh over the box `min`..`max`, built from its static
    /// collision when a path or the mesh is first asked for (scene files do not
    /// save it).
    pub fn set_navmesh(&mut self, settings: NavMeshSettings, min: Vector, max: Vector) {
        self.navigation = Some(Navigation {
            settings,
            min: Vector::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z)),
            max: Vector::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z)),
            mesh: None,
            shapes: Vec::new(),
            modifiers: Vec::new(),
            links: Vec::new(),
            checked: None,
            generation: 0,
            rebuilt: Vec::new(),
            pending: None,
        });
    }

    /// The world's navmesh, built now if it has not been yet; `None` without a
    /// `set_navmesh`.
    ///
    /// Once a frame the static collision is compared with what the mesh was
    /// last built from; where an actor's has changed (spawned, destroyed or
    /// moved), the tiles its old and new shapes touch, with the border of cells
    /// a tile is built with, are built again (`RuntimeGeneration=Dynamic`), and
    /// used [`REBUILD_FRAMES`] frames later.
    pub fn navmesh(&mut self) -> Option<Arc<NavMesh>> {
        let nav = self.navigation.as_ref()?;
        let frame = self.frame();
        if nav.mesh.is_some() && nav.checked == Some(frame) {
            return nav.mesh.clone();
        }
        let (settings, min, max) = (nav.settings.clone(), nav.min, nav.max);
        let shapes = self.static_collision();
        let modifiers = self.nav_modifiers();
        let links = self.nav_links();
        let area_names: Vec<String> = self.nav_defs.areas.iter().map(|a| a.name.clone()).collect();
        let build = |shapes: &[(ActorId, Vec<Triangle>)],
                     modifiers: &[(ActorId, NavModifier)],
                     links: &[(ActorId, NavLinkDef)]| {
            let tris: Vec<Triangle> = shapes.iter().flat_map(|(_, t)| t.iter().copied()).collect();
            let m: Vec<NavModifier> = modifiers.iter().map(|(_, m)| m.clone()).collect();
            let l: Vec<NavLinkDef> = links.iter().map(|(_, l)| l.clone()).collect();
            let mut mesh = NavMesh::build_with(&settings, min, max, &tris, &m, &l);
            mesh.area_names = area_names.clone();
            mesh
        };
        let nav = self.navigation.as_mut()?;
        nav.checked = Some(frame);
        let Some(live) = nav.mesh.clone() else {
            let mesh = Arc::new(build(&shapes, &modifiers, &links));
            nav.shapes = shapes;
            nav.modifiers = modifiers;
            nav.links = links;
            nav.mesh = Some(mesh.clone());
            return Some(mesh);
        };
        if nav.shapes != shapes || nav.modifiers != modifiers || nav.links != links {
            let mut changed: Vec<Vector> = shapes
                .iter()
                .filter(|s| !nav.shapes.contains(s))
                .chain(nav.shapes.iter().filter(|s| !shapes.contains(s)))
                .flat_map(|(_, t)| t.iter().flat_map(|t| t.iter().copied()))
                .collect();
            for (_, m) in modifiers
                .iter()
                .filter(|m| !nav.modifiers.contains(m))
                .chain(nav.modifiers.iter().filter(|m| !modifiers.contains(m)))
            {
                for p in &m.footprint {
                    changed.push(Vector::new(p.x, p.y, m.zmin));
                    changed.push(Vector::new(p.x, p.y, m.zmax));
                }
            }
            for (_, l) in links
                .iter()
                .filter(|l| !nav.links.contains(l))
                .chain(nav.links.iter().filter(|l| !links.contains(l)))
            {
                changed.extend([l.left, l.right]);
            }
            let (mut lo, mut hi) = (changed[0], changed[0]);
            for p in &changed {
                lo = Vector::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
                hi = Vector::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
            }
            let margin = (settings.walkable_radius() + 3) as f64 * settings.cell_size;
            let mut tiles = live.tiles_over(lo, hi, margin);
            let fresh = build(&shapes, &modifiers, &links);
            // A rebuild under way takes the new change in, and its tiles.
            if let Some((_, earlier, _)) = &nav.pending {
                for t in earlier {
                    if !tiles.contains(t) {
                        tiles.push(*t);
                    }
                }
            }
            nav.pending = Some((
                live.with_tiles(&fresh, &tiles),
                tiles,
                frame + REBUILD_FRAMES,
            ));
            nav.shapes = shapes;
            nav.modifiers = modifiers;
            nav.links = links;
        }
        if nav
            .pending
            .as_ref()
            .is_some_and(|(_, _, due)| *due <= frame)
        {
            if let Some((mesh, tiles, _)) = nav.pending.take() {
                nav.generation += 1;
                nav.rebuilt = tiles;
                nav.mesh = Some(Arc::new(mesh));
            }
        }
        nav.mesh.clone()
    }

    /// How many times the navmesh has been rebuilt, and the tiles rebuilt last
    /// (after bringing the mesh up to date).
    pub fn navmesh_changes(&mut self) -> (u64, Vec<(i32, i32)>) {
        self.navmesh();
        self.navigation
            .as_ref()
            .map_or((0, Vec::new()), |n| (n.generation, n.rebuilt.clone()))
    }

    /// The triangles of every blocking shape that can shape the navmesh, by
    /// actor: those of actors that are not characters or simulated bodies (a
    /// character's capsule does not affect navigation in UE 5.8.4, and an
    /// overlapping shape does not either: `nav_actor_goal.ues`).
    fn static_collision(&self) -> Vec<(ActorId, Vec<Triangle>)> {
        let mut out = Vec::new();
        for id in self.actor_ids() {
            if self.component::<CharacterMovementComponent>(id).is_some()
                || self.component::<RigidBodyComponent>(id).is_some()
                || self
                    .component::<crate::nav_areas::NavObstacleComponent>(id)
                    .is_some()
            {
                continue;
            }
            let mut tris = Vec::new();
            for (shape, placed) in self.shapes(id) {
                if shape.response != CollisionResponse::Block {
                    continue;
                }
                if let Some(t) = placed {
                    tris.extend(shape_triangles(&shape.shape, &t));
                }
            }
            if !tris.is_empty() {
                out.push((id, tris));
            }
        }
        out
    }
}

fn round(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    format!("{}", r + 0.0)
}

/// Region parameters, in cells (`MinRegionArea` and `MergeRegionSize` squared
/// over the cell size).
#[derive(Clone, Copy, Debug)]
struct RegionParams {
    min_area: usize,
    merge_area: usize,
}

const BORDER_REGION: usize = usize::MAX - 1;

/// Assigns each open span inside the bounds a region, tile by tile, by a
/// watershed over the distance to the edge of the walkable area.
///
/// Each tile is partitioned on its own, and its distance field counts the
/// tile's edge as an edge of the walkable area (UE 5.8.4's regions only match
/// so: `nav_lwall.ues`, `nav_unreachable.ues`). Spans of the tile outside the
/// bounds have no region but stop regions growing.
fn assign_regions(
    field: &mut OpenField,
    grid: (i32, i32, i32),
    tile_cells: i32,
    inside: &[bool],
    params: RegionParams,
) {
    let (ox, oy, w) = grid;
    let n = field.spans.len();
    for s in &mut field.spans {
        s.region = NO_REGION;
    }
    let tile = |s: &Open| (s.cx.div_euclid(tile_cells), s.cy.div_euclid(tile_cells));
    let mut tiles: Vec<(i32, i32)> = (0..n)
        .filter(|&i| inside[i])
        .map(|i| tile(&field.spans[i]))
        .collect();
    tiles.sort_unstable_by_key(|&(x, y)| (y, x));
    tiles.dedup();
    let h = field.columns.len() as i32 / w.max(1);
    let mut local = vec![usize::MAX; n];
    let mut next_id = 0usize;
    for (tx, ty) in tiles {
        let (x0, y0) = (tx * tile_cells, ty * tile_cells);
        let (x1, y1) = (x0 + tile_cells, y0 + tile_cells);
        // The tile's spans, in column order (rows of y, then x).
        let mut idx = Vec::new();
        for cy in y0.max(oy)..y1.min(oy + h) {
            for cx in x0.max(ox)..x1.min(ox + w) {
                let (a, e) = field.columns[((cy - oy) * w + (cx - ox)) as usize];
                idx.extend(a..e);
            }
        }
        for (k, &g) in idx.iter().enumerate() {
            local[g] = k;
        }
        // The tile's links whatever the area (to tell area borders from walls).
        let open: Vec<[Option<usize>; 4]> = idx
            .iter()
            .map(|&g| {
                field.spans[g]
                    .links
                    .map(|l| l.and_then(|j| (local[j] != usize::MAX).then_some(local[j])))
            })
            .collect();
        // Regions keep to one area: a span of another is as a wall.
        let links: Vec<[Option<usize>; 4]> = idx
            .iter()
            .map(|&g| {
                let area = field.spans[g].area;
                field.spans[g].links.map(|l| {
                    l.and_then(|j| {
                        (local[j] != usize::MAX && field.spans[j].area == area).then_some(local[j])
                    })
                })
            })
            .collect();
        let candidate: Vec<bool> = idx.iter().map(|&g| inside[g]).collect();
        // Spans with a neighbour across the tile's edge.
        let at_edge: Vec<bool> = idx
            .iter()
            .map(|&g| {
                field.spans[g]
                    .links
                    .iter()
                    .any(|l| l.is_some_and(|j| local[j] == usize::MAX))
            })
            .collect();
        let regions = watershed(&links, &open, &candidate, &at_edge, params);
        // Local region ids to global ones, in order of first appearance.
        let mut map: HashMap<usize, usize> = HashMap::new();
        for (k, &g) in idx.iter().enumerate() {
            let r = regions[k];
            if candidate[k] && r != NO_REGION && r != BORDER_REGION {
                let id = *map.entry(r).or_insert_with(|| {
                    next_id += 1;
                    next_id - 1
                });
                field.spans[g].region = id;
            }
        }
        for &g in &idx {
            local[g] = usize::MAX;
        }
    }
}

/// The chamfer distance (2 along a side, 3 diagonally) of each span from the
/// edge of the walkable area, then smoothed by a 3 x 3 box blur.
fn distance_field(links: &[[Option<usize>; 4]]) -> Vec<u16> {
    let n = links.len();
    let mut dist: Vec<u16> = links
        .iter()
        .map(|l| {
            if l.iter().any(Option::is_none) {
                0
            } else {
                u16::MAX
            }
        })
        .collect();
    let relax = |dist: &mut Vec<u16>, i: usize, j: usize, add: u16| {
        let nd = dist[j].saturating_add(add);
        if nd < dist[i] {
            dist[i] = nd;
        }
    };
    for i in 0..n {
        if let Some(a) = links[i][0] {
            relax(&mut dist, i, a, 2);
            if let Some(c) = links[a][3] {
                relax(&mut dist, i, c, 3);
            }
        }
        if let Some(a) = links[i][3] {
            relax(&mut dist, i, a, 2);
            if let Some(c) = links[a][2] {
                relax(&mut dist, i, c, 3);
            }
        }
    }
    for i in (0..n).rev() {
        if let Some(a) = links[i][2] {
            relax(&mut dist, i, a, 2);
            if let Some(c) = links[a][1] {
                relax(&mut dist, i, c, 3);
            }
        }
        if let Some(a) = links[i][1] {
            relax(&mut dist, i, a, 2);
            if let Some(c) = links[a][0] {
                relax(&mut dist, i, c, 3);
            }
        }
    }
    // Box blur, leaving the spans near the edge as they are; a missing
    // neighbour counts as the span itself.
    const BLUR_THRESHOLD: u16 = 2;
    (0..n)
        .map(|i| {
            let d = dist[i];
            if d <= BLUR_THRESHOLD {
                return d;
            }
            let mut sum = d as u32;
            for dir in 0..4 {
                match links[i][dir] {
                    Some(a) => {
                        sum += dist[a] as u32;
                        sum += links[a][(dir + 1) % 4].map_or(d, |c| dist[c]) as u32;
                    }
                    None => sum += 2 * d as u32,
                }
            }
            ((sum + 5) / 9) as u16
        })
        .collect()
}

/// The order spans and directions are visited in while regions grow: spans
/// from the last (highest y, then x) back, directions from +x, so a tie goes the
/// way it does in UE 5.8.4 (`nav_concave.ues`: the U's two regions meet left of
/// its middle).
const GROW_DIRS: [usize; 4] = [2, 3, 0, 1];

/// Partitions a tile's spans into regions by a watershed: regions start at the
/// spans furthest from the edge and grow outwards level by level (two distance
/// units at a time, down to 2), a new region starting wherever a level reaches
/// spans no region has grown into; what is left joins the nearest region, or
/// starts one of its own. Each level grows the regions first and then starts
/// new ones, before dropping to the next (UE 5.8.4: `nav_holes.ues`,
/// `nav_regions.ues`).
fn watershed(
    links: &[[Option<usize>; 4]],
    open: &[[Option<usize>; 4]],
    candidate: &[bool],
    at_edge: &[bool],
    params: RegionParams,
) -> Vec<usize> {
    let n = links.len();
    let dist = distance_field(links);
    let mut region: Vec<usize> = candidate
        .iter()
        .map(|&c| if c { NO_REGION } else { BORDER_REGION })
        .collect();
    let mut cost = vec![0u16; n];
    let order: Vec<usize> = (0..n).rev().collect();
    let max_dist = (0..n)
        .filter(|&i| candidate[i])
        .map(|i| dist[i])
        .max()
        .unwrap_or(0);
    let mut next = 0usize;
    let mut level = (max_dist + 1) & !1;
    while level > 0 {
        grow(links, &dist, &order, &mut region, &mut cost, level, 8);
        start_regions(
            links,
            &dist,
            &order,
            &mut region,
            &mut cost,
            level,
            &mut next,
        );
        level = level.saturating_sub(2);
    }
    // Spans no region reached (cut off by the edge) start regions of their own.
    grow(links, &dist, &order, &mut region, &mut cost, 0, 0);
    let first_left = next;
    start_regions(links, &dist, &order, &mut region, &mut cost, 0, &mut next);
    grow(links, &dist, &order, &mut region, &mut cost, 0, 0);
    // Of those, any that reach the tile's edge are left out (UE 5.8.4,
    // `nav_rampfoot.ues`: strips two cells wide on the platforms' tops at a
    // tile's edge have no polygons, while `nav_holes.ues` keeps as small an
    // island under and on top of a box).
    // One that borders another area stays (`nav_areas.ues`: the strip a cell
    // wide between a marked lane and the mesh's edge has its polygons).
    let mut dropped = vec![false; next];
    let mut by_area = vec![false; next];
    for i in 0..n {
        let r = region[i];
        if !(first_left..next).contains(&r) {
            continue;
        }
        dropped[r] |= at_edge[i];
        by_area[r] |= (0..4).any(|d| links[i][d].is_none() && open[i][d].is_some());
    }
    for r in 0..next {
        dropped[r] &= !by_area[r];
    }
    for r in region.iter_mut() {
        if (first_left..next).contains(r) && dropped[*r] {
            *r = NO_REGION;
        }
    }
    merge_small_regions(links, &mut region, next, params);
    region
}

fn is_region(r: usize) -> bool {
    r != NO_REGION && r != BORDER_REGION
}

/// Grows regions into the free spans at or above `level`, a span at a time
/// from the neighbour reached by the shortest growth, `max_iter` times (or
/// until nothing changes, for 0).
fn grow(
    links: &[[Option<usize>; 4]],
    dist: &[u16],
    order: &[usize],
    region: &mut [usize],
    cost: &mut [u16],
    level: u16,
    max_iter: usize,
) {
    let mut todo: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&i| region[i] == NO_REGION && dist[i] >= level)
        .collect();
    let mut iter = 0;
    loop {
        let mut changes = Vec::new();
        for &i in &todo {
            let mut best = (NO_REGION, u16::MAX);
            for l in GROW_DIRS.iter().filter_map(|&d| links[i][d]) {
                if is_region(region[l]) && cost[l].saturating_add(2) < best.1 {
                    best = (region[l], cost[l] + 2);
                }
            }
            if best.0 != NO_REGION {
                changes.push((i, best.0, best.1));
            }
        }
        if changes.is_empty() {
            break;
        }
        for &(i, r, c) in &changes {
            region[i] = r;
            cost[i] = c;
        }
        todo.retain(|&i| region[i] == NO_REGION);
        iter += 1;
        if max_iter > 0 && iter >= max_iter {
            break;
        }
    }
}

/// Starts a region at each free span at or above `level`, flooding the free
/// spans down to two below it that it reaches without touching (even
/// diagonally) another region.
fn start_regions(
    links: &[[Option<usize>; 4]],
    dist: &[u16],
    order: &[usize],
    region: &mut [usize],
    cost: &mut [u16],
    level: u16,
    next: &mut usize,
) {
    let low = level.saturating_sub(2);
    for &seed in order {
        if region[seed] != NO_REGION || dist[seed] < level {
            continue;
        }
        let id = *next;
        region[seed] = id;
        cost[seed] = 0;
        let mut stack = vec![seed];
        let mut count = 0;
        while let Some(i) = stack.pop() {
            let beside_other = (0..4).any(|d| {
                links[i][d].is_some_and(|a| {
                    let other = |r: usize| is_region(r) && r != id;
                    other(region[a]) || links[a][(d + 1) % 4].is_some_and(|c| other(region[c]))
                })
            });
            if beside_other {
                region[i] = NO_REGION;
                continue;
            }
            count += 1;
            for a in GROW_DIRS.iter().filter_map(|&d| links[i][d]) {
                if region[a] == NO_REGION && dist[a] >= low {
                    region[a] = id;
                    cost[a] = 0;
                    stack.push(a);
                }
            }
        }
        if count > 0 {
            *next += 1;
        }
    }
}

/// The regions met walking round each of region `r`'s borders (its outline
/// and any holes), a run of edges along the same neighbour counting once.
fn border_runs(links: &[[Option<usize>; 4]], label: &[usize], r: usize) -> Vec<usize> {
    let across = |i: usize, d: usize| links[i][d].map_or(BORDER_REGION, |j| label[j]);
    let mut seen = vec![[false; 4]; label.len()];
    let mut out = Vec::new();
    for i0 in 0..label.len() {
        if label[i0] != r {
            continue;
        }
        for d0 in 0..4 {
            if seen[i0][d0] || across(i0, d0) == r {
                continue;
            }
            let mut walk = Vec::new();
            let (mut i, mut d) = (i0, d0);
            for _ in 0..label.len() * 8 {
                if across(i, d) != r {
                    seen[i][d] = true;
                    let o = across(i, d);
                    if walk.last() != Some(&o) {
                        walk.push(o);
                    }
                    d = (d + 1) % 4;
                } else {
                    i = links[i][d].unwrap_or(i);
                    d = (d + 3) % 4;
                }
                if i == i0 && d == d0 {
                    break;
                }
            }
            while walk.len() > 1 && walk.first() == walk.last() {
                walk.pop();
            }
            out.extend(walk);
        }
    }
    out
}

/// Removes regions (with those they touch) smaller than `min_area` that do not
/// reach the tile's edge, and merges regions smaller than `merge_area` into
/// their smallest neighbour.
fn merge_small_regions(
    links: &[[Option<usize>; 4]],
    region: &mut [usize],
    count: usize,
    params: RegionParams,
) {
    let real = |r: usize| r != NO_REGION && r != BORDER_REGION;
    let mut size = vec![0usize; count];
    let mut touches_edge = vec![false; count];
    let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); count];
    for i in 0..region.len() {
        let r = region[i];
        if !real(r) {
            continue;
        }
        size[r] += 1;
        for l in &links[i] {
            match l.map(|j| region[j]) {
                Some(BORDER_REGION) => touches_edge[r] = true,
                Some(o) if real(o) && o != r && !neighbours[r].contains(&o) => {
                    neighbours[r].push(o);
                }
                _ => {}
            }
        }
    }
    // Small islands of regions away from the tile's edge go.
    let mut removed = vec![false; count];
    let mut seen = vec![false; count];
    for r in 0..count {
        if seen[r] || size[r] == 0 {
            continue;
        }
        let mut group = vec![r];
        seen[r] = true;
        let mut k = 0;
        while k < group.len() {
            for &o in &neighbours[group[k]] {
                if !seen[o] {
                    seen[o] = true;
                    group.push(o);
                }
            }
            k += 1;
        }
        let area: usize = group.iter().map(|&g| size[g]).sum();
        if area < params.min_area && !group.iter().any(|&g| touches_edge[g]) {
            for &g in &group {
                removed[g] = true;
            }
        }
    }
    // Small regions merge, in order, into the smallest neighbour (the first
    // made of equals) that each meets along one stretch of border only, so
    // that no merge closes a region round another (UE 5.8.4, `nav_holes.ues`:
    // the region between the pillars stays apart from the two it meets on
    // both sides of the middle pillar, and the others merge in pairs).
    let mut target: Vec<usize> = (0..count).collect();
    let find = |target: &Vec<usize>, mut r: usize| {
        while target[r] != r {
            r = target[r];
        }
        r
    };
    loop {
        let mut merged = false;
        for r in 0..count {
            if target[r] != r || removed[r] || size[r] == 0 || size[r] >= params.merge_area {
                continue;
            }
            let label: Vec<usize> = region
                .iter()
                .map(|&x| if real(x) { find(&target, x) } else { x })
                .collect();
            let runs = border_runs(links, &label, r);
            let once = |runs: &[usize], x: usize| runs.iter().filter(|&&y| y == x).count() == 1;
            let mut best: Option<usize> = None;
            for &o in &runs {
                if !real(o) || removed[o] || best == Some(o) || !once(&runs, o) {
                    continue;
                }
                if best.is_some_and(|b| size[o] > size[b] || (size[o] == size[b] && o > b)) {
                    continue;
                }
                if once(&border_runs(links, &label, o), r) {
                    best = Some(o);
                }
            }
            let Some(into) = best else { continue };
            target[r] = into;
            size[into] += size[r];
            merged = true;
        }
        if !merged {
            break;
        }
    }
    for r in region.iter_mut() {
        if real(*r) {
            *r = if removed[*r] {
                NO_REGION
            } else {
                find(&target, *r)
            };
        }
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
        assert_eq!(s.walkable_climb(), 4);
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

    fn square_modifier(area: usize, at: Vector, half: f64) -> NavModifier {
        let corners: Vec<Vector> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .iter()
            .flat_map(|&(x, y)| {
                [
                    Vector::new(at.x + x * half, at.y + y * half, -100.0),
                    Vector::new(at.x + x * half, at.y + y * half, 200.0),
                ]
            })
            .collect();
        NavModifier::from_points(area, &corners)
    }

    #[test]
    fn a_null_area_cuts_the_mesh_and_a_costly_one_is_walked_round() {
        use crate::nav_areas::{NavArea, NavDefinitions, NavQueryFilter};
        let mut defs = NavDefinitions::default();
        defs.areas.push(NavArea {
            name: "Mud".into(),
            default_cost: 5.0,
            entering_cost: 0.0,
            flags: 1,
            null: false,
        });
        let mud = defs.areas.len() - 1;
        let tris = floor(1000.0);
        let (lo, hi) = (
            Vector::new(-1000.0, -1000.0, -100.0),
            Vector::new(1000.0, 1000.0, 600.0),
        );
        let null = square_modifier(NULL_AREA, Vector::ZERO, 150.0);
        let mesh = NavMesh::build_with(&settings(), lo, hi, &tris, &[null], &[]);
        assert!(mesh
            .find_nearest(Vector::new(0.0, 0.0, 10.0))
            .is_none_or(|(_, p)| { p.x.abs() >= 149.0 || p.y.abs() >= 149.0 }));
        let patch = square_modifier(mud, Vector::ZERO, 200.0);
        let mesh = NavMesh::build_with(&settings(), lo, hi, &tris, &[patch], &[]);
        assert!(mesh.polys.iter().any(|p| p.area == mud));
        let (a, b) = (Vector::new(-500.0, 0.0, 0.0), Vector::new(500.0, 0.0, 0.0));
        let costs = AreaCosts::new(&defs.areas, None);
        let round = mesh.find_path_with(a, b, false, &costs).expect("path");
        assert!(round.points.len() > 2, "{:?}", round.points);
        let filter = NavQueryFilter {
            travel_cost: vec![(mud, 1.0)],
            ..NavQueryFilter::default()
        };
        let costs = AreaCosts::new(&defs.areas, Some(&filter));
        // Straight over the patch, with a point where it goes on and off it.
        let straight = mesh.find_path_with(a, b, false, &costs).expect("path");
        assert_eq!(straight.points.len(), 4, "{:?}", straight.points);
        assert!(straight.points.iter().all(|p| p.y.abs() < 1e-6));
        let filter = NavQueryFilter {
            excluded: vec![mud],
            ..NavQueryFilter::default()
        };
        let costs = AreaCosts::new(&defs.areas, Some(&filter));
        let path = mesh.find_path_with(a, b, false, &costs).expect("path");
        assert!(path.points.len() > 2, "{:?}", path.points);
    }

    #[test]
    fn a_link_joins_two_floors_one_way_or_both() {
        let mut tris = floor(1000.0);
        tris.extend(block(
            Vector::new(0.0, 0.0, 100.0),
            Vector::new(20.0, 1000.0, 100.0),
            0.0,
        ));
        let (lo, hi) = (
            Vector::new(-1000.0, -1000.0, -100.0),
            Vector::new(1000.0, 1000.0, 600.0),
        );
        let link = |direction| NavLinkDef {
            left: Vector::new(-150.0, 100.0, 0.0),
            right: Vector::new(150.0, 100.0, 0.0),
            direction,
            snap_radius: 30.0,
            area: DEFAULT_AREA,
        };
        let (a, b) = (
            Vector::new(-500.0, 100.0, 0.0),
            Vector::new(500.0, 100.0, 0.0),
        );
        let mesh = NavMesh::build(&settings(), lo, hi, &tris);
        assert!(mesh.find_path(a, b, false).is_none());
        let mesh = NavMesh::build_with(
            &settings(),
            lo,
            hi,
            &tris,
            &[],
            &[link(LinkDirection::LeftToRight)],
        );
        let path = mesh.find_path(a, b, false).expect("path");
        assert_eq!(path.points.len(), 4, "{:?}", path.points);
        assert!((path.points[1].x + 150.0).abs() < 1e-6 && (path.points[2].x - 150.0).abs() < 1e-6);
        assert!(mesh.find_path(b, a, false).is_none());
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

    /// The corners of a tile's polygons, each polygon's from its lowest
    /// (x, y), in cm.
    fn tile_polys(mesh: &NavMesh, tile: (i32, i32)) -> Vec<Vec<(i64, i64)>> {
        let mut polys: Vec<Vec<(i64, i64)>> = mesh
            .polys
            .iter()
            .filter(|p| p.tile == tile)
            .map(|p| {
                let mut v: Vec<(i64, i64)> = p
                    .verts
                    .iter()
                    .map(|v| (v.x.round() as i64, v.y.round() as i64))
                    .collect();
                let k = (0..v.len()).min_by_key(|&k| v[k]).unwrap_or(0);
                v.rotate_left(k);
                v
            })
            .collect();
        polys.sort();
        polys
    }

    #[test]
    fn regions_are_a_watershed_over_each_tiles_distance_to_its_edges() {
        // UE 5.8.4 (`nav_lwall.ues`): the tile left of the L's long arm and
        // under its short one is three regions, cut at y = -589 and from
        // (-323, -551) up to (-342, 0), and so six polygons.
        let mut tris = floor(2000.0);
        tris.extend(block(
            Vector::new(0.0, -1000.0, 100.0),
            Vector::new(20.0, 400.0, 100.0),
            0.0,
        ));
        tris.extend(block(
            Vector::new(-210.0, -620.0, 100.0),
            Vector::new(190.0, 20.0, 100.0),
            0.0,
        ));
        let mesh = build(&tris, 2000.0);
        let expected: Vec<Vec<(i64, i64)>> = vec![
            vec![(-988, -988), (-76, -988), (-437, -684), (-988, -589)],
            vec![(-988, -589), (-437, -684), (-456, -589)],
            vec![
                (-988, -589),
                (-456, -589),
                (-437, -551),
                (-342, 0),
                (-988, 0),
            ],
            vec![(-437, -684), (-76, -988), (-76, -684)],
            vec![(-437, -551), (-323, -551), (-342, 0)],
            vec![(-342, 0), (-323, -551), (0, -551), (0, 0)],
        ];
        let mut expected = expected;
        expected.sort();
        assert_eq!(tile_polys(&mesh, (-1, -1)), expected);
    }

    #[test]
    fn a_hole_inside_a_tile_is_bridged_into_its_region() {
        let mut tris = floor(2000.0);
        // 100 cm tall: too low to have mesh inside, as a 200 cm box does.
        tris.extend(block(
            Vector::new(-500.0, -500.0, 50.0),
            Vector::new(120.0, 120.0, 50.0),
            0.0,
        ));
        let mesh = build(&tris, 2000.0);
        // No floor polygon covers the cube (its top, at 110, is mesh).
        for p in [(-500.0, -500.0), (-380.0, -500.0), (-500.0, -620.0)] {
            let hit = mesh.find_nearest(Vector::new(p.0, p.1, 10.0));
            assert!(
                hit.is_none_or(|(_, q)| q.z > 100.0 || (q.x, q.y) != p),
                "{p:?}"
            );
        }
        // The floor round it is whole: a path goes round the cube.
        let path = mesh
            .find_path(
                Vector::new(-900.0, -500.0, 0.0),
                Vector::new(-100.0, -500.0, 0.0),
                false,
            )
            .expect("path");
        assert!(path.points.len() >= 3, "{:?}", path.points);
        assert_eq!(path.tiles, vec![(-1, -1)]);
    }

    #[test]
    fn a_strip_left_at_a_tiles_edge_with_no_region_reaching_it_has_no_mesh() {
        // UE 5.8.4, `nav_rampfoot.ues`: a platform's top crossing the tile
        // border at y = 988 leaves a strip 2 cells wide in the tile below it,
        // every cell at an edge; Unreal gives it no polygon.
        let mut tris = floor(2000.0);
        tris.extend(block(
            Vector::new(0.0, 1200.0, 100.0),
            Vector::new(227.0, 300.0, 100.0),
            0.0,
        ));
        let mesh = build(&tris, 2000.0);
        let on_top = |p: &NavPoly| p.verts.iter().all(|v| v.z > 150.0);
        assert!(mesh.polys.iter().any(|p| on_top(p) && p.tile == (0, 1)));
        assert!(
            !mesh.polys.iter().any(|p| on_top(p) && p.tile == (0, 0)),
            "{:?}",
            mesh.describe()
        );
    }

    #[test]
    fn border_runs_count_each_stretch_along_a_neighbour_once() {
        // A 3 x 3 grid of spans, labelled by rows from y = 0 up.
        let at = |x: i32, y: i32| (y * 3 + x) as usize;
        let mut links = vec![[None; 4]; 9];
        for y in 0..3 {
            for x in 0..3 {
                for (d, (dx, dy)) in DIRS.iter().enumerate() {
                    let (nx, ny) = (x + dx, y + dy);
                    if (0..3).contains(&nx) && (0..3).contains(&ny) {
                        links[at(x, y)][d] = Some(at(nx, ny));
                    }
                }
            }
        }
        let count = |label: &[usize], r: usize, o: usize| {
            border_runs(&links, label, r)
                .iter()
                .filter(|&&x| x == o)
                .count()
        };
        // An L of 0 round a block of 1: one stretch.
        let l = [0, 0, 0, 0, 1, 1, 0, 1, 1];
        assert_eq!(count(&l, 1, 0), 1);
        // 1 ringed by 0: one stretch, all the way round.
        let ring = [0, 0, 0, 0, 1, 0, 0, 0, 0];
        assert_eq!(count(&ring, 1, 0), 1);
        // A column of 1 between columns of 0: two stretches, so no merge.
        let column = [0, 1, 0, 0, 1, 0, 0, 1, 0];
        assert_eq!(count(&column, 1, 0), 2);
    }

    #[test]
    fn a_polygon_is_cut_through_its_higher_corner_where_both_diagonals_are_even() {
        // UE 5.8.4's polygons beside a step (`nav_ramp.ues`), with S's path
        // ends 15.83 cm high in both.
        let v = |x: f64, y: f64, z: f64| Vector::new(x, y, z);
        for (corners, at) in [
            (
                [
                    v(0.0, -988.0, 30.0),
                    v(0.0, -1957.0, 10.0),
                    v(-988.0, -1957.0, 10.0),
                    v(-988.0, -988.0, 10.0),
                ],
                (-700.0, -1000.0),
            ),
            (
                [
                    v(988.0, -988.0, 10.0),
                    v(988.0, -1957.0, 10.0),
                    v(0.0, -1957.0, 10.0),
                    v(0.0, -988.0, 30.0),
                ],
                (700.0, -1000.0),
            ),
        ] {
            for turn in 0..4 {
                let mut verts = corners.to_vec();
                verts.rotate_left(turn);
                verts.reverse();
                let mesh = NavMesh {
                    polys: vec![NavPoly {
                        verts,
                        links: Vec::new(),
                        tile: (0, 0),
                        area: DEFAULT_AREA,
                    }],
                    settings: NavMeshSettings::default(),
                    links: Vec::new(),
                    link_defs: Vec::new(),
                    area_names: Vec::new(),
                };
                let z = mesh.height_on(0, at.0, at.1);
                assert!((z - 15.83).abs() < 0.01, "{z}");
            }
        }
    }

    #[test]
    fn ways_into_another_tile_are_cut_to_255ths_of_the_edge() {
        // UE 5.8.4 (`nav_unreachable.ues`, `Part`): a path turns at 132/255 of a
        // 988 cm tile edge (511.44 cm), not at the corner at 513 cm.
        let v = |x: f64, y: f64| Vector::new(x, y, 10.0);
        let poly = |verts: Vec<Vector>, tile| NavPoly {
            verts,
            tile,
            area: DEFAULT_AREA,
            links: Vec::new(),
        };
        let mut mesh = NavMesh {
            links: Vec::new(),
            link_defs: Vec::new(),
            area_names: Vec::new(),
            settings: settings(),
            polys: vec![
                poly(
                    vec![
                        v(0.0, -1100.0),
                        v(988.0, -1100.0),
                        v(988.0, -988.0),
                        v(0.0, -988.0),
                    ],
                    (0, -2),
                ),
                poly(
                    vec![
                        v(513.0, -988.0),
                        v(988.0, -988.0),
                        v(988.0, -500.0),
                        v(532.0, -500.0),
                    ],
                    (0, -1),
                ),
            ],
        };
        mesh.connect();
        let link = mesh.polys[0].links[0];
        let xs = (link.a.x.min(link.b.x), link.a.x.max(link.b.x));
        assert!((xs.0 - 988.0 * 132.0 / 255.0).abs() < 1e-9, "{xs:?}");
        assert_eq!(xs.1, 988.0);
        // Within a tile, the stretch is exact.
        mesh.polys[1].tile = (0, -2);
        mesh.connect();
        let link = mesh.polys[0].links[0];
        assert_eq!(link.a.x.min(link.b.x), 513.0);
    }

    #[test]
    fn simplification_keeps_corners_where_neighbours_change() {
        let c = |x, y, across| Corner {
            x,
            y,
            floor: 0,
            across,
            walled: across == Across::Wall,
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
