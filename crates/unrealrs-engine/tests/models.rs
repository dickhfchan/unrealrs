//! Model import against Unreal's: every file in `conformance/unreal/import/assets`,
//! read by unrealrs, against what UE 5.8.4's importers made of it
//! (`conformance/unreal/import/recordings/imports.jsonl`, written by
//! `conformance/unreal/import/import.sh`): the same triangles, corner order
//! included, in the same places, with the same normals and UVs at each corner,
//! the same materials and colours, and the same textures.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use unrealrs_core::Json;
use unrealrs_engine::model::Model;

fn import_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/unreal/import")
}

/// What a triangle's corners carry, in the order `canonical` turns them to.
#[derive(Clone, Debug)]
struct Corners {
    normals: [[f64; 3]; 3],
    uvs: [[f64; 2]; 3],
}

/// Where `canonical` starts a triangle.
fn start(tri: [[f64; 3]; 3]) -> usize {
    let c: Vec<String> = tri.iter().map(|&p| corner_text(p)).collect();
    (0..3).min_by_key(|&i| c[i].clone()).unwrap_or(0)
}

fn corner_text(c: [f64; 3]) -> String {
    let r = |x: f64| {
        let v = (x * 1000.0).round() / 1000.0;
        if v == 0.0 {
            0.0
        } else {
            v
        }
    };
    format!("{:.3},{:.3},{:.3}", r(c[0]), r(c[1]), r(c[2]))
}

fn turned<T: Copy>(a: [T; 3], from: usize) -> [T; 3] {
    [a[from], a[(from + 1) % 3], a[(from + 2) % 3]]
}

/// A triangle as text, its corners rounded to 1e-3 cm and rotated to start at
/// the smallest, so the same triangle with the same winding reads the same.
fn canonical(tri: [[f64; 3]; 3]) -> String {
    let corner = |c: [f64; 3]| {
        let r = |x: f64| {
            let v = (x * 1000.0).round() / 1000.0;
            if v == 0.0 {
                0.0
            } else {
                v
            }
        };
        format!("{:.3},{:.3},{:.3}", r(c[0]), r(c[1]), r(c[2]))
    };
    let c: Vec<String> = tri.iter().map(|&p| corner(p)).collect();
    let start = (0..3).min_by_key(|&i| c[i].clone()).unwrap_or(0);
    (0..3)
        .map(|k| c[(start + k) % 3].clone())
        .collect::<Vec<_>>()
        .join(" ")
}

fn numbers(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap_or(&[])
        .iter()
        .filter_map(Json::as_f64)
        .collect()
}

/// `/Engine/BasicShapes/*` against Unreal's own assets
/// (`recordings/basic_shapes.jsonl`, from `import/dump_basic_shapes.py`):
/// size, which way up, the sphere's mesh, and each shape's simple collision.
#[test]
fn basic_shapes_are_unreals() {
    use unrealrs_core::Vector;
    use unrealrs_engine::Shape;
    let text =
        std::fs::read_to_string(import_dir().join("../recordings/basic_shapes.jsonl")).unwrap();
    let mut seen = 0;
    for line in text.lines() {
        let rec = Json::parse(line).unwrap();
        let name = rec.get("shape").and_then(Json::as_str).unwrap();
        let m = Model::basic_shape(name).unwrap();
        // Bounds.
        let b = rec.get("bounds").and_then(Json::as_array).unwrap();
        let (lo, hi) = (numbers(&b[0]), numbers(&b[1]));
        for k in 0..3 {
            let axis = |p: &Vector| [p.x, p.y, p.z][k];
            let min = m.points.iter().map(axis).fold(f64::MAX, f64::min);
            let max = m.points.iter().map(axis).fold(f64::MIN, f64::max);
            assert!(
                (min - lo[k]).abs() < 1e-3 && (max - hi[k]).abs() < 1e-3,
                "{name} axis {k}"
            );
        }
        // The top: a point (the cone's tip, the sphere's pole) or a face.
        let top = numbers(rec.get("top").unwrap());
        let high = m.points.iter().map(|p| p.z).fold(f64::MIN, f64::max);
        let spread = m
            .points
            .iter()
            .filter(|p| p.z > high - 0.01)
            .map(|p| p.x.hypot(p.y))
            .fold(0.0, f64::max);
        assert!((high - top[0]).abs() < 1e-3, "{name}");
        assert_eq!(
            spread < 1.0,
            top[1] < 1.0,
            "{name}: top spread {spread} against {}",
            top[1]
        );
        if name == "Sphere" {
            let count = |k: &str| rec.get(k).and_then(Json::as_f64).unwrap() as usize;
            assert_eq!(m.triangles.len(), count("triangles"));
            assert_eq!(m.points.len(), count("points"));
        }
        // Collision.
        let c = rec.get("collision").unwrap();
        let list = |k: &str| c.get(k).and_then(Json::as_array).unwrap().to_vec();
        let shape = Model::basic_collision(name, Vector::ONE).unwrap();
        match shape {
            Shape::Box { half_extent } => {
                let full = numbers(&list("boxes")[0]);
                assert_eq!(
                    [
                        half_extent.x * 2.0,
                        half_extent.y * 2.0,
                        half_extent.z * 2.0
                    ],
                    [full[0], full[1], full[2]],
                    "{name}"
                );
            }
            Shape::Sphere { radius } => {
                let r = list("spheres")[0].as_array().unwrap()[0].as_f64().unwrap();
                assert!((radius - r).abs() < 1e-3, "{name}");
            }
            Shape::Convex(hull) => {
                // Unreal's hull points (all its hulls'), and ours: each of
                // ours is one of Unreal's, and each of Unreal's lies inside ours.
                let theirs: Vec<Vector> = list("convex")
                    .iter()
                    .flat_map(|h| h.as_array().unwrap().to_vec())
                    .map(|p| {
                        let p = numbers(&p);
                        Vector::new(p[0], p[1], p[2])
                    })
                    .collect();
                for p in hull.points() {
                    assert!(
                        theirs.iter().any(|q| (*p - *q).size() < 0.01),
                        "{name}: {p:?} is not one of Unreal's hull points"
                    );
                }
                for q in &theirs {
                    // Inside every face's plane (faces wound either way: the
                    // hull's centre is inside).
                    let inside = hull.faces().iter().all(|f| {
                        let n = (f[1] - f[0]).cross(f[2] - f[0]);
                        let side = |p: Vector| (p - f[0]).dot(n) / n.size();
                        side(*q) * side(Vector::ZERO).signum() >= -0.01
                    });
                    assert!(inside, "{name}: Unreal's {q:?} is outside ours");
                }
            }
            other => panic!("{name}: {other:?}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 5);
}

#[test]
fn models_import_as_unreal_imports_them() {
    let dir = import_dir();
    let text = std::fs::read_to_string(dir.join("recordings/imports.jsonl"))
        .expect("the import recording");
    // Per file: material name -> sorted triangles; and material name -> colour.
    let mut unreal: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    let mut colours: BTreeMap<(String, String), [f64; 3]> = BTreeMap::new();
    // Per file: triangle -> its corners' normals and UVs, as Unreal made them.
    let mut corners: BTreeMap<String, Vec<(String, Corners)>> = BTreeMap::new();
    // Per file: material name -> its texture's asset name; texture -> size.
    let mut textured: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut sizes: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for line in text.lines() {
        let rec = Json::parse(line).expect("a JSON line");
        let file = rec.get("file").and_then(Json::as_str).unwrap().to_string();
        match rec.get("class").and_then(Json::as_str) {
            Some("StaticMesh") => {
                let slots: Vec<String> = rec
                    .get("materials")
                    .and_then(Json::as_array)
                    .unwrap()
                    .iter()
                    .map(|m| m.as_str().unwrap().to_string())
                    .collect();
                let sections = rec.get("sections").and_then(Json::as_array).unwrap();
                let normals = rec.get("normals").and_then(Json::as_array).unwrap();
                let uvs = rec.get("uvs").and_then(Json::as_array).unwrap();
                for (s, section) in sections.iter().enumerate() {
                    let tris = section.as_array().unwrap();
                    let n = normals[s].as_array().unwrap();
                    let t = uvs[s].as_array().unwrap();
                    for (i, tri) in tris.iter().enumerate() {
                        let three = |j: &Json| -> Vec<Vec<f64>> {
                            j.as_array().unwrap().iter().map(numbers).collect()
                        };
                        let (p, n, t) = (three(tri), three(&n[i]), three(&t[i]));
                        let pos = [0, 1, 2].map(|k| [p[k][0], p[k][1], p[k][2]]);
                        let from = start(pos);
                        corners.entry(file.clone()).or_default().push((
                            canonical(pos),
                            Corners {
                                normals: turned(
                                    [0, 1, 2].map(|k| [n[k][0], n[k][1], n[k][2]]),
                                    from,
                                ),
                                uvs: turned([0, 1, 2].map(|k| [t[k][0], t[k][1]]), from),
                            },
                        ));
                    }
                }
                for (slot, section) in slots.iter().zip(sections) {
                    let entry = unreal
                        .entry(file.clone())
                        .or_default()
                        .entry(slot.clone())
                        .or_default();
                    for tri in section.as_array().unwrap() {
                        let c: Vec<Vec<f64>> =
                            tri.as_array().unwrap().iter().map(numbers).collect();
                        entry.push(canonical([
                            [c[0][0], c[0][1], c[0][2]],
                            [c[1][0], c[1][1], c[1][2]],
                            [c[2][0], c[2][1], c[2][2]],
                        ]));
                    }
                }
            }
            Some("MaterialInstanceConstant") => {
                let name = rec
                    .get("asset")
                    .and_then(Json::as_str)
                    .unwrap()
                    .rsplit('.')
                    .next()
                    .unwrap()
                    .to_string();
                let vectors = rec.get("vectors").unwrap();
                let colour = ["DiffuseColor", "BaseColorFactor"]
                    .iter()
                    .find_map(|k| vectors.get(k))
                    .map_or(vec![1.0, 1.0, 1.0], numbers);
                colours.insert(
                    (file.clone(), name.clone()),
                    [colour[0], colour[1], colour[2]],
                );
                let textures = rec.get("textures").unwrap();
                if let Some(t) = ["DiffuseColorMap", "BaseColorTexture"]
                    .iter()
                    .find_map(|k| textures.get(k).and_then(Json::as_str))
                {
                    textured.insert((file, name), t.to_string());
                }
            }
            Some("Texture2D") => {
                let asset = rec.get("asset").and_then(Json::as_str).unwrap().to_string();
                sizes.insert(asset, rec.get("size").map(numbers).unwrap());
            }
            _ => {}
        }
    }
    assert_eq!(unreal.len(), 16, "sixteen files were recorded");
    for (file, slots) in &unreal {
        let assets = dir.join("assets");
        let read =
            |name: &str| std::fs::read(assets.join(name)).map_err(|e| format!("{name}: {e}"));
        let model = Model::load(file, &read).unwrap_or_else(|e| panic!("{e}"));
        let mut ours: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (i, tri) in model.triangles.iter().enumerate() {
            // Unreal names a triangle with no material WorldGridMaterial (OBJ)
            // or -1 (glTF).
            let slot = match model.triangle_material[i] {
                Some(m) => model.materials[m].name.clone(),
                None if file.ends_with(".obj") => "WorldGridMaterial".into(),
                None => "-1".into(),
            };
            let p = |k: usize| {
                let v = model.points[tri[k]];
                [v.x, v.y, v.z]
            };
            ours.entry(slot)
                .or_default()
                .push(canonical([p(0), p(1), p(2)]));
        }
        let mut theirs = slots.clone();
        for list in theirs.values_mut().chain(ours.values_mut()) {
            list.sort();
        }
        assert_eq!(ours, theirs, "{file}: triangles by material");
        // Each corner's normal (Unreal packs normals in 8 bits a component)
        // and, where the file has UVs (Unreal makes some up for an OBJ
        // without), its UV.
        let source = std::fs::read_to_string(assets.join(file)).unwrap_or_default();
        let has_uvs = !file.ends_with(".obj") || source.lines().any(|l| l.starts_with("vt "));
        for (key, want) in &corners[file] {
            let i = (0..model.triangles.len())
                .find(|&i| {
                    let p = model.triangles[i].map(|k| {
                        let v = model.points[k];
                        [v.x, v.y, v.z]
                    });
                    canonical(p) == *key
                })
                .unwrap_or_else(|| panic!("{file}: no triangle {key}"));
            let p = model.triangles[i].map(|k| {
                let v = model.points[k];
                [v.x, v.y, v.z]
            });
            let from = start(p);
            let normals = turned(model.normals[i].map(|n| [n.x, n.y, n.z]), from);
            let uvs = turned(model.uvs[i], from);
            for k in 0..3 {
                for c in 0..3 {
                    assert!(
                        (normals[k][c] - want.normals[k][c]).abs() < 0.01,
                        "{file}: {key} corner {k} normal {:?}, Unreal {:?}",
                        normals[k],
                        want.normals[k]
                    );
                }
                if has_uvs {
                    for c in 0..2 {
                        assert!(
                            (uvs[k][c] - want.uvs[k][c]).abs() < 1e-4,
                            "{file}: {key} corner {k} UV {:?}, Unreal {:?}",
                            uvs[k],
                            want.uvs[k]
                        );
                    }
                }
            }
        }
        for m in &model.materials {
            let want = colours
                .get(&(file.clone(), m.name.clone()))
                .unwrap_or_else(|| panic!("{file}: Unreal made no material {}", m.name));
            let texture = textured.get(&(file.clone(), m.name.clone()));
            assert_eq!(
                m.texture.is_some(),
                texture.is_some(),
                "{file}: {} has a texture in one and not the other",
                m.name
            );
            if let (Some(ours), Some(theirs)) = (&m.texture, texture) {
                let size = &sizes[theirs];
                assert_eq!(
                    [ours.width as f64, ours.height as f64],
                    [size[0], size[1]],
                    "{file}: {} texture size",
                    m.name
                );
            }
            for k in 0..3 {
                assert!(
                    (m.colour[k] - want[k]).abs() < 1e-6,
                    "{file}: {} colour {:?}, Unreal {:?}",
                    m.name,
                    m.colour,
                    want
                );
            }
        }
    }
}

mod scenes {
    use unrealrs_engine::render::{draw_list, DrawGeometry};
    use unrealrs_engine::script::Session;
    use unrealrs_engine::World;

    fn examples() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
    }

    fn run(script: &str) -> Result<Session, String> {
        let mut s = Session::new(World::new);
        s.base_dir = Some(examples());
        match s.run_script(script) {
            (_, Some(e)) => Err(e),
            (_, None) => Ok(s),
        }
    }

    fn models(s: &Session) -> Vec<(String, usize)> {
        draw_list(&s.world)
            .into_iter()
            .filter_map(|d| match d.geometry {
                DrawGeometry::Model { model, .. } => Some((d.actor, model.triangles.len())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_model_is_a_static_mesh_that_blocks_and_is_drawn_in_colour() {
        let s = run(
            "spawn Actor Floor box=1000,1000,10 loc=0,0,-10 collision=block
spawn Actor Tree model=models/tree.obj loc=300,0,0 collision=block
spawn Pawn Hero capsule=34,88 collision=block walk=1,0 loc=0,0,90
run 120",
        )
        .unwrap();
        let hero = s.world.find_actor("Hero").unwrap();
        let x = s.world.location(hero).x;
        // The lower cone of leaves (radius 90, from 90 cm up) stops the
        // capsule (radius 34, 178 cm tall) before the trunk would: 300 - 90 - 34.
        assert!((170.0..180.0).contains(&x), "{x}");
        let drawn = draw_list(&s.world);
        let tree: Vec<_> = drawn.iter().filter(|d| d.actor == "Tree").collect();
        assert_eq!(tree.len(), 1, "drawn once, as the model");
        let DrawGeometry::Model { file, model } = &tree[0].geometry else {
            panic!("not a model: {:?}", tree[0].geometry);
        };
        assert_eq!(file, "models/tree.obj");
        assert!(model.colours().iter().all(Option::is_some));
        // A frame names the model; the page fetches its triangles once.
        let frame = unrealrs_engine::camera::draw_list_json(&s.world);
        assert!(
            frame.contains("\"k\":\"model\",\"m\":\"models/tree.obj\""),
            "{frame}"
        );
        assert!(!frame.contains("\"fc\""));
        let json = s.world.models["models/tree.obj"].to_json();
        assert!(
            json.starts_with("{\"p\":[[") && json.contains("],\"t\":[[") && json.ends_with("]]}")
        );
    }

    #[test]
    fn a_moving_actor_shows_its_model_instead_of_its_capsule() {
        let s = run("spawn Actor Floor box=1000,1000,10 loc=0,0,-10 collision=block
spawn Pawn Hero capsule=34,88 collision=block walk=1,0 loc=0,0,90 model=models/hero.glb modelloc=0,0,-88
run 30")
        .unwrap();
        assert_eq!(models(&s), vec![("Hero".to_string(), 84)]);
        let hero = draw_list(&s.world)
            .into_iter()
            .find(|d| d.actor == "Hero")
            .unwrap();
        let loc = s.world.location(s.world.find_actor("Hero").unwrap());
        assert!(loc.x > 10.0);
        // Its feet at the capsule's base.
        assert!((hero.centre.z - (loc.z - 88.0)).abs() < 1e-9);
        assert!((hero.centre.x - loc.x).abs() < 1e-9);
    }

    #[test]
    fn a_class_default_model_is_read_when_the_class_is_defined() {
        let s = run("class Crate : Actor
  defaults box=50,50,50 model=models/crate.gltf collision=block
end
class Spawner : Actor
  event BeginPlay
    SpawnActor(\"Crate\", Vector(0, 0, 50))
  end
end
spawn Spawner S
run 1")
        .unwrap();
        let shown = models(&s);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].1, 24);
    }

    #[test]
    fn save_and_load_keep_a_model() {
        let dir = std::env::temp_dir().join(format!("unrealrs_models_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("scene.json");
        let file = file.to_str().unwrap();
        run(&format!(
            "spawn Actor Crate box=50,50,50 model=models/crate.gltf modelrot=0,30,0 collision=block
save {file}"
        ))
        .unwrap();
        let s = run(&format!("load {file}")).unwrap();
        assert_eq!(models(&s), vec![("Crate".to_string(), 24)]);
        let crate_ = draw_list(&s.world)
            .into_iter()
            .find(|d| d.actor == "Crate")
            .unwrap();
        assert!((crate_.rotation.rotator().yaw - 30.0).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_mistakes_are_explained() {
        let err = |script: &str| run(script).err().unwrap_or_default();
        assert!(err("spawn Pawn P model=models/hero.glb walk=1,0").contains("shape of its own"));
        assert!(err("spawn Actor A box=10,10,10 modelloc=0,0,1").contains("need model="));
        assert!(err("spawn Actor A model=models/tree.mtl").contains("unknown model format"));
        assert!(err("spawn Actor A model=models/gone.glb").contains("cannot read"));
        let out = run("model models/hero.glb").map(|_| ());
        assert_eq!(out, Ok(()));
    }
}
