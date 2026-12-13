//! Navigation areas, query filters, modifiers and links: what the navmesh
//! marks its polygons with (`UNavArea`), how a path query weighs and excludes
//! them (`UNavigationQueryFilter`), what marks them (`ANavModifierVolume`, a
//! shape with `bDynamicObstacle`), and simple off-mesh links between them
//! (`ANavLinkProxy`'s point links).
//!
//! Clean-room: from Unreal's public docs (Nav Areas, Nav Modifier Volumes,
//! Navigation Query Filters, Nav Link Proxy) and behaviour recorded in UE 5.8.4
//! (`conformance/unreal/probes/nav_areas.ues`, `nav_obstacles.ues`,
//! `nav_filters.ues`, `nav_links.ues`), not from Unreal's or Recast's source.

use unrealrs_core::{Transform, Vector};

use crate::collision::Shape;
use crate::nav::shape_triangles;
use crate::world::{ActorId, Component, World};

/// The area every polygon has unless something marks it (`NavArea_Default`).
pub const DEFAULT_AREA: usize = 0;
/// `NavArea_Null`: no mesh at all.
pub const NULL_AREA: usize = 1;
/// `NavArea_Obstacle`: the system's default area for dynamic obstacles.
pub const OBSTACLE_AREA: usize = 2;

/// A navigation area class (`UNavArea`).
#[derive(Clone, Debug, PartialEq)]
pub struct NavArea {
    /// The class's name in scene scripts.
    pub name: String,
    /// `DefaultCost`: what a centimetre across the area costs.
    pub default_cost: f64,
    /// `FixedAreaEnteringCost`: added each time a path enters the area.
    pub entering_cost: f64,
    /// `AreaFlags`, which filters include and exclude by.
    pub flags: u16,
    /// Whether the area removes the mesh (`NavArea_Null`).
    pub null: bool,
}

impl NavArea {
    fn new(name: &str, default_cost: f64) -> Self {
        Self {
            name: name.to_string(),
            default_cost,
            entering_cost: 0.0,
            flags: 1,
            null: false,
        }
    }
}

/// How a path query weighs the areas (`UNavigationQueryFilter`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavQueryFilter {
    /// `TravelCostOverride`s, by area.
    pub travel_cost: Vec<(usize, f64)>,
    /// `EnteringCostOverride`s, by area.
    pub entering_cost: Vec<(usize, f64)>,
    /// Areas a path may not cross (`bIsExcluded`).
    pub excluded: Vec<usize>,
    /// `IncludeFlags` (0: every flag) and `ExcludeFlags`.
    pub include_flags: u16,
    pub exclude_flags: u16,
}

/// The areas and filters a world defines (`navarea`, `navfilter`), with
/// Unreal's stock areas first.
#[derive(Clone, Debug)]
pub struct NavDefinitions {
    pub areas: Vec<NavArea>,
    pub filters: Vec<(String, NavQueryFilter)>,
}

impl Default for NavDefinitions {
    fn default() -> Self {
        let mut null = NavArea::new("NavArea_Null", 1.0);
        null.null = true;
        Self {
            areas: vec![
                NavArea::new("NavArea_Default", 1.0),
                null,
                NavArea::new("NavArea_Obstacle", 1_000_000.0),
                NavArea::new("NavArea_LowHeight", 1.0),
            ],
            filters: Vec::new(),
        }
    }
}

impl NavDefinitions {
    /// The area called `name`.
    pub fn area(&self, name: &str) -> Option<usize> {
        self.areas
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(name))
    }

    /// The filter called `name`.
    pub fn filter(&self, name: &str) -> Option<usize> {
        self.filters
            .iter()
            .position(|(n, _)| n.eq_ignore_ascii_case(name))
    }
}

/// The costs a search uses: each area's travel and entering cost under a
/// filter, and whether a polygon of it may be crossed.
#[derive(Clone, Debug)]
pub struct AreaCosts {
    travel: Vec<f64>,
    entering: Vec<f64>,
    passable: Vec<bool>,
}

impl AreaCosts {
    /// The costs of `areas` under `filter` (none: the areas' own).
    pub fn new(areas: &[NavArea], filter: Option<&NavQueryFilter>) -> Self {
        let mut costs = Self {
            travel: areas.iter().map(|a| a.default_cost).collect(),
            entering: areas.iter().map(|a| a.entering_cost).collect(),
            passable: areas.iter().map(|a| !a.null).collect(),
        };
        if let Some(f) = filter {
            for &(a, c) in &f.travel_cost {
                if let Some(slot) = costs.travel.get_mut(a) {
                    *slot = c;
                }
            }
            for &(a, c) in &f.entering_cost {
                if let Some(slot) = costs.entering.get_mut(a) {
                    *slot = c;
                }
            }
            for &a in &f.excluded {
                if let Some(slot) = costs.passable.get_mut(a) {
                    *slot = false;
                }
            }
            for (slot, area) in costs.passable.iter_mut().zip(areas) {
                let included = f.include_flags == 0 || area.flags & f.include_flags != 0;
                if !included || area.flags & f.exclude_flags != 0 {
                    *slot = false;
                }
            }
        }
        costs
    }

    /// What a centimetre across area `a` costs.
    pub fn travel(&self, a: usize) -> f64 {
        self.travel.get(a).copied().unwrap_or(1.0)
    }
    /// What entering area `a` costs.
    pub fn entering(&self, a: usize) -> f64 {
        self.entering.get(a).copied().unwrap_or(0.0)
    }
    /// The lowest travel cost of any area a path may cross (which scales the
    /// search's estimate of the cost still to come; fitted to UE 5.8.4,
    /// `nav_areas.ues`: a path takes a lane costing half as much that a
    /// search estimating at full cost would miss).
    pub fn lowest_travel(&self) -> f64 {
        self.travel
            .iter()
            .zip(&self.passable)
            .filter(|&(_, &p)| p)
            .map(|(&t, _)| t)
            .fold(f64::INFINITY, f64::min)
            .min(1.0)
    }

    /// Whether a path may cross area `a`.
    pub fn passable(&self, a: usize) -> bool {
        self.passable.get(a).copied().unwrap_or(true)
    }
}

/// A volume of space whose walkable floor takes an area: a convex footprint
/// seen from above (anticlockwise) between two heights.
#[derive(Clone, Debug, PartialEq)]
pub struct NavModifier {
    pub area: usize,
    pub footprint: Vec<Vector>,
    pub zmin: f64,
    pub zmax: f64,
    /// A dynamic obstacle's (which marks as far round it as an agent's radius).
    pub obstacle: bool,
}

impl NavModifier {
    /// The modifier a convex solid with these corners makes.
    pub fn from_points(area: usize, points: &[Vector]) -> Self {
        let zmin = points.iter().map(|p| p.z).fold(f64::INFINITY, f64::min);
        let zmax = points.iter().map(|p| p.z).fold(f64::NEG_INFINITY, f64::max);
        Self {
            area,
            footprint: plan_hull(points),
            zmin,
            zmax,
            obstacle: false,
        }
    }

    /// The modifier with its footprint pushed out by `r` on every side.
    pub fn grown(&self, r: f64) -> Self {
        let n = self.footprint.len();
        if n < 3 || r <= 0.0 {
            return self.clone();
        }
        // Each side moved out along its normal; corners where moved sides meet.
        let offset: Vec<(Vector, Vector)> = (0..n)
            .map(|k| {
                let (a, b) = (self.footprint[k], self.footprint[(k + 1) % n]);
                let d = b - a;
                let len = (d.x * d.x + d.y * d.y).sqrt().max(1e-12);
                let out = Vector::new(d.y / len * r, -d.x / len * r, 0.0);
                (a + out, b + out)
            })
            .collect();
        let footprint = (0..n)
            .map(|k| {
                let (p1, p2) = offset[(k + n - 1) % n];
                let (q1, q2) = offset[k];
                let (r1, r2) = (p2 - p1, q2 - q1);
                let den = r1.x * r2.y - r1.y * r2.x;
                if den.abs() < 1e-12 {
                    return q1;
                }
                let t = ((q1.x - p1.x) * r2.y - (q1.y - p1.y) * r2.x) / den;
                p1 + r1 * t
            })
            .collect();
        Self {
            footprint,
            ..self.clone()
        }
    }

    /// The modifier with its footprint grown by a square of half-side `h`
    /// (the Minkowski sum).
    pub fn squared(&self, h: f64) -> Self {
        let points: Vec<Vector> = self
            .footprint
            .iter()
            .flat_map(|p| {
                [(-h, -h), (h, -h), (h, h), (-h, h)]
                    .map(|(dx, dy)| Vector::new(p.x + dx, p.y + dy, 0.0))
            })
            .collect();
        Self {
            footprint: plan_hull(&points),
            ..self.clone()
        }
    }

    /// Whether every side of the footprint runs along X or Y.
    pub fn axis_aligned(&self) -> bool {
        let n = self.footprint.len();
        (0..n).all(|k| {
            let (a, b) = (self.footprint[k], self.footprint[(k + 1) % n]);
            (a.x - b.x).abs() < 1e-6 || (a.y - b.y).abs() < 1e-6
        })
    }

    /// Whether `(x, y)` is strictly inside the footprint.
    pub fn strictly_covers(&self, x: f64, y: f64) -> bool {
        let n = self.footprint.len();
        n >= 3
            && (0..n).all(|k| {
                let (a, b) = (self.footprint[k], self.footprint[(k + 1) % n]);
                (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x) > 1e-9
            })
    }

    /// Whether `(x, y)` is inside the footprint (or on its edge).
    pub fn covers(&self, x: f64, y: f64) -> bool {
        let n = self.footprint.len();
        n >= 3
            && (0..n).all(|k| {
                let (a, b) = (self.footprint[k], self.footprint[(k + 1) % n]);
                (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x) >= -1e-9
            })
    }
}

/// The convex hull of points seen from above, anticlockwise (z dropped).
fn plan_hull(points: &[Vector]) -> Vec<Vector> {
    let mut p: Vec<Vector> = points.iter().map(|v| Vector::new(v.x, v.y, 0.0)).collect();
    p.sort_by(|a, b| {
        (a.x, a.y)
            .partial_cmp(&(b.x, b.y))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    p.dedup_by(|a, b| (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9);
    if p.len() < 3 {
        return p;
    }
    let cross =
        |o: Vector, a: Vector, b: Vector| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut hull: Vec<Vector> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &Vector>> = if pass == 0 {
            Box::new(p.iter())
        } else {
            Box::new(p.iter().rev())
        };
        for &q in iter {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], q) <= 1e-9
            {
                hull.pop();
            }
            hull.push(q);
        }
        hull.pop();
    }
    hull
}

/// Which way a link may be crossed (`ENavLinkDirection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkDirection {
    BothWays,
    LeftToRight,
    RightToLeft,
}

/// A simple point link between two places on the mesh (`FNavigationLink`), in
/// world space.
#[derive(Clone, Debug, PartialEq)]
pub struct NavLinkDef {
    pub left: Vector,
    pub right: Vector,
    pub direction: LinkDirection,
    /// `SnapRadius`: how far an end may be from the mesh and still join it.
    pub snap_radius: f64,
    pub area: usize,
}

/// `ANavModifierVolume`'s box (half extents, in the actor's frame) and area.
pub struct NavModifierComponent {
    pub extent: Vector,
    pub area: usize,
}

impl Component for NavModifierComponent {
    fn type_name(&self) -> &'static str {
        "NavModifierComponent"
    }
}

/// Marks the actor's blocking shapes as dynamic obstacles (`bDynamicObstacle`):
/// they mark the mesh with `area` instead of being built into it.
pub struct NavObstacleComponent {
    pub area: usize,
}

impl Component for NavObstacleComponent {
    fn type_name(&self) -> &'static str {
        "NavObstacleComponent"
    }
}

/// `ANavLinkProxy`'s simple link, its ends in the actor's frame.
pub struct NavLinkComponent {
    pub left: Vector,
    pub right: Vector,
    pub direction: LinkDirection,
    pub snap_radius: f64,
    pub area: usize,
}

impl Component for NavLinkComponent {
    fn type_name(&self) -> &'static str {
        "NavLinkComponent"
    }
}

/// The corners of a box of half extents `h` placed by `t`.
fn box_corners(h: Vector, t: &Transform) -> Vec<Vector> {
    (0..8)
        .map(|i| {
            let s = |bit: usize| if i & bit != 0 { 1.0 } else { -1.0 };
            t.transform_position(Vector::new(h.x * s(1), h.y * s(2), h.z * s(4)))
        })
        .collect()
}

impl World {
    /// The world's navigation areas and filters.
    pub fn nav_definitions(&self) -> &NavDefinitions {
        &self.nav_defs
    }

    /// The area costs a path query with the filter (by index; `None` for the
    /// default) uses.
    pub fn nav_costs(&self, filter: Option<usize>) -> AreaCosts {
        let f = filter
            .and_then(|i| self.nav_defs.filters.get(i))
            .map(|(_, f)| f);
        AreaCosts::new(&self.nav_defs.areas, f)
    }

    /// Defines (or redefines) a navigation area class; returns its index.
    pub fn define_nav_area(&mut self, area: NavArea) -> usize {
        match self.nav_defs.area(&area.name) {
            Some(i) => {
                self.nav_defs.areas[i] = area;
                i
            }
            None => {
                self.nav_defs.areas.push(area);
                self.nav_defs.areas.len() - 1
            }
        }
    }

    /// Defines (or redefines) a query filter; returns its index.
    pub fn define_nav_filter(&mut self, name: &str, filter: NavQueryFilter) -> usize {
        match self.nav_defs.filter(name) {
            Some(i) => {
                self.nav_defs.filters[i].1 = filter;
                i
            }
            None => {
                self.nav_defs.filters.push((name.to_string(), filter));
                self.nav_defs.filters.len() - 1
            }
        }
    }

    /// Every modifier of the navmesh, by actor: modifier volumes and dynamic
    /// obstacles.
    pub(crate) fn nav_modifiers(&self) -> Vec<(ActorId, NavModifier)> {
        let mut out = Vec::new();
        for id in self.actor_ids() {
            if let Some(m) = self.component::<NavModifierComponent>(id) {
                let t = self.world_transform(id);
                out.push((
                    id,
                    NavModifier::from_points(m.area, &box_corners(m.extent, &t)),
                ));
            }
            if let Some(o) = self.component::<NavObstacleComponent>(id) {
                let area = o.area;
                for (shape, placed) in self.shapes(id) {
                    let Some(t) = placed else { continue };
                    let points: Vec<Vector> = match &shape.shape {
                        Shape::Box { half_extent } => box_corners(*half_extent, &t),
                        other => shape_triangles(other, &t).into_iter().flatten().collect(),
                    };
                    let mut m = NavModifier::from_points(area, &points);
                    m.obstacle = true;
                    out.push((id, m));
                }
            }
        }
        out
    }

    /// Every simple navigation link, in world space.
    pub(crate) fn nav_links(&self) -> Vec<(ActorId, NavLinkDef)> {
        let mut out = Vec::new();
        for id in self.actor_ids() {
            if let Some(l) = self.component::<NavLinkComponent>(id) {
                let t = self.world_transform(id);
                out.push((
                    id,
                    NavLinkDef {
                        left: t.transform_position(l.left),
                        right: t.transform_position(l.right),
                        direction: l.direction,
                        snap_radius: l.snap_radius,
                        area: l.area,
                    },
                ));
            }
        }
        out
    }
}

// ---- scene script ------------------------------------------------------------

fn number(key: &str, value: &str) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(f) if f.is_finite() => Ok(f),
        _ => Err(format!("{key}: expected a number, got '{value}'")),
    }
}

fn vec3(key: &str, value: &str) -> Result<Vector, String> {
    Vector::parse(value)
        .filter(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
        .ok_or_else(|| format!("{key}: expected x,y,z, got '{value}'"))
}

fn flags(key: &str, value: &str) -> Result<u16, String> {
    value
        .parse::<u16>()
        .map_err(|_| format!("{key}: expected a whole number from 0 to 65535, got '{value}'"))
}

impl NavDefinitions {
    fn area_named(&self, name: &str) -> Result<usize, String> {
        self.area(name)
            .ok_or_else(|| format!("no navigation area '{name}' (define it with navarea)"))
    }
}

/// Registers the navigation actor classes.
pub(crate) fn register(world: &mut World) {
    struct Plain;
    impl crate::world::Behavior for Plain {}
    world.register_class("NavModifierVolume", Some("Actor"), || Box::new(Plain));
    world.register_class("NavLinkProxy", Some("Actor"), || Box::new(Plain));
}

/// `navarea <Name> [DefaultCost=] [FixedAreaEnteringCost=] [AreaFlags=]`.
pub(crate) fn area_command(
    world: &mut World,
    name: &str,
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let mut area = NavArea::new(name, 1.0);
    for &(k, v) in pairs {
        match k {
            "DefaultCost" | "FixedAreaEnteringCost" => {
                let n = number(k, v)?;
                if n < 0.0 {
                    return Err(format!("{k}: must not be negative"));
                }
                if k == "DefaultCost" {
                    area.default_cost = n;
                } else {
                    area.entering_cost = n;
                }
            }
            "AreaFlags" => area.flags = flags(k, v)?,
            _ => return Err(format!("navarea: unknown setting '{k}'")),
        }
    }
    if world.nav_defs.area(name).is_some_and(|i| i < 4) {
        return Err(format!("navarea: '{name}' is one of Unreal's own areas"));
    }
    world.define_nav_area(area);
    Ok(())
}

/// `navfilter <Name> [cost=<Area>:<x>] [entering=<Area>:<x>] [exclude=<Area>]
/// [IncludeFlags=] [ExcludeFlags=]`.
pub(crate) fn filter_command(
    world: &mut World,
    name: &str,
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let defs = &world.nav_defs;
    let mut filter = NavQueryFilter::default();
    for &(k, v) in pairs {
        match k {
            "IncludeFlags" => filter.include_flags = flags(k, v)?,
            "ExcludeFlags" => filter.exclude_flags = flags(k, v)?,
            "exclude" => filter.excluded.push(defs.area_named(v)?),
            "cost" | "entering" => {
                let (area, amount) = v
                    .split_once(':')
                    .ok_or_else(|| format!("{k}: expected <Area>:<number>, got '{v}'"))?;
                let entry = (defs.area_named(area)?, number(k, amount)?);
                if entry.1 < 0.0 {
                    return Err(format!("{k}: must not be negative"));
                }
                if k == "cost" {
                    filter.travel_cost.push(entry);
                } else {
                    filter.entering_cost.push(entry);
                }
            }
            _ => return Err(format!("navfilter: unknown setting '{k}'")),
        }
    }
    world.define_nav_filter(name, filter);
    Ok(())
}

/// `spawn NavModifierVolume <Name> box= AreaClass=` and `spawn NavLinkProxy
/// <Name> [left=] [right=] [direction=] [SnapRadius=] [AreaClass=]`, placed by
/// `transform`.
pub(crate) fn spawn_command(
    world: &mut World,
    class: &str,
    name: Option<&str>,
    transform: Transform,
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let link = class.eq_ignore_ascii_case("NavLinkProxy");
    let mut extent = None;
    let mut area = None;
    let mut left = Vector::new(0.0, -50.0, 0.0);
    let mut right = Vector::new(0.0, 50.0, 0.0);
    let mut direction = LinkDirection::BothWays;
    // `FNavigationLink`'s default `SnapRadius` (UE 5.8.4 logs 30).
    let mut snap_radius = 30.0;
    for &(k, v) in pairs {
        match k {
            "box" if !link => {
                let h = vec3(k, v)?;
                if h.x <= 0.0 || h.y <= 0.0 || h.z <= 0.0 {
                    return Err("box: half extents must be positive".into());
                }
                extent = Some(h);
            }
            "AreaClass" => area = Some(world.nav_defs.area_named(v)?),
            "left" if link => left = vec3(k, v)?,
            "right" if link => right = vec3(k, v)?,
            "SnapRadius" if link => {
                snap_radius = number(k, v)?;
                if snap_radius < 1.0 {
                    return Err("SnapRadius: must be at least 1".into());
                }
            }
            "direction" if link => {
                direction = match v {
                    "both" => LinkDirection::BothWays,
                    "lefttoright" => LinkDirection::LeftToRight,
                    "righttoleft" => LinkDirection::RightToLeft,
                    _ => {
                        return Err(format!(
                            "direction: expected both, lefttoright or righttoleft, got '{v}'"
                        ))
                    }
                }
            }
            _ => return Err(format!("{class}: unknown setting '{k}'")),
        }
    }
    if !link && (extent.is_none() || area.is_none()) {
        return Err("NavModifierVolume: needs box= and AreaClass=".into());
    }
    let id = world.spawn(class, transform, name)?;
    if link {
        world.add_component(
            id,
            NavLinkComponent {
                left,
                right,
                direction,
                snap_radius,
                area: area.unwrap_or(DEFAULT_AREA),
            },
        );
    } else {
        world.add_component(
            id,
            NavModifierComponent {
                extent: extent.unwrap_or(Vector::ONE),
                area: area.unwrap_or(DEFAULT_AREA),
            },
        );
    }
    Ok(())
}

/// `bDynamicObstacle=true [AreaClassOverride=<Area>]` on a spawned actor: its
/// shapes mark the mesh instead of being built into it.
pub(crate) fn obstacle_props(
    world: &mut World,
    id: ActorId,
    dynamic: bool,
    area: Option<&str>,
) -> Result<(), String> {
    if !dynamic {
        return match area {
            Some(_) => Err("AreaClassOverride: needs bDynamicObstacle=true".into()),
            None => Ok(()),
        };
    }
    let area = match area {
        Some(a) => world.nav_defs.area_named(a)?,
        None => OBSTACLE_AREA,
    };
    world.add_component(id, NavObstacleComponent { area });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(half: f64) -> NavModifier {
        let p = |x, y| Vector::new(x, y, 0.0);
        NavModifier::from_points(
            DEFAULT_AREA,
            &[
                p(-half, -half),
                p(half, -half),
                p(half, half),
                p(-half, half),
            ],
        )
    }

    #[test]
    fn a_grown_square_keeps_its_corners_square() {
        let m = square(150.0).grown(34.0);
        assert!(m.axis_aligned());
        for p in &m.footprint {
            assert!((p.x.abs() - 184.0).abs() < 1e-9 && (p.y.abs() - 184.0).abs() < 1e-9);
        }
        assert!(m.strictly_covers(183.0, -183.0));
        assert!(!m.strictly_covers(184.0, 0.0));
    }

    #[test]
    fn a_turned_footprint_is_not_axis_aligned() {
        let p = |x, y| Vector::new(x, y, 0.0);
        let m = NavModifier::from_points(
            DEFAULT_AREA,
            &[p(0.0, -10.0), p(10.0, 0.0), p(0.0, 10.0), p(-10.0, 0.0)],
        );
        assert!(!m.axis_aligned());
        let sq = m.squared(1.0);
        assert_eq!(sq.footprint.len(), 8);
        assert!(sq.strictly_covers(10.5, 0.5));
    }

    #[test]
    fn the_search_estimate_scales_with_the_cheapest_passable_area() {
        let mut defs = NavDefinitions::default();
        defs.areas.push(NavArea {
            name: "Cheap".into(),
            default_cost: 0.25,
            entering_cost: 0.0,
            flags: 1,
            null: false,
        });
        let cheap = defs.areas.len() - 1;
        assert_eq!(AreaCosts::new(&defs.areas, None).lowest_travel(), 0.25);
        let filter = NavQueryFilter {
            excluded: vec![cheap],
            ..NavQueryFilter::default()
        };
        assert_eq!(
            AreaCosts::new(&defs.areas, Some(&filter)).lowest_travel(),
            1.0
        );
    }
}
