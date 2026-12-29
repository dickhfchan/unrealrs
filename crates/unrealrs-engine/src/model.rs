//! Model files: Wavefront OBJ (with its MTL materials) and glTF 2.0 (`.gltf`
//! and binary `.glb`), read into one triangle mesh with a colour per material.
//!
//! The axes, units and triangulation are those Unreal's own importers give
//! (UE 5.8.4's Interchange importers with their default settings, as recorded
//! by `conformance/unreal/import/import.sh`):
//!
//! * OBJ: a point `x y z` becomes `(x, -y, z)` cm. A triangle stays as
//!   written; a polygon is ear-clipped (see `ear_clip`), convex or not.
//! * glTF: every node's transform is baked into the one mesh (the scene's
//!   meshes combined), and a point `(x, y, z)` m becomes `(100x, 100z, 100y)` cm.
//! * Materials: an MTL's `Kd` and a glTF material's `baseColorFactor` are the
//!   colour (linear), in the order the triangles first use them. An MTL's
//!   `map_Kd` texture replaces its `Kd` (Unreal's `DiffuseColorMap`); a glTF
//!   `baseColorTexture` is multiplied by its factor. Textures are PNG or
//!   JPEG ([`crate::image`]).
//! * UVs: an OBJ's `vt u v` becomes `(u, 1 - v)`; a glTF's `TEXCOORD_0` stays.
//! * Normals: a glTF's `NORMAL` stays (in Unreal's axes); without one each
//!   triangle is flat. An OBJ's are made, whatever its `vn` lines say: each
//!   corner's is the mean of the face normals around its point, weighted by
//!   the faces' areas and their angles there, over the faces it reaches
//!   across soft edges: an edge is hard where the faces' `vn` indices differ
//!   at either end. `s` lines and UV seams change nothing.
//!
//! A triangle is drawn in one colour: its material's, times its texture
//! averaged over the triangle. Skins and animation are not read.

use std::sync::Arc;

use unrealrs_core::{Json, Rotator, Transform, Value, Vector};

use crate::image::Texture;
use crate::trimesh::TriMesh;
use crate::world::{ActorId, Component, World};

/// The most triangles one model may have.
pub const MAX_TRIANGLES: usize = 200_000;

/// A material: its name, its base colour (linear RGB 0..1) and the texture
/// that colour multiplies, if it has one.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    pub colour: [f64; 3],
    pub texture: Option<Arc<Texture>>,
}

/// `sides` points round a circle of radius `r` at height `z`, from +x.
fn basic_ring(sides: usize, z: f64, r: f64) -> Vec<Vector> {
    (0..sides)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / sides as f64;
            Vector::new(r * a.cos(), r * a.sin(), z)
        })
        .collect()
}

/// Where the engine's basic shapes are, as `model=` names them.
pub const BASIC_SHAPES: &str = "/Engine/BasicShapes/";

/// One triangle mesh, in cm and Unreal's axes, with a material per triangle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub points: Vec<Vector>,
    pub triangles: Vec<[usize; 3]>,
    pub materials: Vec<Material>,
    /// Per triangle: its material, if it has one.
    pub triangle_material: Vec<Option<usize>>,
    /// Per triangle, per corner: its UV, `(0, 0)` the texture's top-left
    /// corner; `(0, 0)` where the file gives none.
    pub uvs: Vec<[[f64; 2]; 3]>,
    /// Per triangle, per corner: its unit normal.
    pub normals: Vec<[Vector; 3]>,
    /// Per triangle: its display colour (sRGB), if it has a material.
    face_colours: Vec<Option<[u8; 3]>>,
}

/// Reads a file a model names (an OBJ's `mtllib`, a glTF's buffers), relative
/// to the model's own file.
pub type ReadFile<'a> = dyn Fn(&str) -> Result<Vec<u8>, String> + 'a;

impl Model {
    /// Reads `file` by its extension (`.obj`, `.gltf` or `.glb`); `read` reads
    /// it and the files it names, relative to its folder.
    pub fn load(file: &str, read: &ReadFile) -> Result<Model, String> {
        if let Some(shape) = file.strip_prefix(BASIC_SHAPES) {
            return Model::basic_shape(shape).ok_or_else(|| {
                format!("{file}: no such basic shape (Cube, Sphere, Cylinder, Cone, Plane)")
            });
        }
        let bytes = read(file)?;
        let dir = match file.rfind(['/', '\\']) {
            Some(i) => &file[..=i],
            None => "",
        };
        let near = |name: &str| read(&format!("{dir}{name}"));
        let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let model = match ext.as_str() {
            "obj" => {
                let text = String::from_utf8(bytes).map_err(|_| "obj: not UTF-8 text")?;
                Model::from_obj(&text, &near)
            }
            "gltf" => {
                let text = String::from_utf8(bytes).map_err(|_| "gltf: not UTF-8 text")?;
                Model::from_gltf(&text, None, &near)
            }
            "glb" => Model::from_glb(&bytes, &near),
            _ => Err(format!(
                "unknown model format '.{ext}': give an .obj, .gltf or .glb file"
            )),
        };
        model.map_err(|e| format!("{file}: {e}"))
    }

    /// A Wavefront OBJ (`v`, `vt`, `vn`, `f`, `usemtl`, `mtllib`); `read`
    /// reads its MTL files and their textures.
    pub fn from_obj(text: &str, read: &ReadFile) -> Result<Model, String> {
        let mut points = Vec::new();
        let mut texcoords: Vec<[f64; 2]> = Vec::new();
        let mut normal_count = 0usize;
        let mut triangles = Vec::new();
        let mut triangle_material = Vec::new();
        let mut uvs = Vec::new();
        // Per triangle, per corner: its vn index, which splits smoothing.
        let mut corner_normal: Vec<[Option<usize>; 3]> = Vec::new();
        let mut library: Vec<Material> = Vec::new();
        let mut used: Vec<Material> = Vec::new();
        let mut current: Option<usize> = None;
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("");
            let mut words = line.split_whitespace();
            let bad = |what: &str| format!("obj line {}: {what}", n + 1);
            match words.next() {
                Some("v") => {
                    let xyz: Vec<f64> = words
                        .take(3)
                        .map(str::parse)
                        .collect::<Result<_, _>>()
                        .map_err(|_| bad("expected v x y z"))?;
                    match xyz[..] {
                        [x, y, z] => points.push(Vector::new(x, -y, z)),
                        _ => return Err(bad("expected v x y z")),
                    }
                }
                Some("vt") => {
                    let uv: Vec<f64> = words
                        .take(2)
                        .map(str::parse)
                        .collect::<Result<_, _>>()
                        .map_err(|_| bad("expected vt u v"))?;
                    match uv[..] {
                        [u, v] => texcoords.push([u, 1.0 - v]),
                        [u] => texcoords.push([u, 1.0]),
                        _ => return Err(bad("expected vt u v")),
                    }
                }
                Some("vn") => normal_count += 1,
                Some("f") => {
                    let corners = words
                        .map(|w| {
                            obj_corner(w, points.len(), texcoords.len(), normal_count)
                                .ok_or_else(|| bad("bad face corner"))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    if corners.len() < 3 {
                        return Err(bad("a face needs three corners"));
                    }
                    let ring: Vec<Vector> = corners.iter().map(|c| points[c.0]).collect();
                    let slots: Vec<usize> = (0..corners.len()).collect();
                    for t in ear_clip(&ring, &slots) {
                        let c = t.map(|k| corners[k]);
                        triangles.push(c.map(|c| c.0));
                        uvs.push(c.map(|c| c.1.map_or([0.0; 2], |i| texcoords[i])));
                        corner_normal.push(c.map(|c| c.2));
                        triangle_material.push(current);
                    }
                    if triangles.len() > MAX_TRIANGLES {
                        return Err(format!("more than {MAX_TRIANGLES} triangles"));
                    }
                }
                Some("mtllib") => {
                    let name = words.collect::<Vec<_>>().join(" ");
                    let bytes = read(&name).map_err(|e| bad(&format!("mtllib: {e}")))?;
                    let text = String::from_utf8(bytes).map_err(|_| bad("mtl: not UTF-8"))?;
                    // Its textures are named relative to the MTL file.
                    let dir = match name.rfind(['/', '\\']) {
                        Some(i) => &name[..=i],
                        None => "",
                    };
                    let near = |file: &str| read(&format!("{dir}{file}"));
                    library.extend(parse_mtl(&text, &near).map_err(|e| format!("{name}: {e}"))?);
                }
                Some("usemtl") => {
                    let name = words.collect::<Vec<_>>().join(" ");
                    current = Some(match used.iter().position(|m| m.name == name) {
                        Some(i) => i,
                        None => {
                            let found = library.iter().rev().find(|m| m.name == name);
                            used.push(Material {
                                name,
                                colour: found.map_or([0.5; 3], |m| m.colour),
                                texture: found.and_then(|m| m.texture.clone()),
                            });
                            used.len() - 1
                        }
                    });
                }
                _ => {}
            }
        }
        let normals = obj_normals(&points, &triangles, &corner_normal);
        Model {
            points,
            triangles,
            materials: used,
            triangle_material,
            uvs,
            normals,
            face_colours: Vec::new(),
        }
        .finish()
    }

    /// A glTF 2.0 document; `bin` is a `.glb`'s binary chunk, and `read`
    /// reads the files its buffers name.
    pub fn from_gltf(text: &str, bin: Option<&[u8]>, read: &ReadFile) -> Result<Model, String> {
        let doc = Json::parse(text).map_err(|e| format!("gltf: {e}"))?;
        if let Some(required) = doc.get("extensionsRequired").and_then(Json::as_array) {
            if let Some(ext) = required.first().and_then(Json::as_str) {
                return Err(format!(
                    "gltf: needs the extension {ext}, which is not read"
                ));
            }
        }
        let buffers = list(&doc, "buffers")
            .iter()
            .enumerate()
            .map(|(i, b)| match b.get("uri").and_then(Json::as_str) {
                Some(uri) => match uri.strip_prefix("data:") {
                    Some(data) => {
                        let (_, encoded) = data
                            .split_once(";base64,")
                            .ok_or("gltf: a data URI that is not base64")?;
                        base64_decode(encoded).ok_or_else(|| "gltf: bad base64".to_string())
                    }
                    None => read(&percent_decode(uri)),
                },
                None if i == 0 => bin
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| "gltf: buffer 0 has no uri".to_string()),
                None => Err(format!("gltf: buffer {i} has no uri")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let reader = Accessors {
            doc: &doc,
            buffers: &buffers,
        };
        let nodes = list(&doc, "nodes");
        let roots: Vec<usize> = match doc.get("scenes").and_then(Json::as_array) {
            Some(scenes) if !scenes.is_empty() => {
                let s = doc.get("scene").and_then(Json::as_f64).unwrap_or(0.0) as usize;
                let scene = scenes.get(s).ok_or("gltf: no such scene")?;
                indices(scene.get("nodes"))
            }
            _ => {
                let children: Vec<usize> = nodes
                    .iter()
                    .flat_map(|n| indices(n.get("children")))
                    .collect();
                (0..nodes.len()).filter(|i| !children.contains(i)).collect()
            }
        };
        let mut out = Model::default();
        let mut used: Vec<usize> = Vec::new();
        let mut stack: Vec<(usize, Mat4, usize)> =
            roots.iter().rev().map(|&r| (r, IDENTITY, 0)).collect();
        while let Some((index, parent, depth)) = stack.pop() {
            if depth > 64 {
                return Err("gltf: nodes nest too deeply".into());
            }
            let node = nodes.get(index).ok_or("gltf: no such node")?;
            let world = mat_mul(&parent, &node_matrix(node)?);
            if let Some(m) = node.get("mesh").and_then(Json::as_f64) {
                let mesh = list(&doc, "meshes")
                    .get(m as usize)
                    .ok_or("gltf: no such mesh")?;
                for prim in mesh
                    .get("primitives")
                    .and_then(Json::as_array)
                    .unwrap_or(&[])
                {
                    let material = match prim.get("material").and_then(Json::as_f64) {
                        Some(i) => {
                            let i = i as usize;
                            Some(match used.iter().position(|&u| u == i) {
                                Some(p) => p,
                                None => {
                                    used.push(i);
                                    used.len() - 1
                                }
                            })
                        }
                        None => None,
                    };
                    out.add_primitive(&reader, prim, &world, material)?;
                }
            }
            for &child in indices(node.get("children")).iter().rev() {
                stack.push((child, world, depth + 1));
            }
        }
        let materials = list(&doc, "materials");
        out.materials = used
            .iter()
            .map(|&i| {
                let m = materials.get(i).ok_or("gltf: no such material")?;
                let pbr = m.get("pbrMetallicRoughness");
                let factor = pbr
                    .and_then(|p| p.get("baseColorFactor"))
                    .map(numbers)
                    .unwrap_or_default();
                let texture = match pbr
                    .and_then(|p| p.get("baseColorTexture"))
                    .and_then(|t| t.get("index"))
                    .and_then(Json::as_f64)
                {
                    Some(t) => Some(Arc::new(gltf_texture(&doc, &buffers, t as usize, read)?)),
                    None => None,
                };
                Ok(Material {
                    name: m
                        .get("name")
                        .and_then(Json::as_str)
                        .map_or_else(|| format!("Material_{i}"), str::to_string),
                    colour: match factor[..] {
                        [r, g, b, ..] => [r, g, b],
                        _ => [1.0; 3],
                    },
                    texture,
                })
            })
            .collect::<Result<_, String>>()?;
        out.finish()
    }

    /// A binary glTF (`.glb`): its JSON chunk and binary chunk.
    pub fn from_glb(bytes: &[u8], read: &ReadFile) -> Result<Model, String> {
        let word = |at: usize| -> Option<u32> {
            Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
        };
        if bytes.get(..4) != Some(b"glTF") || word(4) != Some(2) {
            return Err("glb: not a glTF 2.0 binary".into());
        }
        let (mut json, mut bin) = (None, None);
        let mut at = 12;
        while let (Some(len), Some(kind)) = (word(at), word(at + 4)) {
            let body = bytes
                .get(at + 8..at + 8 + len as usize)
                .ok_or("glb: a chunk runs past the end")?;
            match &kind.to_le_bytes() {
                b"JSON" => json = Some(body),
                b"BIN\0" => bin = Some(body),
                _ => {}
            }
            at += 8 + len as usize;
        }
        let json = json.ok_or("glb: no JSON chunk")?;
        let text = std::str::from_utf8(json).map_err(|_| "glb: JSON chunk not UTF-8")?;
        Model::from_gltf(text, bin, read)
    }

    /// One of the engine's basic shapes (`/Engine/BasicShapes/<name>`), 100 cm
    /// across and centred on its origin: `Cube`, `Sphere` (radius 50),
    /// `Cylinder` and `Cone` (radius 50, 100 tall, the cone's tip up) and
    /// `Plane` (100 by 100, facing up). They have no material, so they show
    /// the actor's colour (`tag=color:rrggbb`).
    pub fn basic_shape(name: &str) -> Option<Model> {
        // As many sides as Unreal's (`recordings/basic_shapes.jsonl`): the
        // cylinder 32, the cone 24, the sphere 32 round by 15 rings.
        let sides = match name.to_ascii_lowercase().as_str() {
            "cone" => 24,
            _ => 32,
        };
        let ring = |z: f64, r: f64| basic_ring(sides, z, r);
        let mut points: Vec<Vector> = Vec::new();
        let mut quads: Vec<Vec<usize>> = Vec::new();
        let add = |points: &mut Vec<Vector>, p: &[Vector]| -> Vec<usize> {
            let first = points.len();
            points.extend_from_slice(p);
            (first..points.len()).collect()
        };
        match name.to_ascii_lowercase().as_str() {
            "cube" => {
                for i in 0..8 {
                    let c = |bit: usize| if i & bit == 0 { -50.0 } else { 50.0 };
                    points.push(Vector::new(c(1), c(2), c(4)));
                }
                for f in [
                    [0, 1, 3, 2],
                    [4, 5, 7, 6],
                    [0, 1, 5, 4],
                    [2, 3, 7, 6],
                    [0, 2, 6, 4],
                    [1, 3, 7, 5],
                ] {
                    quads.push(f.to_vec());
                }
            }
            "plane" => {
                let p = [(-50.0, -50.0), (50.0, -50.0), (50.0, 50.0), (-50.0, 50.0)];
                let corners: Vec<Vector> = p.iter().map(|&(x, y)| Vector::new(x, y, 0.0)).collect();
                quads.push(add(&mut points, &corners));
            }
            "cylinder" | "cone" => {
                let top_r = if name.eq_ignore_ascii_case("cone") {
                    0.0
                } else {
                    50.0
                };
                let bottom = add(&mut points, &ring(-50.0, 50.0));
                quads.push(bottom.clone());
                if top_r > 0.0 {
                    let top = add(&mut points, &ring(50.0, top_r));
                    quads.push(top.clone());
                    for i in 0..sides {
                        let j = (i + 1) % sides;
                        quads.push(vec![bottom[i], bottom[j], top[j], top[i]]);
                    }
                } else {
                    let tip = add(&mut points, &[Vector::new(0.0, 0.0, 50.0)])[0];
                    for i in 0..sides {
                        quads.push(vec![bottom[i], bottom[(i + 1) % sides], tip]);
                    }
                }
            }
            "sphere" => {
                const RINGS: usize = 16;
                let south = add(&mut points, &[Vector::new(0.0, 0.0, -50.0)])[0];
                let rings: Vec<Vec<usize>> = (1..RINGS)
                    .map(|k| {
                        let a = std::f64::consts::PI * (k as f64 / RINGS as f64 - 0.5);
                        add(&mut points, &ring(50.0 * a.sin(), 50.0 * a.cos()))
                    })
                    .collect();
                let north = add(&mut points, &[Vector::new(0.0, 0.0, 50.0)])[0];
                for i in 0..sides {
                    let j = (i + 1) % sides;
                    quads.push(vec![south, rings[0][i], rings[0][j]]);
                    quads.push(vec![north, rings[RINGS - 2][i], rings[RINGS - 2][j]]);
                    for r in rings.windows(2) {
                        quads.push(vec![r[0][i], r[0][j], r[1][j], r[1][i]]);
                    }
                }
            }
            _ => return None,
        }
        let mut model = Model {
            points,
            ..Model::default()
        };
        for face in quads {
            for k in 1..face.len() - 1 {
                let [a, mut b, mut c] = [face[0], face[k], face[k + 1]];
                let (pa, pb, pc) = (model.points[a], model.points[b], model.points[c]);
                // Wound so the face normal points out (up, for the plane).
                let out = if name.eq_ignore_ascii_case("plane") {
                    Vector::new(0.0, 0.0, 1.0)
                } else {
                    (pa + pb + pc) * (1.0 / 3.0)
                };
                if face_normal(pa, pb, pc).dot(out) < 0.0 {
                    std::mem::swap(&mut b, &mut c);
                }
                let n = face_normal(model.points[a], model.points[b], model.points[c]);
                model.triangles.push([a, b, c]);
                model.normals.push([n; 3]);
                model.uvs.push([[0.0; 2]; 3]);
                model.triangle_material.push(None);
            }
        }
        model.finish().ok()
    }

    /// The simple collision Unreal's basic shape `name` carries, at `scale`
    /// (`recordings/basic_shapes.jsonl`): the cube a box, the sphere a sphere
    /// (a hull of its points if scaled unevenly), the cylinder a 32-sided
    /// prism, the cone a hull of its 24-sided base and tip (Unreal splits it
    /// into four hulls whose union is that), the plane a box with no depth.
    pub fn basic_collision(name: &str, scale: Vector) -> Option<crate::collision::Shape> {
        use crate::collision::{Hull, Shape};
        let s = Vector::new(scale.x.abs(), scale.y.abs(), scale.z.abs());
        let hull = |points: Vec<Vector>| -> Option<Shape> {
            let scaled: Vec<Vector> = points
                .into_iter()
                .map(|p| Vector::new(p.x * s.x, p.y * s.y, p.z * s.z))
                .collect();
            Some(Shape::Convex(Arc::new(Hull::new(&scaled).ok()?)))
        };
        match name.to_ascii_lowercase().as_str() {
            "cube" => Some(Shape::Box {
                half_extent: s * 50.0,
            }),
            "plane" => Some(Shape::Box {
                half_extent: Vector::new(50.0 * s.x, 50.0 * s.y, 0.0),
            }),
            "sphere" if s.x == s.y && s.y == s.z => Some(Shape::Sphere { radius: 50.0 * s.x }),
            "sphere" => hull(Model::basic_shape(name)?.points),
            "cylinder" => {
                let mut points = basic_ring(32, -50.0, 50.0);
                points.extend(basic_ring(32, 50.0, 50.0));
                hull(points)
            }
            "cone" => {
                let mut points = basic_ring(24, -50.0, 50.0);
                points.push(Vector::new(0.0, 0.0, 50.0));
                hull(points)
            }
            _ => None,
        }
    }

    /// Checks a model read from a file and works out its face colours.
    fn finish(mut self) -> Result<Model, String> {
        if self.triangles.is_empty() {
            return Err("no triangles".into());
        }
        if self.triangles.len() > MAX_TRIANGLES {
            return Err(format!("more than {MAX_TRIANGLES} triangles"));
        }
        let finite = |v: &Vector| v.x.is_finite() && v.y.is_finite() && v.z.is_finite();
        if !self.points.iter().all(finite) {
            return Err("a point that is not a finite number".into());
        }
        let n = self.triangles.len();
        if self.uvs.len() != n || self.normals.len() != n || self.triangle_material.len() != n {
            return Err("per-triangle data of the wrong length".into());
        }
        if !self.uvs.iter().flatten().flatten().all(|u| u.is_finite())
            || !self.normals.iter().flatten().all(finite)
        {
            return Err("a UV or normal that is not a finite number".into());
        }
        self.face_colours = (0..n)
            .map(|i| {
                let m = self.materials.get(self.triangle_material[i]?)?;
                let mut c = m.colour;
                if let Some(t) = &m.texture {
                    let mean = texture_mean(t, &self.uvs[i]);
                    for k in 0..3 {
                        c[k] *= mean[k];
                    }
                }
                Some([srgb(c[0]), srgb(c[1]), srgb(c[2])])
            })
            .collect();
        Ok(self)
    }

    /// Its triangles as a static collision mesh.
    pub fn trimesh(&self) -> Result<TriMesh, String> {
        TriMesh::new(self.points.clone(), &self.triangles)
    }

    /// The display colour (sRGB) of triangle `i`, if it has a material: the
    /// material's colour times its texture averaged over the triangle.
    pub fn colour(&self, i: usize) -> Option<[u8; 3]> {
        self.face_colours.get(i).copied().flatten()
    }

    /// Every triangle's display colour, as [`Model::colour`] gives it.
    pub fn colours(&self) -> &[Option<[u8; 3]>] {
        &self.face_colours
    }

    /// The model for a renderer, as JSON: `{"p":[[x,y,z],...] points,
    /// "t":[[a,b,c],...] triangles,"fc":[[r,g,b]|null,...] their colours}`.
    pub fn to_json(&self) -> String {
        use std::fmt::Write;
        let num = unrealrs_core::num;
        let mut out = String::from("{\"p\":[");
        for (i, p) in self.points.iter().enumerate() {
            let sep = if i == 0 { "" } else { "," };
            let _ = write!(out, "{sep}[{},{},{}]", num(p.x), num(p.y), num(p.z));
        }
        out.push_str("],\"t\":[");
        for (i, [a, b, c]) in self.triangles.iter().enumerate() {
            let sep = if i == 0 { "" } else { "," };
            let _ = write!(out, "{sep}[{a},{b},{c}]");
        }
        out.push_str("],\"fc\":[");
        for (i, c) in self.colours().iter().enumerate() {
            out.push_str(if i == 0 { "" } else { "," });
            match c {
                Some([r, g, b]) => {
                    let _ = write!(out, "[{r},{g},{b}]");
                }
                None => out.push_str("null"),
            }
        }
        out.push_str("]}");
        out
    }

    /// The bounds' min and max corners.
    pub fn bounds(&self) -> (Vector, Vector) {
        let mut lo = Vector::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = Vector::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in &self.points {
            lo = Vector::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = Vector::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
        (lo, hi)
    }

    /// One line about it: triangles, bounds and materials.
    pub fn describe(&self) -> String {
        let (lo, hi) = self.bounds();
        let materials: Vec<String> = self
            .materials
            .iter()
            .map(|m| match &m.texture {
                Some(t) => format!("{} (texture {}x{})", m.name, t.width, t.height),
                None => m.name.clone(),
            })
            .collect();
        format!(
            "{} triangles, bounds {:.1},{:.1},{:.1} to {:.1},{:.1},{:.1}, materials [{}]",
            self.triangles.len(),
            lo.x,
            lo.y,
            lo.z,
            hi.x,
            hi.y,
            hi.z,
            materials.join(", ")
        )
    }

    /// A glTF primitive's triangles, placed by `world` and turned into Unreal's
    /// axes and cm.
    fn add_primitive(
        &mut self,
        reader: &Accessors,
        prim: &Json,
        world: &Mat4,
        material: Option<usize>,
    ) -> Result<(), String> {
        let mode = prim.get("mode").and_then(Json::as_f64).unwrap_or(4.0) as u32;
        if !matches!(mode, 4..=6) {
            return Ok(()); // points and lines have no faces
        }
        let attribute = |name: &str| {
            prim.get("attributes")
                .and_then(|a| a.get(name))
                .and_then(Json::as_f64)
                .map(|i| i as usize)
        };
        let position = attribute("POSITION").ok_or("gltf: a primitive without POSITION")?;
        let corners = reader.floats(position, 3)?;
        let base = self.points.len();
        for p in corners.as_chunks::<3>().0 {
            let q = transform_point(world, [p[0], p[1], p[2]]);
            self.points
                .push(Vector::new(q[0] * 100.0, q[2] * 100.0, q[1] * 100.0));
        }
        let count = self.points.len() - base;
        // Normals turn with the node (by its inverse transpose) into Unreal's axes.
        let normals: Option<Vec<Vector>> = match attribute("NORMAL") {
            Some(a) => {
                let n = reader.floats(a, 3)?;
                if n.len() != count * 3 {
                    return Err("gltf: NORMAL and POSITION counts differ".into());
                }
                let inv = normal_matrix(world);
                Some(
                    n.as_chunks::<3>()
                        .0
                        .iter()
                        .map(|v| {
                            let w = mul3(&inv, [v[0], v[1], v[2]]);
                            unit(Vector::new(w[0], w[2], w[1]))
                        })
                        .collect(),
                )
            }
            None => None,
        };
        let uvs: Option<Vec<[f64; 2]>> = match attribute("TEXCOORD_0") {
            Some(a) => {
                let t = reader.normalized(a, 2)?;
                if t.len() != count * 2 {
                    return Err("gltf: TEXCOORD_0 and POSITION counts differ".into());
                }
                Some(t.as_chunks::<2>().0.to_vec())
            }
            None => None,
        };
        let index: Vec<usize> = match prim.get("indices").and_then(Json::as_f64) {
            Some(i) => reader.indices(i as usize)?,
            None => (0..count).collect(),
        };
        if index.iter().any(|&i| i >= count) {
            return Err("gltf: an index past the primitive's points".into());
        }
        let points = &self.points;
        let (triangles, triangle_material) = (&mut self.triangles, &mut self.triangle_material);
        let (out_uvs, out_normals) = (&mut self.uvs, &mut self.normals);
        let mut push = |a: usize, b: usize, c: usize| {
            let tri = [base + a, base + b, base + c];
            triangles.push(tri);
            triangle_material.push(material);
            out_uvs.push(match &uvs {
                Some(t) => [t[a], t[b], t[c]],
                None => [[0.0; 2]; 3],
            });
            out_normals.push(match &normals {
                Some(n) => [n[a], n[b], n[c]],
                None => [face_normal(points[tri[0]], points[tri[1]], points[tri[2]]); 3],
            });
        };
        match mode {
            4 => index
                .as_chunks::<3>()
                .0
                .iter()
                .for_each(|t| push(t[0], t[1], t[2])),
            5 => {
                for i in 2..index.len() {
                    if i % 2 == 0 {
                        push(index[i - 2], index[i - 1], index[i]);
                    } else {
                        push(index[i - 1], index[i - 2], index[i]);
                    }
                }
            }
            _ => {
                for i in 2..index.len() {
                    push(index[0], index[i - 1], index[i]);
                }
            }
        }
        if self.triangles.len() > MAX_TRIANGLES {
            return Err(format!("more than {MAX_TRIANGLES} triangles"));
        }
        Ok(())
    }
}

/// An MTL file's materials (`newmtl`, `Kd`, `map_Kd`); `read` reads the
/// textures it names. A material with a `map_Kd` texture shows the texture
/// alone, its `Kd` dropped, as Unreal's import makes it.
pub fn parse_mtl(text: &str, read: &ReadFile) -> Result<Vec<Material>, String> {
    let mut out: Vec<Material> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let mut words = line.split_whitespace();
        let bad = |what: &str| format!("mtl line {}: {what}", n + 1);
        match words.next() {
            Some("newmtl") => out.push(Material {
                name: words.collect::<Vec<_>>().join(" "),
                colour: [0.5; 3],
                texture: None,
            }),
            Some("Kd") => {
                let rgb: Vec<f64> = words
                    .take(3)
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .map_err(|_| bad("expected Kd r g b"))?;
                let m = out.last_mut().ok_or_else(|| bad("Kd before newmtl"))?;
                m.colour = match rgb[..] {
                    [r, g, b] => [r, g, b],
                    [v] => [v; 3],
                    _ => return Err(bad("expected Kd r g b")),
                };
            }
            Some("map_Kd") => {
                // Options (-s 1 1 1 and the like) come first; the file is last.
                let file = words.last().ok_or_else(|| bad("map_Kd needs a file"))?;
                let m = out.last_mut().ok_or_else(|| bad("map_Kd before newmtl"))?;
                let bytes = read(file).map_err(|e| bad(&format!("map_Kd: {e}")))?;
                let texture = Texture::decode(&bytes).map_err(|e| bad(&format!("{file}: {e}")))?;
                m.texture = Some(Arc::new(texture));
            }
            _ => {}
        }
    }
    for m in &mut out {
        if m.texture.is_some() {
            m.colour = [1.0; 3];
        }
    }
    Ok(out)
}

/// A polygon's triangles, as Unreal's OBJ import cuts them: from corner 0,
/// a corner that is an ear (convex, with no other corner inside its triangle
/// or on its edges) is cut off as `(previous, corner, next)` and the walk
/// steps back to the previous corner; a corner that is not steps on to the
/// next. A triangle stays as written. Convexity is judged against the
/// polygon's own normal (Newell's), so a polygon a little out of plane cuts
/// as its projection does.
pub fn ear_clip(points: &[Vector], corners: &[usize]) -> Vec<[usize; 3]> {
    if corners.len() == 3 {
        return vec![[corners[0], corners[1], corners[2]]];
    }
    let p = |i: usize| points[i];
    let mut normal = Vector::ZERO;
    for k in 0..corners.len() {
        let (a, b) = (p(corners[k]), p(corners[(k + 1) % corners.len()]));
        normal = normal
            + Vector::new(
                (a.y - b.y) * (a.z + b.z),
                (a.z - b.z) * (a.x + b.x),
                (a.x - b.x) * (a.y + b.y),
            );
    }
    // Which side of the edge a→b, along the normal: > 0 to the left.
    let side = |a: Vector, b: Vector, c: Vector| (b - a).cross(c - b).dot(normal);
    let mut ring: Vec<usize> = corners.to_vec();
    let mut out = Vec::with_capacity(corners.len() - 2);
    let (mut at, mut misses) = (0usize, 0usize);
    while ring.len() > 3 {
        let n = ring.len();
        let (prev, here, next) = (ring[(at + n - 1) % n], ring[at], ring[(at + 1) % n]);
        let (a, b, c) = (p(prev), p(here), p(next));
        let ear = misses >= n
            || (side(a, b, c) > 0.0
                && !ring.iter().any(|&o| {
                    let q = p(o);
                    o != prev
                        && o != here
                        && o != next
                        && q != a
                        && q != b
                        && q != c
                        && side(a, b, q) >= 0.0
                        && side(b, c, q) >= 0.0
                        && side(c, a, q) >= 0.0
                }));
        if ear {
            out.push([prev, here, next]);
            ring.remove(at);
            at = (at + ring.len() - 1) % ring.len();
            misses = 0;
        } else {
            at = (at + 1) % n;
            misses += 1;
        }
    }
    let n = ring.len();
    out.push([ring[(at + n - 1) % n], ring[at], ring[(at + 1) % n]]);
    out
}

/// An OBJ face corner (`v`, `v/vt`, `v//vn`, `v/vt/vn`; negative counts back).
fn obj_index(word: &str, count: usize) -> Option<usize> {
    let i: i64 = word.split('/').next()?.parse().ok()?;
    let resolved = match i {
        i if i > 0 => i - 1,
        i if i < 0 => count as i64 + i,
        _ => return None,
    };
    (resolved >= 0 && (resolved as usize) < count).then_some(resolved as usize)
}

/// An OBJ face corner's point, `vt` and `vn` indices (`v`, `v/vt`, `v//vn`,
/// `v/vt/vn`; a negative index counts back from the last).
fn obj_corner(
    word: &str,
    points: usize,
    texcoords: usize,
    normals: usize,
) -> Option<(usize, Option<usize>, Option<usize>)> {
    let mut parts = word.split('/');
    let p = obj_index(parts.next()?, points)?;
    let optional = |part: Option<&str>, count: usize| match part {
        None | Some("") => Some(None),
        Some(w) => obj_index(w, count).map(Some),
    };
    let t = optional(parts.next(), texcoords)?;
    let n = optional(parts.next(), normals)?;
    Some((p, t, n))
}

/// A triangle's unit normal as Unreal sees it (its corners clockwise from
/// the front, in Unreal's left-handed axes); `+z` if it has no area.
fn face_normal(a: Vector, b: Vector, c: Vector) -> Vector {
    let n = (c - a).cross(b - a);
    if n.size() > 0.0 {
        n * (1.0 / n.size())
    } else {
        Vector::new(0.0, 0.0, 1.0)
    }
}

fn unit(v: Vector) -> Vector {
    if v.size() > 0.0 {
        v * (1.0 / v.size())
    } else {
        Vector::new(0.0, 0.0, 1.0)
    }
}

/// An OBJ's corner normals. An edge two faces share is soft if, at both its
/// ends, their corners have the same `vn` index (every edge, without `vn`
/// lines); a corner's normal is the mean of the face normals of the faces
/// around its point that it reaches across soft edges, weighted by their
/// areas and their angles there.
fn obj_normals(
    points: &[Vector],
    triangles: &[[usize; 3]],
    corner_normal: &[[Option<usize>; 3]],
) -> Vec<[Vector; 3]> {
    use std::collections::HashMap;
    // Union-find over corners (triangle * 3 + k).
    let mut parent: Vec<usize> = (0..triangles.len() * 3).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    // An edge's sides: (triangle, its corner at the smaller point, at the larger).
    type Side = (usize, usize, usize);
    let mut edges: HashMap<(usize, usize), Vec<Side>> = HashMap::new();
    for (t, tri) in triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            if a == b {
                continue;
            }
            let (ka, kb) = if a < b {
                (k, (k + 1) % 3)
            } else {
                ((k + 1) % 3, k)
            };
            edges
                .entry((a.min(b), a.max(b)))
                .or_default()
                .push((t, ka, kb));
        }
    }
    for faces in edges.values() {
        for (i, &(t1, a1, b1)) in faces.iter().enumerate() {
            for &(t2, a2, b2) in &faces[i + 1..] {
                if corner_normal[t1][a1] == corner_normal[t2][a2]
                    && corner_normal[t1][b1] == corner_normal[t2][b2]
                {
                    for (x, y) in [(t1 * 3 + a1, t2 * 3 + a2), (t1 * 3 + b1, t2 * 3 + b2)] {
                        let (rx, ry) = (root(&mut parent, x), root(&mut parent, y));
                        parent[rx] = ry;
                    }
                }
            }
        }
    }
    let flat: Vec<Vector> = triangles
        .iter()
        .map(|tri| face_normal(points[tri[0]], points[tri[1]], points[tri[2]]))
        .collect();
    let mut sums = vec![Vector::ZERO; triangles.len() * 3];
    for (t, tri) in triangles.iter().enumerate() {
        let p = tri.map(|i| points[i]);
        // The face normal scaled by twice the face's area.
        let area_normal = (p[2] - p[0]).cross(p[1] - p[0]);
        if area_normal.size() == 0.0 {
            continue;
        }
        for k in 0..3 {
            let (e1, e2) = (p[(k + 1) % 3] - p[k], p[(k + 2) % 3] - p[k]);
            let (l1, l2) = (e1.size(), e2.size());
            if l1 == 0.0 || l2 == 0.0 {
                continue;
            }
            let angle = (e1.dot(e2) / (l1 * l2)).clamp(-1.0, 1.0).acos();
            let r = root(&mut parent, t * 3 + k);
            sums[r] = sums[r] + area_normal * angle;
        }
    }
    (0..triangles.len())
        .map(|t| {
            [0, 1, 2].map(|k| {
                let s = sums[root(&mut parent, t * 3 + k)];
                if s.size() > 1e-12 {
                    s * (1.0 / s.size())
                } else {
                    flat[t]
                }
            })
        })
        .collect()
}

/// The mean linear colour of a texture over a triangle's UVs: nearest
/// texels at a lattice of points across it.
fn texture_mean(t: &Texture, uv: &[[f64; 2]; 3]) -> [f64; 3] {
    const N: usize = 4;
    let mut sum = [0.0; 3];
    let mut count = 0.0;
    for i in 0..N {
        for j in 0..N - i {
            let (a, b) = (
                (2 * i + 1) as f64 / (2 * N) as f64,
                (2 * j + 1) as f64 / (2 * N) as f64,
            );
            let c = 1.0 - a - b;
            let u = uv[0][0] * c + uv[1][0] * a + uv[2][0] * b;
            let v = uv[0][1] * c + uv[1][1] * a + uv[2][1] * b;
            let px = t.sample(u, v);
            for k in 0..3 {
                sum[k] += linear(px[k]);
            }
            count += 1.0;
        }
    }
    sum.map(|s| s / count)
}

/// An 8-bit sRGB channel to linear 0..1.
fn linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// A glTF texture's image, decoded: from a data URI, a file, or a buffer view.
fn gltf_texture(
    doc: &Json,
    buffers: &[Vec<u8>],
    index: usize,
    read: &ReadFile,
) -> Result<Texture, String> {
    let texture = list(doc, "textures")
        .get(index)
        .ok_or("gltf: no such texture")?;
    let source = texture
        .get("source")
        .and_then(Json::as_f64)
        .ok_or("gltf: a texture without a source (only PNG and JPEG images are read)")?;
    let image = list(doc, "images")
        .get(source as usize)
        .ok_or("gltf: no such image")?;
    let bytes = if let Some(uri) = image.get("uri").and_then(Json::as_str) {
        match uri.strip_prefix("data:") {
            Some(data) => {
                let (_, encoded) = data
                    .split_once(";base64,")
                    .ok_or("gltf: an image data URI that is not base64")?;
                base64_decode(encoded).ok_or("gltf: bad base64")?
            }
            None => read(&percent_decode(uri))?,
        }
    } else {
        let num = |j: &Json, k: &str| j.get(k).and_then(Json::as_f64).unwrap_or(0.0) as usize;
        let view = list(doc, "bufferViews")
            .get(num(image, "bufferView"))
            .ok_or("gltf: an image without a uri or buffer view")?;
        let buffer = buffers
            .get(num(view, "buffer"))
            .ok_or("gltf: no such buffer")?;
        let start = num(view, "byteOffset");
        buffer
            .get(start..start + num(view, "byteLength"))
            .ok_or("gltf: an image runs past its buffer")?
            .to_vec()
    };
    Texture::decode(&bytes).map_err(|e| format!("gltf: image {source}: {e}"))
}

/// The inverse transpose of a matrix's 3x3 part (it turns normals), as rows.
fn normal_matrix(m: &Mat4) -> [[f64; 3]; 3] {
    // a[r][c] = m[c][r]
    let a = |r: usize, c: usize| m[c][r];
    let cof = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        a(r1, c1) * a(r2, c2) - a(r1, c2) * a(r2, c1)
    };
    // The inverse transpose is the cofactor matrix over the determinant; the
    // scale does not matter for a normal, but its sign does.
    let det = a(0, 0) * cof(0, 0) + a(0, 1) * cof(0, 1) + a(0, 2) * cof(0, 2);
    let s = if det < 0.0 { -1.0 } else { 1.0 };
    [0, 1, 2].map(|r| [0, 1, 2].map(|c| cof(r, c) * s))
}

fn mul3(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// Linear 0..1 to an 8-bit sRGB channel.
fn srgb(c: f64) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5).floor() as u8
}

fn list<'a>(doc: &'a Json, key: &str) -> &'a [Json] {
    doc.get(key).and_then(Json::as_array).unwrap_or(&[])
}

fn numbers(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap_or(&[])
        .iter()
        .filter_map(Json::as_f64)
        .collect()
}

fn indices(j: Option<&Json>) -> Vec<usize> {
    j.map(numbers)
        .unwrap_or_default()
        .into_iter()
        .map(|n| n as usize)
        .collect()
}

/// A glTF document's accessors over its loaded buffers.
struct Accessors<'a> {
    doc: &'a Json,
    buffers: &'a [Vec<u8>],
}

impl Accessors<'_> {
    /// An accessor's bytes: (data from its first element, count, stride,
    /// component type).
    fn view(&self, index: usize, components: usize) -> Result<(&[u8], usize, usize, u32), String> {
        let acc = list(self.doc, "accessors")
            .get(index)
            .ok_or("gltf: no such accessor")?;
        if acc.get("sparse").is_some() {
            return Err("gltf: sparse accessors are not read".into());
        }
        let num = |j: &Json, k: &str| j.get(k).and_then(Json::as_f64).unwrap_or(0.0) as usize;
        let ty = acc
            .get("componentType")
            .and_then(Json::as_f64)
            .unwrap_or(0.0) as u32;
        let size = match ty {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(format!("gltf: unknown component type {ty}")),
        };
        let count = num(acc, "count");
        let view = list(self.doc, "bufferViews")
            .get(num(acc, "bufferView"))
            .ok_or("gltf: an accessor without a buffer view")?;
        let buffer = self
            .buffers
            .get(num(view, "buffer"))
            .ok_or("gltf: no such buffer")?;
        let stride = match num(view, "byteStride") {
            0 => size * components,
            s => s,
        };
        let start = num(view, "byteOffset") + num(acc, "byteOffset");
        let end = num(view, "byteOffset") + num(view, "byteLength");
        let need = if count == 0 {
            0
        } else {
            (count - 1) * stride + size * components
        };
        if start + need > end.min(buffer.len()) {
            return Err("gltf: an accessor runs past its buffer".into());
        }
        Ok((&buffer[start..start + need], count, stride, ty))
    }

    /// A float accessor of `components` per element, flattened.
    fn floats(&self, index: usize, components: usize) -> Result<Vec<f64>, String> {
        let (data, count, stride, ty) = self.view(index, components)?;
        if ty != 5126 {
            return Err("gltf: positions and normals must be floats".into());
        }
        let mut out = Vec::with_capacity(count * components);
        for e in 0..count {
            for c in 0..components {
                let at = e * stride + c * 4;
                let raw: [u8; 4] = data[at..at + 4]
                    .try_into()
                    .map_err(|_| "gltf: short data")?;
                out.push(f64::from(f32::from_le_bytes(raw)));
            }
        }
        Ok(out)
    }

    /// A float or normalised-integer accessor (as UVs may be), flattened.
    fn normalized(&self, index: usize, components: usize) -> Result<Vec<f64>, String> {
        let (data, count, stride, ty) = self.view(index, components)?;
        if ty == 5126 {
            return self.floats(index, components);
        }
        let mut out = Vec::with_capacity(count * components);
        for e in 0..count {
            for c in 0..components {
                out.push(match ty {
                    5121 => f64::from(data[e * stride + c]) / 255.0,
                    5123 => {
                        let at = e * stride + c * 2;
                        f64::from(u16::from_le_bytes([data[at], data[at + 1]])) / 65535.0
                    }
                    _ => {
                        return Err("gltf: UVs must be floats or normalised bytes or shorts".into())
                    }
                });
            }
        }
        Ok(out)
    }

    /// An index accessor (unsigned bytes, shorts or ints).
    fn indices(&self, index: usize) -> Result<Vec<usize>, String> {
        let (data, count, stride, ty) = self.view(index, 1)?;
        (0..count)
            .map(|e| {
                let at = e * stride;
                Ok(match ty {
                    5121 => usize::from(data[at]),
                    5123 => usize::from(u16::from_le_bytes([data[at], data[at + 1]])),
                    5125 => {
                        u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
                            as usize
                    }
                    _ => return Err("gltf: indices must be unsigned integers".to_string()),
                })
            })
            .collect()
    }
}

/// Column-major 4x4: `m[col][row]`.
type Mat4 = [[f64; 4]; 4];

const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn mat_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut m = [[0.0; 4]; 4];
    for (c, col) in m.iter_mut().enumerate() {
        for (r, cell) in col.iter_mut().enumerate() {
            *cell = (0..4).map(|k| a[k][r] * b[c][k]).sum();
        }
    }
    m
}

fn transform_point(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    let mut out = [0.0; 3];
    for (r, o) in out.iter_mut().enumerate() {
        *o = m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r];
    }
    out
}

/// A node's local matrix: its `matrix`, or translation * rotation * scale.
fn node_matrix(node: &Json) -> Result<Mat4, String> {
    if let Some(m) = node.get("matrix") {
        let v = numbers(m);
        if v.len() != 16 {
            return Err("gltf: a matrix needs 16 numbers".into());
        }
        let mut out = IDENTITY;
        for (i, x) in v.iter().enumerate() {
            out[i / 4][i % 4] = *x;
        }
        return Ok(out);
    }
    let get = |k: &str, default: Vec<f64>| node.get(k).map_or(default, numbers);
    let (t, r, s) = (
        get("translation", vec![0.0; 3]),
        get("rotation", vec![0.0, 0.0, 0.0, 1.0]),
        get("scale", vec![1.0; 3]),
    );
    let (&[tx, ty, tz], &[x, y, z, w], &[sx, sy, sz]) = (&t[..], &r[..], &s[..]) else {
        return Err("gltf: a bad translation, rotation or scale".into());
    };
    let rot = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
        ],
        [
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
        ],
        [
            2.0 * (x * z + y * w),
            2.0 * (y * z - x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let scale = [sx, sy, sz];
    let mut m = IDENTITY;
    for c in 0..3 {
        for r in 0..3 {
            m[c][r] = rot[c][r] * scale[c];
        }
    }
    m[3] = [tx, ty, tz, 1.0];
    Ok(m)
}

/// Standard base64 (padding optional, whitespace ignored).
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// `%20` and the like in a URI, decoded.
fn percent_decode(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A model drawn on an actor, placed relative to it
/// (a `UStaticMeshComponent` showing an imported mesh). It does not collide:
/// an actor whose only shape is its model collides with the model's triangles
/// through its own triangle-mesh shape.
#[derive(Clone, Debug)]
pub struct ModelComponent {
    /// The file it was read from, as the scene named it.
    pub file: String,
    pub model: Option<Arc<Model>>,
    pub relative: Transform,
    /// Whether the actor's own shape is this model's triangle mesh (drawn as
    /// the model, not twice).
    pub collides: bool,
}

impl ModelComponent {
    pub fn new(file: &str, model: Arc<Model>, relative: Transform) -> Self {
        ModelComponent {
            file: file.to_string(),
            model: Some(model),
            relative,
            collides: false,
        }
    }
}

impl Default for ModelComponent {
    fn default() -> Self {
        ModelComponent {
            file: String::new(),
            model: None,
            relative: Transform::IDENTITY,
            collides: false,
        }
    }
}

impl Component for ModelComponent {
    fn type_name(&self) -> &'static str {
        "ModelComponent"
    }
    fn begin_play(&mut self, _owner: ActorId, world: &mut World) {
        if self.model.is_none() {
            self.model = world.models.get(&self.file).cloned();
        }
    }
    fn properties(&self) -> Vec<(&'static str, Value)> {
        let r = self.relative.rotation.rotator();
        vec![
            ("ModelFile", Value::Str(self.file.clone())),
            ("ModelLocation", Value::Vector(self.relative.translation)),
            (
                "ModelRotation",
                Value::Vector(Vector::new(r.pitch, r.yaw, r.roll)),
            ),
            ("ModelScale", Value::Vector(self.relative.scale)),
            ("ModelCollides", Value::Bool(self.collides)),
        ]
    }
    fn set_property(&mut self, name: &str, value: &Value) -> bool {
        match (name, value) {
            ("ModelFile", Value::Str(s)) => {
                self.file = s.clone();
                true
            }
            ("ModelLocation", Value::Vector(v)) => {
                self.relative.translation = *v;
                true
            }
            ("ModelRotation", Value::Vector(v)) => {
                self.relative.rotation = Rotator {
                    pitch: v.x,
                    yaw: v.y,
                    roll: v.z,
                }
                .quaternion();
                true
            }
            ("ModelScale", Value::Vector(v)) => {
                self.relative.scale = *v;
                true
            }
            ("ModelCollides", Value::Bool(b)) => {
                self.collides = *b;
                true
            }
            _ => false,
        }
    }
}

/// Models read so far, by the file name the scene gave, so an actor spawned
/// later (by a Blueprint's `SpawnActor`, or by `load`) can show one.
pub type ModelCache = std::collections::HashMap<String, Arc<Model>>;

#[cfg(test)]
mod tests {
    use super::*;

    fn no_files(name: &str) -> Result<Vec<u8>, String> {
        Err(format!("no file '{name}'"))
    }

    #[test]
    fn obj_flips_y_and_ear_clips_from_corner_zero() {
        let mtl = "newmtl Red\nKd 0.8 0.1 0.1\n";
        let read = |name: &str| {
            assert_eq!(name, "a.mtl");
            Ok(mtl.as_bytes().to_vec())
        };
        let obj = "mtllib a.mtl\nv 0 0 0\nv 4 0 0\nv 4 2 0\nv 0 2 0\nusemtl Red\nf 1 2 3 4\n";
        let m = Model::from_obj(obj, &read).unwrap();
        assert_eq!(m.points[2], Vector::new(4.0, -2.0, 0.0));
        assert_eq!(m.triangles, vec![[3, 0, 1], [2, 3, 1]]);
        assert_eq!(m.materials[0].name, "Red");
        assert_eq!(m.colour(0), Some([231, 89, 89]));
    }

    #[test]
    fn base64_round_trips_with_the_renderer() {
        let data: Vec<u8> = (0..=255).collect();
        let text = crate::render::base64(&data);
        assert_eq!(base64_decode(&text), Some(data));
    }

    #[test]
    fn a_missing_material_library_is_an_error() {
        let e = Model::from_obj("mtllib gone.mtl\n", &no_files).unwrap_err();
        assert!(e.contains("gone.mtl"), "{e}");
    }

    fn assets(name: &str) -> Result<Vec<u8>, String> {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../conformance/unreal/import/assets/"
        );
        std::fs::read(format!("{dir}{name}")).map_err(|e| format!("{name}: {e}"))
    }

    #[test]
    fn a_textured_face_shows_its_texture_averaged_over_it() {
        // quads.png: red top-left, green top-right, blue bottom-left, white
        // bottom-right. A Kd beside a map_Kd is dropped.
        let mtl = "newmtl T\nKd 0.1 0.1 0.1\nmap_Kd -s 1 1 1 quads.png\n";
        let read = |name: &str| match name {
            "t.mtl" => Ok(mtl.as_bytes().to_vec()),
            _ => assets(name),
        };
        // vt v counts up from the bottom: v 0.9 is near the top.
        let obj = "mtllib t.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\n\
                   vt 0.6 0.9\nvt 0.9 0.9\nvt 0.6 0.6\nvt 0.1 0.1\nvt 0.4 0.1\nvt 0.1 0.4\n\
                   usemtl T\nf 1/1 2/2 3/3\nf 1/4 2/5 3/6\n";
        let m = Model::from_obj(obj, &read).unwrap();
        assert_eq!(m.materials[0].colour, [1.0; 3]);
        assert_eq!(m.colour(0), Some([0, 255, 0]), "inside the green quarter");
        assert_eq!(m.colour(1), Some([0, 0, 255]), "inside the blue quarter");
        assert_eq!(m.uvs[0][0], [0.6, 1.0 - 0.9]);
        // A face across the texture (twice, wrapping) shows a mix of it.
        let obj = "mtllib t.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 1\nvt 2 1\nvt 0 -1\nusemtl T\nf 1/1 2/2 3/3\n";
        let mix = Model::from_obj(obj, &read).unwrap().colour(0).unwrap();
        assert!(mix.iter().all(|&c| (120..240).contains(&c)), "{mix:?}");
    }

    #[test]
    fn a_gltf_texture_is_multiplied_by_its_factor() {
        let m = Model::load("textured.gltf", &assets).unwrap();
        let t = m.materials[0].texture.as_ref().expect("a texture");
        assert_eq!((t.width, t.height), (16, 16));
        assert_eq!(m.materials[0].colour, [1.0, 0.5, 0.5]);
        // Green and blue halved (linear), red as the texture has it.
        let plain = Model::load("textured.gltf", &|n: &str| {
            let bytes = assets(n)?;
            if !n.ends_with(".gltf") {
                return Ok(bytes);
            }
            let doc = String::from_utf8(bytes).unwrap();
            Ok(doc.replace("baseColorFactor", "unreadFactor").into_bytes())
        })
        .unwrap();
        assert_eq!(
            plain.materials[0].colour, [1.0; 3],
            "the factor was removed"
        );
        for i in 0..2 {
            let (a, b) = (m.colour(i).unwrap(), plain.colour(i).unwrap());
            assert_eq!(a[0], b[0]);
            assert!(a[1] < b[1] && a[2] < b[2], "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_missing_or_bad_texture_is_an_error() {
        let read = |name: &str| match name {
            "t.mtl" => Ok(b"newmtl T\nmap_Kd gone.png\n".to_vec()),
            "bad.mtl" => Ok(b"newmtl T\nmap_Kd t.mtl\n".to_vec()),
            _ => Err(format!("no file '{name}'")),
        };
        let e = Model::from_obj("mtllib t.mtl\n", &read).unwrap_err();
        assert!(e.contains("gone.png"), "{e}");
        let e = Model::from_obj("mtllib bad.mtl\n", &read).unwrap_err();
        assert!(e.contains("neither PNG nor JPEG"), "{e}");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b.bin"), "a b.bin");
        assert_eq!(percent_decode("100%"), "100%");
    }
}
