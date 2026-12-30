//! Static triangle meshes: traces, sweeps and overlaps against triangles in
//! closed form, a mesh against the same triangles as separate actors on
//! random cases, and characters, projectiles and bodies on mesh geometry
//! matching the same geometry built from boxes.

use std::sync::Arc;

use unrealrs_core::{Transform, Vector};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

fn at(x: f64, y: f64, z: f64) -> Transform {
    Transform::from_location(Vector::new(x, y, z))
}

fn mesh_actor(w: &mut World, name: &str, t: Transform, soup: &str) -> ActorId {
    let id = w.spawn("Actor", t, Some(name)).unwrap();
    let mesh = TriMesh::from_soup(soup).unwrap();
    w.add_component(
        id,
        ShapeComponent::new(Shape::Mesh(Arc::new(mesh))).with_response(CollisionResponse::Block),
    );
    id
}

/// One triangle in the plane z = 0, corners (0,0), (200,0), (0,200).
const TRI: &str = "0,0,0;200,0,0;0,200,0";

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn line_trace_hits_a_triangle_where_it_crosses_its_plane() {
    let mut w = World::new();
    let id = mesh_actor(&mut w, "Tri", Transform::IDENTITY, TRI);
    // Slanted down through (50, 50, 0), a third of the way along.
    let hit = w
        .line_trace(
            Vector::new(20.0, 50.0, 30.0),
            Vector::new(110.0, 50.0, -60.0),
            &[],
        )
        .unwrap();
    assert_eq!(hit.actor, id);
    assert!(close(hit.time, 1.0 / 3.0, 1e-6), "{}", hit.time);
    assert!(hit.location.equals(Vector::new(50.0, 50.0, 0.0), 1e-4));
    assert!(hit.normal.equals(Vector::UP, 1e-6));
    let face = hit.face.unwrap();
    assert_eq!(face.index, 0);
    assert!(face.normal.equals(Vector::UP, 1e-9));
    assert!(!w.hit_on_edge(&hit));
    // Past the hypotenuse (x + y > 200) it misses.
    assert!(w
        .line_trace(
            Vector::new(120.0, 90.0, 10.0),
            Vector::new(120.0, 90.0, -10.0),
            &[]
        )
        .is_none());
    // From below the triangle is hit too, with the normal facing down.
    let below = w
        .line_trace(
            Vector::new(50.0, 50.0, -10.0),
            Vector::new(50.0, 50.0, 10.0),
            &[],
        )
        .unwrap();
    assert!(below.normal.equals(-Vector::UP, 1e-6));
    assert!(below.face.unwrap().normal.equals(-Vector::UP, 1e-9));
}

#[test]
fn sphere_sweeps_meet_a_triangle_face_edge_and_corner() {
    let mut w = World::new();
    mesh_actor(&mut w, "Tri", Transform::IDENTITY, TRI);
    let r = 10.0;
    // Onto the face: stops with its centre r above the plane.
    let hit = w
        .sweep_sphere(
            Vector::new(50.0, 50.0, 100.0),
            Vector::new(50.0, 50.0, -100.0),
            r,
            &[],
        )
        .unwrap();
    assert!(close(hit.distance, 90.0, 1e-4), "{}", hit.distance);
    assert!(!w.hit_on_edge(&hit));
    // Straight down past the edge y = 0, its centre 6 cm out: it meets the
    // edge when its centre is sqrt(r² - 6²) = 8 above it.
    let hit = w
        .sweep_sphere(
            Vector::new(100.0, -6.0, 100.0),
            Vector::new(100.0, -6.0, -100.0),
            r,
            &[],
        )
        .unwrap();
    assert!(close(hit.distance, 92.0, 1e-4), "{}", hit.distance);
    assert!(hit.normal.equals(Vector::new(0.0, -0.6, 0.8), 1e-4));
    assert!(w.hit_on_edge(&hit));
    // Along x toward the corner at the origin, offset 3 down and 4 aside:
    // it meets the corner when its centre is sqrt(r² - 25) = 8.660 short of it.
    let hit = w
        .sweep_sphere(
            Vector::new(-100.0, -4.0, 3.0),
            Vector::new(100.0, -4.0, 3.0),
            r,
            &[],
        )
        .unwrap();
    assert!(
        close(hit.location.x, -75.0_f64.sqrt(), 1e-4),
        "{}",
        hit.location.x
    );
}

#[test]
fn capsule_and_box_sweeps_rest_on_a_tilted_triangle() {
    let mut w = World::new();
    // The triangle turned 30 degrees about y (its plane rises toward -x).
    let mut t = Transform::IDENTITY;
    t.rotation = unrealrs_core::Rotator::new(30.0, 0.0, 0.0).quaternion();
    mesh_actor(&mut w, "Tri", t, "-200,-200,0;200,-200,0;0,200,0");
    let n = t.rotation.rotate_vector(Vector::UP);
    // A capsule dropped straight down above the origin touches the plane with
    // its lower hemisphere: its centre ends r/cos30 + (h - r) above the plane.
    let capsule = Shape::Capsule {
        radius: 20.0,
        half_height: 50.0,
    };
    let start = at(0.0, 0.0, 200.0);
    let hit = w
        .sweep_shape(&capsule, &start, Vector::new(0.0, 0.0, -200.0), &[])
        .unwrap();
    let expect = 20.0 / 30.0_f64.to_radians().cos() + 30.0;
    assert!(close(hit.location.z, expect, 1e-3), "{}", hit.location.z);
    assert!(hit.normal.equals(n, 1e-4));
    // A box of half size 10 dropped likewise stops with its lowest corner edge on
    // the plane: its centre 10 (cos30 + sin30) / cos30 above the origin.
    let cube = Shape::Box {
        half_extent: Vector::ONE * 10.0,
    };
    let hit = w
        .sweep_shape(&cube, &start, Vector::new(0.0, 0.0, -200.0), &[])
        .unwrap();
    let c = 30.0_f64.to_radians();
    let expect = 10.0 * (c.cos() + c.sin()) / c.cos();
    assert!(close(hit.location.z, expect, 1e-3), "{}", hit.location.z);
}

/// A tiny deterministic generator, so the random cases repeat.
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

#[test]
fn a_mesh_answers_as_its_triangles_do_one_by_one() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut soup = Vec::new();
    for _ in 0..120 {
        let a = rng.point(300.0);
        for p in [a, a + rng.point(60.0), a + rng.point(60.0)] {
            soup.push(format!("{},{},{}", p.x, p.y, p.z));
        }
    }
    let mut whole = World::new();
    mesh_actor(&mut whole, "Mesh", Transform::IDENTITY, &soup.join(";"));
    let mut apart = World::new();
    for (i, tri) in soup.chunks(3).enumerate() {
        mesh_actor(
            &mut apart,
            &format!("T{i}"),
            Transform::IDENTITY,
            &tri.join(";"),
        );
    }
    let shapes = [
        Shape::Sphere { radius: 15.0 },
        Shape::Capsule {
            radius: 12.0,
            half_height: 40.0,
        },
        Shape::Box {
            half_extent: Vector::new(10.0, 20.0, 5.0),
        },
    ];
    let mut hits = 0;
    for case in 0..300 {
        let from = rng.point(400.0);
        let to = rng.point(400.0);
        let (a, b) = if case % 4 == 0 {
            (
                whole.line_trace(from, to, &[]),
                apart.line_trace(from, to, &[]),
            )
        } else {
            let shape = &shapes[case % 3];
            let t = Transform {
                translation: from,
                rotation: unrealrs_core::Rotator::new(
                    rng.range(-90.0, 90.0),
                    rng.range(-180.0, 180.0),
                    0.0,
                )
                .quaternion(),
                ..Transform::IDENTITY
            };
            (
                whole.sweep_shape(shape, &t, to, &[]),
                apart.sweep_shape(shape, &t, to, &[]),
            )
        };
        match (a, b) {
            (None, None) => {}
            (Some(a), Some(b)) => {
                hits += 1;
                assert!(
                    close(a.time, b.time, 1e-7),
                    "case {case}: {} vs {}",
                    a.time,
                    b.time
                );
                assert_eq!(a.start_penetrating, b.start_penetrating);
                // The same triangle, unless two were met together.
                let name = apart.actor_name(b.actor);
                if a.face.unwrap().index != name[1..].parse::<usize>().unwrap() {
                    assert!(close(a.time, b.time, 1e-9), "case {case}");
                }
            }
            (a, b) => panic!(
                "case {case}: {:?} vs {:?}",
                a.map(|h| h.time),
                b.map(|h| h.time)
            ),
        }
    }
    assert!(hits > 40, "only {hits} hits");
}

/// A scene with a floor at z = 0 made either of a box or of two triangles
/// facing up (`(c - a) x (b - a)`).
fn floor_scene(mesh: bool, rest: &str) -> World {
    let floor = if mesh {
        "spawn Actor Floor tris=2000,2000,0;2000,-2000,0;-2000,-2000,0;-2000,2000,0;2000,2000,0;-2000,-2000,0 collision=block"
    } else {
        "spawn Actor Floor loc=0,0,-10 box=2000,2000,10 collision=block"
    };
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!("{floor}\n{rest}"));
    assert_eq!(err, None);
    s.world
}

#[test]
fn characters_walk_on_a_mesh_floor_as_on_a_box() {
    let scene = "\
spawn Pawn A loc=0,0,60 capsule=30,60 collision=block walk=1,0.3
spawn Pawn B loc=-300,0,300 capsule=20,50 collision=block walk=0,1
spawn Actor Wall loc=500,0,100 box=20,500,100 collision=block
run 30
input B jump=true
run 60";
    let (a, b) = (floor_scene(false, scene), floor_scene(true, scene));
    for name in ["A", "B"] {
        let (pa, pb) = (
            a.location(a.find_actor(name).unwrap()),
            b.location(b.find_actor(name).unwrap()),
        );
        assert!(pa.equals(pb, 1e-6), "{name}: {pa:?} vs {pb:?}");
    }
}

#[test]
fn characters_climb_mesh_ramps_and_steps_and_walk_off_their_edges() {
    // A 20 degree ramp up to a platform 100 high, as a box and as triangles.
    let rise = 100.0;
    let run = rise / 20.0_f64.to_radians().tan();
    let tris = format!(
        "spawn Actor Floor tris=3000,3000,0;3000,-3000,0;-3000,-3000,0;-3000,3000,0;3000,3000,0;-3000,-3000,0 collision=block\n\
         spawn Actor Ramp tris={run},300,{rise};{run},-300,{rise};0,-300,0;0,300,0;{run},300,{rise};0,-300,0 collision=block\n\
         spawn Actor Top loc={},0,{} box=200,300,{} collision=block\n",
        run + 200.0,
        rise / 2.0,
        rise / 2.0
    );
    let walker = "spawn Pawn P loc=-200,0,52.15 capsule=20,50 collision=block walk=1,0\nrun 150\n";
    let mut s = Session::new(World::new);
    assert_eq!(s.run_script(&format!("{tris}{walker}")).1, None);
    let w = &s.world;
    let p = w.find_actor("P").unwrap();
    let at = w.location(p);
    // It went up the ramp, over the platform and off its far end, and fell
    // back to the floor beyond it.
    assert!(at.x > run + 400.0, "{at:?}");
    assert!(close(at.z, 52.15, 0.3), "{at:?}");
}

#[test]
fn projectiles_bounce_off_mesh_slopes_as_off_box_faces() {
    // A 30 degree slope as a turned box's top face and as two triangles.
    let shot = "spawn Actor Ball loc=0,0,300 radius=10 collision=block vel=100,0,-200 bounce=0.6\nrun 90\n";
    let c = 30.0_f64.to_radians();
    let (dx, dz) = (500.0 * c.cos(), 500.0 * c.sin());
    let boxed = format!(
        "spawn Actor Slope loc={},0,{} rot=30,0,0 box=500,500,20 collision=block\n{shot}",
        20.0 * c.sin(),
        -20.0 * c.cos()
    );
    let mesh = format!(
        "spawn Actor Slope tris={dx},500,{dz};{dx},-500,{dz};{lx},-500,{lz};{lx},500,{lz};{dx},500,{dz};{lx},-500,{lz} collision=block\n{shot}",
        lx = -dx,
        lz = -dz,
    );
    let run = |script: &str| {
        let mut s = Session::new(World::new);
        assert_eq!(s.run_script(script).1, None);
        let id = s.world.find_actor("Ball").unwrap();
        s.world.location(id)
    };
    let (a, b) = (run(&boxed), run(&mesh));
    assert!(a.equals(b, 1e-4), "{a:?} vs {b:?}");
}

#[test]
fn a_box_rests_flat_across_two_triangles_of_a_mesh_floor() {
    let scene = "spawn Actor Crate loc=0,0,40 rot=0,30,0 box=20,20,20 collision=block physics=true\nrun 120";
    let (a, b) = (floor_scene(false, scene), floor_scene(true, scene));
    let id = |w: &World| w.find_actor("Crate").unwrap();
    let (pa, pb) = (a.location(id(&a)), b.location(id(&b)));
    // Both come to rest flat on the floor; the order the corners land in
    // differs (the mesh's contact points are merged from two triangles), so
    // where the landing nudges them differs by a cm or two.
    assert!(
        close(pa.z, pb.z, 1e-3) && (pa - pb).size() < 3.0,
        "{pa:?} vs {pb:?}"
    );
    let (ra, rb) = (
        a.world_transform(id(&a)).rotation.rotator(),
        b.world_transform(id(&b)).rotation.rotator(),
    );
    assert!((ra.pitch - rb.pitch).abs() < 0.01 && (ra.roll - rb.roll).abs() < 0.01);
}

#[test]
fn meshes_are_static_and_need_file_access() {
    let mut s = Session::new(World::new);
    let (_, err) =
        s.run_script("spawn Actor M tris=0,1,0;1,0,0;0,0,0 collision=block physics=true");
    assert!(err.unwrap().contains("static"));
    let mut s = Session::new(World::new);
    s.allow_fs = false;
    let (_, err) = s.run_script("spawn Actor M mesh=ramp.obj collision=block");
    assert!(err.unwrap().contains("file access"));
}

#[test]
fn obj_files_load_relative_to_the_script() {
    let dir = std::env::temp_dir().join(format!("unrealrs_obj_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("quad.obj"),
        "v -100 -100 0\nv 100 -100 0\nv 100 100 0\nv -100 100 0\nf 1 2 3 4\n",
    )
    .unwrap();
    let mut s = Session::new(World::new);
    s.base_dir = Some(dir.clone());
    let (_, err) = s.run_script(
        "spawn Actor Q mesh=quad.obj loc=0,0,50 scale=2 collision=block\n\
         spawn Actor Ball loc=150,150,100 radius=10 collision=block vel=0,0,-100\nrun 60",
    );
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(err, None);
    let ball = s.world.location(s.world.find_actor("Ball").unwrap());
    // Scaled 2, the quad reaches 200 cm out: the ball stopped on it.
    assert!(ball.z > 59.0 && ball.z < 62.0, "{ball:?}");
}

#[test]
fn back_faces_block_casts_but_not_bodies_or_walking() {
    // TRI faces down: (c - a) x (b - a) = -z.
    let mut w = World::new();
    mesh_actor(&mut w, "Tri", Transform::IDENTITY, TRI);
    let swept = w
        .sweep_sphere(
            Vector::new(50.0, 50.0, 100.0),
            Vector::new(50.0, 50.0, -100.0),
            10.0,
            &[],
        )
        .unwrap();
    // A swept shape is blocked from behind, the face normal as wound...
    assert!(swept.normal.equals(Vector::UP, 1e-6));
    assert!(swept.face.unwrap().normal.equals(-Vector::UP, 1e-9));
    assert!(swept.walk_normal().equals(-Vector::UP, 1e-9));
    assert!(!w.hit_on_edge(&swept));
    // ...while a line trace's face normal turns toward the tracer.
    let traced = w
        .line_trace(
            Vector::new(50.0, 50.0, 100.0),
            Vector::new(50.0, 50.0, -100.0),
            &[],
        )
        .unwrap();
    assert!(traced.walk_normal().equals(Vector::UP, 1e-9));

    // A body falls through a floor of back faces; a character walks on it
    // (its floor checks' line traces find it).
    let back = "-2000,-2000,0;2000,-2000,0;2000,2000,0;-2000,-2000,0;2000,2000,0;-2000,2000,0";
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!(
        "set kill_z=-500\n\
         spawn Actor Floor tris={back} collision=block\n\
         spawn Actor Crate loc=-500,500,40 box=20,20,20 collision=block physics=true\n\
         spawn Pawn P loc=-300,0,52.15 capsule=20,50 collision=block walk=1,0\n\
         run 120"
    ));
    assert_eq!(err, None);
    assert!(
        s.world.find_actor("Crate").is_none(),
        "the crate fell out of the world"
    );
    let p = s.world.location(s.world.find_actor("P").unwrap());
    assert!(close(p.z, 52.15, 1e-3) && p.x > 500.0, "{p:?}");
}

#[test]
fn walking_down_terrain_of_back_faces_keeps_height_until_the_line_finds_the_band_passed() {
    // mesh_back_walk.ues `T3`: down terrain whose triangles face down, a
    // character stands on what its floor check's line trace finds. It moves
    // level, and keeps its height while its swept capsule is nearer the
    // faces than the band though the line's floor is beyond it. UE 5.8.4,
    // frames 11-16: 100.97, 100.97, 99.10, 99.10, 96.93 at 16.
    let mut s = Session::new(World::new);
    s.base_dir = Some(std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../conformance/unreal/probes"
    )));
    let (_, err) = s.run_script(
        "spawn Actor Terrain loc=0,4000,0 mesh=meshes/back/terrain.obj collision=block\n\
         spawn Pawn T3 loc=-300,4220,108.40 capsule=34,88 collision=block walk=0.6,0",
    );
    assert_eq!(err, None);
    let id = s.world.find_actor("T3").unwrap();
    let mut z = Vec::new();
    for _ in 0..16 {
        s.exec_line("run 1").unwrap();
        z.push(s.world.location(id).z);
    }
    for (frame, want) in [
        (11, 100.97),
        (12, 100.97),
        (13, 99.10),
        (14, 99.10),
        (16, 96.93),
    ] {
        assert!(close(z[frame - 1], want, 0.01), "frame {frame}: {:?}", z);
    }
}

#[test]
fn a_cube_landing_flat_on_a_triangle_tilts_less_than_on_a_box() {
    // mesh_rest_push.ues `L1` and box_land_yaw.ues `B30`: a 40 cm cube turned
    // 30 degrees dropped flat from 40 cm. UE 5.8.4 the frame after it lands:
    // on a triangle pitched 0.12 and rolled -0.181 degrees, 21.249 cm up; on a
    // box 0.17, -0.575 and 21.219. A triangle's corners are solved round its
    // outline, a box's first corner and then the opposite one.
    let cube = "spawn Actor C loc=400,-400,60 rot=0,30,0 box=20,20,20 collision=block physics=true\nrun 18";
    for (mesh, pitch, roll, z) in [(true, 0.12, -0.181, 21.249), (false, 0.17, -0.575, 21.219)] {
        let w = floor_scene(mesh, cube);
        let id = w.find_actor("C").unwrap();
        let t = w.world_transform(id);
        let r = t.rotation.rotator();
        assert!(close(r.pitch, pitch, 0.005), "mesh {mesh}: {r:?}");
        assert!(close(r.roll, roll, 0.005), "mesh {mesh}: {r:?}");
        assert!(
            close(t.translation.z, z, 0.005),
            "mesh {mesh}: {:?}",
            t.translation
        );
    }
}
