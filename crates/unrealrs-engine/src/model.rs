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
//!   colour (linear), in the order the triangles first use them.
//!
//! Textures, normals, UVs, skins and animation are not read.

use std::sync::Arc;

use unrealrs_core::{Json, Rotator, Transform, Value, Vector};

use crate::trimesh::TriMesh;
use crate::world::{ActorId, Component, World};

/// The most triangles one model may have.
pub const MAX_TRIANGLES: usize = 200_000;

/// A material: its name and its base colour, linear RGB 0..1.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    pub colour: [f64; 3],
}

/// One triangle mesh, in cm and Unreal's axes, with a material per triangle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub points: Vec<Vector>,
    pub triangles: Vec<[usize; 3]>,
    pub materials: Vec<Material>,
    /// Per triangle: its material, if it has one.
    pub triangle_material: Vec<Option<usize>>,
}

/// Reads a file a model names (an OBJ's `mtllib`, a glTF's buffers), relative
/// to the model's own file.
pub type ReadFile<'a> = dyn Fn(&str) -> Result<Vec<u8>, String> + 'a;

impl Model {
    /// Reads `file` by its extension (`.obj`, `.gltf` or `.glb`); `read` reads
    /// it and the files it names, relative to its folder.
    pub fn load(file: &str, read: &ReadFile) -> Result<Model, String> {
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

    /// A Wavefront OBJ (`v`, `f`, `usemtl`, `mtllib`); `read` reads its MTL files.
    pub fn from_obj(text: &str, read: &ReadFile) -> Result<Model, String> {
        let mut points = Vec::new();
        let mut triangles = Vec::new();
        let mut triangle_material = Vec::new();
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
                Some("f") => {
                    let corners = words
                        .map(|w| obj_index(w, points.len()).ok_or_else(|| bad("bad face corner")))
                        .collect::<Result<Vec<_>, _>>()?;
                    if corners.len() < 3 {
                        return Err(bad("a face needs three corners"));
                    }
                    for t in ear_clip(&points, &corners) {
                        triangles.push(t);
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
                    library.extend(parse_mtl(&text)?);
                }
                Some("usemtl") => {
                    let name = words.collect::<Vec<_>>().join(" ");
                    current = Some(match used.iter().position(|m| m.name == name) {
                        Some(i) => i,
                        None => {
                            let colour = library
                                .iter()
                                .rev()
                                .find(|m| m.name == name)
                                .map_or([0.5; 3], |m| m.colour);
                            used.push(Material { name, colour });
                            used.len() - 1
                        }
                    });
                }
                _ => {}
            }
        }
        Model::new(points, triangles, used, triangle_material)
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
                let factor = m
                    .get("pbrMetallicRoughness")
                    .and_then(|p| p.get("baseColorFactor"))
                    .map(numbers)
                    .unwrap_or_default();
                Ok(Material {
                    name: m
                        .get("name")
                        .and_then(Json::as_str)
                        .map_or_else(|| format!("Material_{i}"), str::to_string),
                    colour: match factor[..] {
                        [r, g, b, ..] => [r, g, b],
                        _ => [1.0; 3],
                    },
                })
            })
            .collect::<Result<_, String>>()?;
        let Model {
            points,
            triangles,
            materials,
            triangle_material,
        } = out;
        Model::new(points, triangles, materials, triangle_material)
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

    fn new(
        points: Vec<Vector>,
        triangles: Vec<[usize; 3]>,
        materials: Vec<Material>,
        triangle_material: Vec<Option<usize>>,
    ) -> Result<Model, String> {
        if triangles.is_empty() {
            return Err("no triangles".into());
        }
        if triangles.len() > MAX_TRIANGLES {
            return Err(format!("more than {MAX_TRIANGLES} triangles"));
        }
        if points
            .iter()
            .any(|p| !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()))
        {
            return Err("a point that is not a finite number".into());
        }
        Ok(Model {
            points,
            triangles,
            materials,
            triangle_material,
        })
    }

    /// Its triangles as a static collision mesh.
    pub fn trimesh(&self) -> Result<TriMesh, String> {
        TriMesh::new(self.points.clone(), &self.triangles)
    }

    /// The display colour (sRGB) of triangle `i`, if it has a material.
    pub fn colour(&self, i: usize) -> Option<[u8; 3]> {
        let m = self.triangle_material.get(i).copied().flatten()?;
        let c = self.materials.get(m)?.colour;
        Some([srgb(c[0]), srgb(c[1]), srgb(c[2])])
    }

    /// Every triangle's display colour, as [`Model::colour`] gives it.
    pub fn colours(&self) -> Vec<Option<[u8; 3]>> {
        (0..self.triangles.len()).map(|i| self.colour(i)).collect()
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
        let materials: Vec<&str> = self.materials.iter().map(|m| m.name.as_str()).collect();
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
        let position = prim
            .get("attributes")
            .and_then(|a| a.get("POSITION"))
            .and_then(Json::as_f64)
            .ok_or("gltf: a primitive without POSITION")?;
        let corners = reader.floats(position as usize, 3)?;
        let base = self.points.len();
        for p in corners.as_chunks::<3>().0 {
            let q = transform_point(world, [p[0], p[1], p[2]]);
            self.points
                .push(Vector::new(q[0] * 100.0, q[2] * 100.0, q[1] * 100.0));
        }
        let count = self.points.len() - base;
        let index: Vec<usize> = match prim.get("indices").and_then(Json::as_f64) {
            Some(i) => reader.indices(i as usize)?,
            None => (0..count).collect(),
        };
        if index.iter().any(|&i| i >= count) {
            return Err("gltf: an index past the primitive's points".into());
        }
        let mut push = |a: usize, b: usize, c: usize| {
            self.triangles.push([base + a, base + b, base + c]);
            self.triangle_material.push(material);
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

/// An MTL file's materials (`newmtl`, `Kd`).
pub fn parse_mtl(text: &str) -> Result<Vec<Material>, String> {
    let mut out: Vec<Material> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let mut words = line.split_whitespace();
        match words.next() {
            Some("newmtl") => out.push(Material {
                name: words.collect::<Vec<_>>().join(" "),
                colour: [0.5; 3],
            }),
            Some("Kd") => {
                let rgb: Vec<f64> = words
                    .take(3)
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("mtl line {}: expected Kd r g b", n + 1))?;
                let m = out
                    .last_mut()
                    .ok_or_else(|| format!("mtl line {}: Kd before newmtl", n + 1))?;
                m.colour = match rgb[..] {
                    [r, g, b] => [r, g, b],
                    [v] => [v; 3],
                    _ => return Err(format!("mtl line {}: expected Kd r g b", n + 1)),
                };
            }
            _ => {}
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
            return Err("gltf: positions that are not floats are not read".into());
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

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b.bin"), "a b.bin");
        assert_eq!(percent_decode("100%"), "100%");
    }
}
