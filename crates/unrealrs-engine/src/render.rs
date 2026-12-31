//! Pictures of the world: the play page's flat-shaded view, drawn in Rust so
//! a frame can be looked at without a browser (an agent's screenshot), and
//! written as PNG.
//!
//! [`render`] is a port of the page's `renderFrame` and its software depth
//! buffer (`crates/unrealrs-cli/src/play.html`, between `scene begin` and
//! `scene end`): the same meshes, colours, light, outlines and floor grid, the
//! same arithmetic, and depths kept as 32-bit floats as the page keeps them,
//! so the two draw the same pixels (a test compares them where node is
//! installed).

use unrealrs_core::{Quat, Vector};

use crate::camera::ViewInfo;
use crate::collision::{CollisionResponse, Shape};
use crate::gameplay::{CharacterMovementComponent, ProjectileMovementComponent};
use crate::world::World;

/// What a shape is drawn as, in its own space (Z up).
#[derive(Clone, Debug, PartialEq)]
pub enum DrawGeometry {
    Box {
        half_extent: Vector,
    },
    Sphere {
        radius: f64,
    },
    Capsule {
        radius: f64,
        half_height: f64,
    },
    /// Convex faces (a hull's, or a mesh's triangles).
    Faces(Vec<Vec<Vector>>),
    /// A model (its triangles, each with its material's colour if it has
    /// one), drawn from both sides, without outlines. `file` names it in the
    /// world's model cache, so a page can fetch it once.
    Model {
        file: String,
        model: std::sync::Arc<crate::model::Model>,
    },
}

/// One collision shape to draw, in world space.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawShape {
    pub actor: String,
    pub geometry: DrawGeometry,
    pub centre: Vector,
    pub rotation: Quat,
    pub scale: Vector,
    /// `player`, `pawn`, `body`, `proj` or `static`, or `#rrggbb` from a
    /// `color:rrggbb` tag.
    pub kind: String,
    /// An overlap shape: drawn translucent, unless its actor is tagged `solid`.
    pub overlap: bool,
}

/// Every collision shape in the world that blocks or overlaps something.
pub fn draw_list(world: &World) -> Vec<DrawShape> {
    let mut items = Vec::new();
    for id in world.actor_ids() {
        let Some(actor) = world.actor(id) else {
            continue;
        };
        if actor.hidden {
            continue;
        }
        let kind = if let Some(tag) = actor.tags.iter().find_map(|t| t.strip_prefix("color:")) {
            format!("#{tag}")
        } else if world.player_controller_of(id).is_some() {
            "player".into()
        } else if world.component::<CharacterMovementComponent>(id).is_some() {
            "pawn".into()
        } else if world
            .component::<crate::physics::RigidBodyComponent>(id)
            .is_some()
        {
            "body".into()
        } else if world.component::<ProjectileMovementComponent>(id).is_some() {
            "proj".into()
        } else {
            "static".into()
        };
        // A pickup or the like, tagged `solid`, is drawn opaque though it only overlaps.
        let solid = actor.tags.iter().any(|t| t == "solid");
        let model = world
            .component::<crate::model::ModelComponent>(id)
            .filter(|c| c.model.is_some());
        let mut model_overlaps = false;
        // A skeletal mesh shows its bones, not its collision.
        if let Some(mesh) = world.component::<crate::skeleton::SkeletalMeshComponent>(id) {
            for (centre, rotation, half_extent) in crate::skeleton::bone_boxes(mesh) {
                items.push(DrawShape {
                    actor: actor.name.clone(),
                    geometry: DrawGeometry::Box { half_extent },
                    centre,
                    rotation,
                    scale: Vector::ONE,
                    kind: kind.clone(),
                    overlap: false,
                });
            }
            continue;
        }
        for (shape, t) in world.shapes(id) {
            let Some(t) = t else { continue };
            if let Some(c) = model {
                // An actor showing a model shows it, not its collision (as
                // Unreal hides collision shapes in game); one whose own shape
                // is the model's mesh draws it translucent if that overlaps.
                if c.collides && shape.name.is_empty() {
                    model_overlaps = shape.response == CollisionResponse::Overlap;
                }
                continue;
            }
            // Shapes that ignore everything are not drawn, unless only
            // their actor's collision is off.
            if shape.response == CollisionResponse::Ignore && shape.collision_off.is_none() {
                continue;
            }
            let geometry = match &shape.shape {
                Shape::Box { half_extent } => DrawGeometry::Box {
                    half_extent: *half_extent,
                },
                Shape::Sphere { radius } => DrawGeometry::Sphere { radius: *radius },
                Shape::Capsule {
                    radius,
                    half_height,
                } => DrawGeometry::Capsule {
                    radius: *radius,
                    half_height: *half_height,
                },
                Shape::Convex(hull) => DrawGeometry::Faces(hull.faces().to_vec()),
                Shape::Mesh(mesh) => {
                    let points = mesh.points();
                    DrawGeometry::Faces(
                        mesh.triangles()
                            .iter()
                            .map(|tri| tri.iter().map(|&i| points[i]).collect())
                            .collect(),
                    )
                }
            };
            items.push(DrawShape {
                actor: actor.name.clone(),
                geometry,
                centre: t.translation,
                rotation: t.rotation,
                scale: t.scale,
                kind: kind.clone(),
                overlap: shape.response == CollisionResponse::Overlap && !solid,
            });
        }
        if let Some((c, m)) = model.and_then(|c| Some((c, c.model.as_ref()?))) {
            let t = c.relative.compose(&world.world_transform(id));
            items.push(DrawShape {
                actor: actor.name.clone(),
                geometry: DrawGeometry::Model {
                    file: c.file.clone(),
                    model: std::sync::Arc::clone(m),
                },
                centre: t.translation,
                rotation: t.rotation,
                scale: t.scale,
                kind: kind.clone(),
                overlap: model_overlaps && !solid,
            });
        }
    }
    items
}

/// An RGB picture, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    /// `width * height` pixels.
    pub pixels: Vec<[u8; 3]>,
}

/// JavaScript's `Math.round` (halves up).
fn round(x: f64) -> f64 {
    (x + 0.5).floor()
}

fn channel(x: f64) -> u8 {
    round(x).clamp(0.0, 255.0) as u8
}

/// The page's raster: colours and, per pixel, 1/z of the nearest opaque face.
struct Raster {
    w: usize,
    h: usize,
    px: Vec<[u8; 3]>,
    depth: Vec<f32>,
}

impl Raster {
    fn new(w: usize, h: usize) -> Self {
        Raster {
            w,
            h,
            px: vec![[0; 3]; w * h],
            depth: vec![0.0; w * h],
        }
    }

    fn blend(&mut self, i: usize, rgb: [f64; 3], a: f64) {
        let old = self.px[i];
        let k = 1.0 - a;
        self.px[i] = [
            channel(f64::from(old[0]) * k + rgb[0] * a),
            channel(f64::from(old[1]) * k + rgb[1] * a),
            channel(f64::from(old[2]) * k + rgb[2] * a),
        ];
    }

    fn clear(&mut self, top: [f64; 3], bottom: [f64; 3]) {
        for y in 0..self.h {
            let t = if self.h > 1 {
                y as f64 / (self.h - 1) as f64
            } else {
                0.0
            };
            let c = [
                channel(top[0] + (bottom[0] - top[0]) * t),
                channel(top[1] + (bottom[1] - top[1]) * t),
                channel(top[2] + (bottom[2] - top[2]) * t),
            ];
            self.px[y * self.w..(y + 1) * self.w].fill(c);
        }
        self.depth.fill(0.0);
    }

    /// A convex polygon of `[x, y, 1/z]` corners in pixels (see the page).
    fn polygon(&mut self, pts: &[[f64; 3]], rgb: [f64; 3], alpha: f64, outline: bool) {
        let n = pts.len();
        if n < 3 {
            return;
        }
        let mut area = 0.0;
        for i in 0..n {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            area += a[0] * b[1] - b[0] * a[1];
        }
        if area.is_nan() || area.abs() <= 1e-6 {
            return;
        }
        let sign = if area > 0.0 { 1.0 } else { -1.0 };
        let mut edges: Vec<[f64; 3]> = Vec::with_capacity(n);
        for i in 0..n {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1e-9 {
                continue;
            }
            let ea = (-dy * sign) / len;
            let eb = (dx * sign) / len;
            edges.push([ea, eb, -(ea * a[0] + eb * a[1])]);
        }
        let mut best = 0.0;
        let mut k = 2;
        for (i, p) in pts.iter().enumerate().skip(2) {
            let c = ((pts[1][0] - pts[0][0]) * (p[1] - pts[0][1])
                - (pts[1][1] - pts[0][1]) * (p[0] - pts[0][0]))
                .abs();
            if c > best {
                best = c;
                k = i;
            }
        }
        let (p0, p1, p2) = (pts[0], pts[1], pts[k]);
        let (x1, y1, z1) = (p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]);
        let (x2, y2, z2) = (p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]);
        let det = x1 * y2 - x2 * y1;
        if det.is_nan() || det.abs() <= 1e-12 {
            return;
        }
        let za = (z1 * y2 - z2 * y1) / det;
        let zb = (x1 * z2 - x2 * z1) / det;
        let zc = p0[2] - za * p0[0] - zb * p0[1];
        let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in pts {
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        let y0 = (min_y - 0.5).ceil().max(0.0);
        let y_end = (max_y - 0.5).floor().min(self.h as f64 - 1.0);
        let solid = alpha >= 1.0;
        let colour = [channel(rgb[0]), channel(rgb[1]), channel(rgb[2])];
        let dark_f = [
            round(rgb[0] * 0.7),
            round(rgb[1] * 0.7),
            round(rgb[2] * 0.7),
        ];
        let dark = [channel(dark_f[0]), channel(dark_f[1]), channel(dark_f[2])];
        if y0.is_nan() || y_end.is_nan() || y0 > y_end {
            return;
        }
        for y in (y0 as usize)..=(y_end as usize) {
            let cy = y as f64 + 0.5;
            let (mut lo, mut hi) = (0.0f64, self.w as f64 - 1.0);
            for e in &edges {
                if lo > hi {
                    break;
                }
                let c = e[1] * cy + e[2];
                if e[0] > 1e-12 {
                    lo = lo.max((-c / e[0] - 0.5).ceil());
                } else if e[0] < -1e-12 {
                    hi = hi.min((-c / e[0] - 0.5).floor());
                } else if c < 0.0 {
                    hi = -1.0;
                }
            }
            if lo > hi {
                continue;
            }
            let row = y * self.w;
            for x in (lo as usize)..=(hi as usize) {
                let cx = x as f64 + 0.5;
                let iz = za * cx + zb * cy + zc;
                let i = row + x;
                if iz <= f64::from(self.depth[i]) {
                    continue;
                }
                let edge = outline && edges.iter().any(|e| e[0] * cx + e[1] * cy + e[2] < 1.0);
                if solid {
                    self.depth[i] = iz as f32;
                    self.px[i] = if edge { dark } else { colour };
                } else if edge {
                    self.blend(i, dark_f, alpha);
                } else {
                    self.blend(i, rgb, alpha);
                }
            }
        }
    }

    /// A line from `a` to `b` (`[x, y, 1/z]`), depth-tested and blended.
    fn line(&mut self, a: [f64; 3], b: [f64; 3], rgb: [f64; 3], alpha: f64) {
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let (w, h) = (self.w as f64, self.h as f64);
        for (p, q) in [(-dx, a[0]), (dx, w - a[0]), (-dy, a[1]), (dy, h - a[1])] {
            if p == 0.0 {
                if q < 0.0 {
                    return;
                }
                continue;
            }
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
        if t0.is_nan() || t1.is_nan() || t0 > t1 {
            return;
        }
        let at = |t: f64| [a[0] + dx * t, a[1] + dy * t, a[2] + (b[2] - a[2]) * t];
        let (a, b) = (at(t0), at(t1));
        let steps = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil();
        if steps.is_nan() || steps >= 1e5 {
            return;
        }
        let steps = steps as usize;
        for s in 0..=steps {
            let t = if steps > 0 {
                s as f64 / steps as f64
            } else {
                0.0
            };
            let x = (a[0] + (b[0] - a[0]) * t).floor();
            let y = (a[1] + (b[1] - a[1]) * t).floor();
            if x < 0.0 || y < 0.0 || x >= w || y >= h {
                continue;
            }
            let iz = a[2] + (b[2] - a[2]) * t;
            let i = y as usize * self.w + x as usize;
            if iz * 1.002 < f64::from(self.depth[i]) {
                continue;
            }
            self.blend(i, rgb, alpha);
        }
    }
}

type V3 = [f64; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(a: V3) -> V3 {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let l = if l == 0.0 { 1.0 } else { l };
    [a[0] / l, a[1] / l, a[2] / l]
}
fn v3(v: Vector) -> V3 {
    [v.x, v.y, v.z]
}
fn rotate(q: Quat, v: V3) -> V3 {
    let u = [q.x, q.y, q.z];
    let t = mul(cross(u, v), 2.0);
    add(add(v, mul(t, q.w)), cross(u, t))
}

/// `FRotationMatrix` axes of a pitch, yaw, roll in degrees: forward, right, up.
fn axes(rot: V3) -> [V3; 3] {
    let r = std::f64::consts::PI / 180.0;
    let (sp, cp) = ((rot[0] * r).sin(), (rot[0] * r).cos());
    let (sy, cy) = ((rot[1] * r).sin(), (rot[1] * r).cos());
    let (sr, cr) = ((rot[2] * r).sin(), (rot[2] * r).cos());
    [
        [cp * cy, cp * sy, sp],
        [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, -sr * cp],
        [-(cr * sp * cy + sr * sy), cy * sr - cr * sp * sy, cr * cp],
    ]
}

fn box_mesh(e: V3) -> Vec<Vec<V3>> {
    let mut c = Vec::new();
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                c.push([x * e[0], y * e[1], z * e[2]]);
            }
        }
    }
    let f = [
        [0, 1, 3, 2],
        [4, 6, 7, 5],
        [0, 4, 5, 1],
        [2, 3, 7, 6],
        [0, 2, 6, 4],
        [1, 5, 7, 3],
    ];
    f.iter()
        .map(|q| q.iter().map(|&i| c[i]).collect())
        .collect()
}

fn round_mesh(r: f64, h: f64) -> Vec<Vec<V3>> {
    let (rings, segs) = (8usize, 12usize);
    let half = (h - r).max(0.0);
    let pi = std::f64::consts::PI;
    let mut pts: Vec<Vec<V3>> = Vec::new();
    for i in 0..=rings {
        let a = -pi / 2.0 + (pi * i as f64) / rings as f64;
        let offsets: Vec<f64> = if i < rings / 2 {
            vec![-half]
        } else if i > rings / 2 {
            vec![half]
        } else if half > 0.0 {
            vec![-half, half]
        } else {
            vec![0.0]
        };
        for off in offsets {
            let row = (0..segs)
                .map(|j| {
                    let b = (2.0 * pi * j as f64) / segs as f64;
                    [
                        a.cos() * r * b.cos(),
                        a.cos() * r * b.sin(),
                        a.sin() * r + off,
                    ]
                })
                .collect();
            pts.push(row);
        }
    }
    let mut faces = Vec::new();
    for i in 0..pts.len().saturating_sub(1) {
        for j in 0..segs {
            let k = (j + 1) % segs;
            faces.push(vec![pts[i][j], pts[i][k], pts[i + 1][k], pts[i + 1][j]]);
        }
    }
    faces
}

fn mesh_of(g: &DrawGeometry) -> Vec<Vec<V3>> {
    match g {
        DrawGeometry::Box { half_extent } => box_mesh(v3(*half_extent)),
        DrawGeometry::Sphere { radius } => round_mesh(*radius, *radius),
        DrawGeometry::Capsule {
            radius,
            half_height,
        } => round_mesh(*radius, *half_height),
        DrawGeometry::Faces(faces) => faces
            .iter()
            .map(|f| f.iter().map(|&p| v3(p)).collect())
            .collect(),
        DrawGeometry::Model { model, .. } => model
            .triangles
            .iter()
            .map(|t| t.iter().map(|&i| v3(model.points[i])).collect())
            .collect(),
    }
}

fn base_colour(kind: &str) -> [f64; 3] {
    if let Some(hex) = kind.strip_prefix('#').filter(|h| h.len() == 6) {
        let c = |i: usize| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0));
        return [c(0), c(2), c(4)];
    }
    match kind {
        "player" => [70.0, 150.0, 255.0],
        "pawn" => [230.0, 120.0, 60.0],
        "body" => [200.0, 170.0, 90.0],
        "proj" => [255.0, 70.0, 70.0],
        _ => [150.0, 156.0, 166.0],
    }
}

const NEAR: f64 = 5.0;

/// The shapes drawn from `view` at `width` by `height` pixels, as the play
/// page draws a frame.
pub fn render(shapes: &[DrawShape], view: &ViewInfo, width: usize, height: usize) -> Image {
    let (w, h) = (width.max(1), height.max(1));
    let mut raster = Raster::new(w, h);
    raster.clear([42.0, 63.0, 92.0], [14.0, 18.0, 24.0]);
    let eye = v3(view.location);
    let [fwd, right, up] = axes([view.rotation.pitch, view.rotation.yaw, view.rotation.roll]);
    let (wf, hf) = (w as f64, h as f64);
    let focal = wf / 2.0 / ((view.fov.clamp(5.0, 170.0) * std::f64::consts::PI) / 360.0).tan();
    let to_cam = |p: V3| {
        let d = sub(p, eye);
        [dot(d, right), dot(d, up), dot(d, fwd)]
    };
    let project = |c: V3| {
        [
            wf / 2.0 + (c[0] * focal) / c[2],
            hf / 2.0 - (c[1] * focal) / c[2],
            1.0 / c[2],
        ]
    };
    let clip = |poly: &[V3]| {
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let (ina, inb) = (a[2] >= NEAR, b[2] >= NEAR);
            if ina {
                out.push(a);
            }
            if ina != inb {
                let t = (NEAR - a[2]) / (b[2] - a[2]);
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, NEAR]);
            }
        }
        out
    };
    let light = norm([0.35, 0.25, 0.9]);
    let outline = w >= 320;
    // (depth, corners, colour, alpha, outlined), drawn far to near at the end.
    type Translucent = (f64, Vec<V3>, [f64; 3], f64, bool);
    let mut translucent: Vec<Translucent> = Vec::new();
    for s in shapes {
        let base = base_colour(&s.kind);
        let alpha = if s.overlap { 0.55 } else { 1.0 };
        let centre = v3(s.centre);
        let model = match &s.geometry {
            DrawGeometry::Model { model, .. } => Some(model),
            _ => None,
        };
        let colours = model.map(|m| m.colours());
        for (fi, face) in mesh_of(&s.geometry).into_iter().enumerate() {
            let col = match colours.and_then(|c| c[fi]) {
                Some(c) => [f64::from(c[0]), f64::from(c[1]), f64::from(c[2])],
                None => base,
            };
            let wpts: Vec<V3> = face
                .iter()
                .map(|p| {
                    add(
                        rotate(
                            s.rotation,
                            [p[0] * s.scale.x, p[1] * s.scale.y, p[2] * s.scale.z],
                        ),
                        centre,
                    )
                })
                .collect();
            let mut n = [0.0; 3];
            for i in 0..wpts.len() {
                let (a, b) = (wpts[i], wpts[(i + 1) % wpts.len()]);
                n = add(
                    n,
                    [
                        (a[1] - b[1]) * (a[2] + b[2]),
                        (a[2] - b[2]) * (a[0] + b[0]),
                        (a[0] - b[0]) * (a[1] + b[1]),
                    ],
                );
            }
            if n[0] == 0.0 && n[1] == 0.0 && n[2] == 0.0 {
                continue;
            }
            let mut n = norm(n);
            let mid = mul(
                wpts.iter().fold([0.0; 3], |a, &b| add(a, b)),
                1.0 / wpts.len() as f64,
            );
            if colours.is_some() {
                // Two-sided: the side towards the eye.
                if dot(n, sub(mid, eye)) > 0.0 {
                    n = mul(n, -1.0);
                }
            } else {
                if dot(n, sub(mid, centre)) < 0.0 {
                    n = mul(n, -1.0);
                }
                if dot(n, sub(mid, eye)) >= 0.0 {
                    continue;
                }
            }
            let edged = outline && colours.is_none();
            let cam = clip(&wpts.iter().map(|&p| to_cam(p)).collect::<Vec<_>>());
            if cam.len() < 3 {
                continue;
            }
            let shade = 0.38 + 0.62 * dot(n, light).max(0.0);
            let rgb = [
                round(col[0] * shade),
                round(col[1] * shade),
                round(col[2] * shade),
            ];
            let pts: Vec<V3> = cam.iter().map(|&c| project(c)).collect();
            if alpha < 1.0 {
                let depth = cam.iter().map(|c| c[2]).fold(f64::NEG_INFINITY, f64::max);
                translucent.push((depth, pts, rgb, alpha, edged));
            } else {
                raster.polygon(&pts, rgb, 1.0, edged);
            }
        }
    }
    // A floor grid every 100 cm at z = 0 around the eye, as short segments.
    let (step, reach) = (100.0, 3000i32);
    let gx = round(eye[0] / step) * step;
    let gy = round(eye[1] / step) * step;
    let white = [255.0; 3];
    let mut i = -reach;
    while i <= reach {
        let mut j = -reach;
        while j < reach {
            let (fi, fj) = (f64::from(i), f64::from(j));
            for (a, b) in [
                ([gx + fi, gy + fj, 0.5], [gx + fi, gy + fj + step, 0.5]),
                ([gx + fj, gy + fi, 0.5], [gx + fj + step, gy + fi, 0.5]),
            ] {
                let (ca, cb) = (to_cam(a), to_cam(b));
                if ca[2] < NEAR && cb[2] < NEAR {
                    continue;
                }
                let seg = clip(&[ca, cb, cb]);
                if seg.len() < 2 {
                    continue;
                }
                raster.line(project(seg[0]), project(seg[1]), white, 0.13);
            }
            j += step as i32;
        }
        i += step as i32;
    }
    translucent.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, pts, rgb, alpha, edged) in &translucent {
        raster.polygon(pts, *rgb, *alpha, *edged);
    }
    Image {
        width: w,
        height: h,
        pixels: raster.px,
    }
}

/// A view of the whole scene when there is no player to look through: from
/// above and behind its shapes' middle, looking down 35 degrees along +X.
pub fn overview(shapes: &[DrawShape]) -> ViewInfo {
    let (mut lo, mut hi) = (Vector::ONE * f64::INFINITY, Vector::ONE * f64::NEG_INFINITY);
    for s in shapes {
        lo = Vector::new(
            lo.x.min(s.centre.x),
            lo.y.min(s.centre.y),
            lo.z.min(s.centre.z),
        );
        hi = Vector::new(
            hi.x.max(s.centre.x),
            hi.y.max(s.centre.y),
            hi.z.max(s.centre.z),
        );
    }
    if shapes.is_empty() {
        lo = Vector::ZERO;
        hi = Vector::ZERO;
    }
    let mid = (lo + hi) * 0.5;
    let size = (hi - lo).size().max(400.0);
    let pitch: f64 = -35.0;
    let back = size * 0.9;
    let dir = Vector::new(pitch.to_radians().cos(), 0.0, pitch.to_radians().sin());
    ViewInfo {
        location: mid - dir * back,
        rotation: unrealrs_core::Rotator::new(pitch, 0.0, 0.0),
        fov: 90.0,
    }
}

/// A picture of the world: through `view`, else the player's camera, else
/// [`overview`]. Returns the picture and the view it was taken from.
pub fn screenshot(
    world: &World,
    view: Option<ViewInfo>,
    width: usize,
    height: usize,
) -> (Image, ViewInfo) {
    let shapes = draw_list(world);
    let view = view
        .or_else(|| world.player_view())
        .unwrap_or_else(|| overview(&shapes));
    (render(&shapes, &view, width, height), view)
}

// ---------------------------------------------------------------------------
// PNG.

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (n, slot) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = table[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += u32::from(x);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

/// Writes bits least significant first, as deflate packs them.
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.acc |= u64::from(value) << self.n;
        self.n += count;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    /// A Huffman code, most significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            rev |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(rev, len);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// A literal or length symbol in deflate's fixed Huffman code.
fn fixed_literal(bits: &mut Bits, sym: u32) {
    match sym {
        0..=143 => bits.code(0x30 + sym, 8),
        144..=255 => bits.code(0x190 + sym - 144, 9),
        256..=279 => bits.code(sym - 256, 7),
        _ => bits.code(0xC0 + sym - 280, 8),
    }
}

const LENGTH_BASE: [u32; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u32; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Deflate with the fixed Huffman code and greedy LZ77 matches (the previous
/// byte's position for each 3-byte hash, and the pixel and row before).
fn deflate(data: &[u8], stride: usize) -> Vec<u8> {
    let mut bits = Bits {
        out: Vec::new(),
        acc: 0,
        n: 0,
    };
    bits.put(1, 1); // the last block
    bits.put(1, 2); // fixed Huffman codes
    const HASH: usize = 1 << 15;
    let mut head = vec![usize::MAX; HASH];
    let hash = |i: usize| -> usize {
        let v = (u32::from(data[i]) << 16) | (u32::from(data[i + 1]) << 8) | u32::from(data[i + 2]);
        (v.wrapping_mul(2_654_435_761) >> 17) as usize & (HASH - 1)
    };
    let match_len = |a: usize, b: usize| -> usize {
        let max = (data.len() - b).min(258);
        let mut n = 0;
        while n < max && data[a + n] == data[b + n] {
            n += 1;
        }
        n
    };
    let mut i = 0;
    while i < data.len() {
        let mut best = (0usize, 0usize);
        if i + 3 <= data.len() {
            let h = hash(i);
            let mut candidates = [head[h], i.wrapping_sub(3), i.wrapping_sub(stride)];
            candidates.sort_unstable();
            for c in candidates {
                if c < i && i - c <= 32768 {
                    let n = match_len(c, i);
                    if n > best.0 {
                        best = (n, i - c);
                    }
                }
            }
            head[h] = i;
        }
        if best.0 >= 3 {
            let (len, dist) = (best.0 as u32, best.1 as u32);
            let li = LENGTH_BASE.iter().rposition(|&b| b <= len).unwrap_or(0);
            fixed_literal(&mut bits, 257 + li as u32);
            bits.put(len - LENGTH_BASE[li], LENGTH_EXTRA[li]);
            let di = DIST_BASE.iter().rposition(|&b| b <= dist).unwrap_or(0);
            bits.code(di as u32, 5);
            bits.put(dist - DIST_BASE[di], DIST_EXTRA[di]);
            // Remember the matched positions' hashes too, sparsely.
            let end = i + best.0;
            let mut j = i + 1;
            while j + 3 <= data.len() && j < end {
                head[hash(j)] = j;
                j += 4;
            }
            i = end;
        } else {
            fixed_literal(&mut bits, u32::from(data[i]));
            i += 1;
        }
    }
    fixed_literal(&mut bits, 256);
    bits.finish()
}

/// The image as a PNG file (8-bit RGB).
pub fn encode_png(image: &Image) -> Vec<u8> {
    let (w, h) = (image.width, image.height);
    let stride = w * 3 + 1;
    let mut raw = Vec::with_capacity(stride * h);
    for row in image.pixels.chunks(w.max(1)).take(h) {
        raw.push(0); // filter: none
        for p in row {
            raw.extend_from_slice(p);
        }
    }
    let mut z = vec![0x78, 0x01];
    z.extend(deflate(&raw, stride));
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |kind: &[u8; 4], body: &[u8]| {
        png.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(body);
        png.extend_from_slice(&c);
        png.extend_from_slice(&crc32(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    png
}

/// Base64 (standard alphabet, padded), for sending a PNG as text.
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (k, shift) in [18, 12, 6, 0].iter().enumerate() {
            if k <= chunk.len() {
                out.push(A[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inflates a zlib stream that uses only fixed-Huffman blocks, to check
    /// `deflate` round-trips.
    fn inflate_fixed(z: &[u8]) -> Vec<u8> {
        let data = &z[2..z.len() - 4];
        let mut pos = 0usize;
        let bit = |pos: &mut usize| -> u32 {
            let b = (data[*pos / 8] >> (*pos % 8)) & 1;
            *pos += 1;
            u32::from(b)
        };
        let bits = |pos: &mut usize, n: u32| -> u32 {
            let mut v = 0;
            for i in 0..n {
                v |= bit(pos) << i;
            }
            v
        };
        let code = |pos: &mut usize, n: u32| -> u32 {
            let mut v = 0;
            for _ in 0..n {
                v = (v << 1) | bit(pos);
            }
            v
        };
        assert_eq!(bits(&mut pos, 1), 1);
        assert_eq!(bits(&mut pos, 2), 1);
        let mut out: Vec<u8> = Vec::new();
        loop {
            let mut c = code(&mut pos, 7);
            let sym = if c <= 0x17 {
                c + 256
            } else {
                c = (c << 1) | bit(&mut pos);
                if (0x30..=0xBF).contains(&c) {
                    c - 0x30
                } else if (0xC0..=0xC7).contains(&c) {
                    c - 0xC0 + 280
                } else {
                    c = (c << 1) | bit(&mut pos);
                    c - 0x190 + 144
                }
            };
            match sym {
                0..=255 => out.push(sym as u8),
                256 => break,
                _ => {
                    let li = (sym - 257) as usize;
                    let len = LENGTH_BASE[li] + bits(&mut pos, LENGTH_EXTRA[li]);
                    let di = code(&mut pos, 5) as usize;
                    let dist = DIST_BASE[di] + bits(&mut pos, DIST_EXTRA[di]);
                    for _ in 0..len {
                        out.push(out[out.len() - dist as usize]);
                    }
                }
            }
        }
        assert_eq!(&z[z.len() - 4..], &adler32(&out).to_be_bytes());
        out
    }

    #[test]
    fn deflate_round_trips_and_compresses_flat_pictures() {
        let mut data: Vec<u8> = (0..20_000u32).map(|i| (i / 700 % 7) as u8 * 30).collect();
        data.extend((0..3000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8));
        let mut z = vec![0x78, 0x01];
        z.extend(deflate(&data, 301));
        z.extend_from_slice(&adler32(&data).to_be_bytes());
        assert_eq!(inflate_fixed(&z), data);
        assert!(z.len() < 6000, "{}", z.len());
    }

    #[test]
    fn png_has_its_signature_chunks_and_crcs() {
        let image = Image {
            width: 2,
            height: 1,
            pixels: vec![[255, 0, 0], [0, 0, 255]],
        };
        let png = encode_png(&image);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        assert!(png.ends_with(&[0xAE, 0x42, 0x60, 0x82]));
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn a_box_in_front_of_the_eye_is_drawn_lit_in_the_middle() {
        let shapes = vec![DrawShape {
            actor: "B".into(),
            geometry: DrawGeometry::Box {
                half_extent: Vector::new(50.0, 50.0, 50.0),
            },
            centre: Vector::new(500.0, 0.0, 0.0),
            rotation: Quat::default(),
            scale: Vector::ONE,
            kind: "#ff0000".into(),
            overlap: false,
        }];
        let view = ViewInfo {
            location: Vector::ZERO,
            rotation: unrealrs_core::Rotator::default(),
            fov: 90.0,
        };
        let img = render(&shapes, &view, 64, 48);
        let mid = img.pixels[24 * 64 + 32];
        // Its -X face, lit at 0.38 (it faces away from the light).
        assert_eq!(mid, [97, 0, 0]);
        // The corner is the sky's gradient.
        assert_eq!(img.pixels[0], [42, 63, 92]);
    }
}
