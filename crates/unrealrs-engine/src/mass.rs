//! A simulated body's mass properties worked out from its shapes: its
//! volume, centre of mass and inertia, as Unreal works them out from a body
//! setup's simple collision (UE 5.8.4, `conformance/unreal/probes/compound_*.ues`).

use unrealrs_core::{Quat, Transform, Vector};

use crate::collision::Shape;

/// A symmetric 3 × 3 matrix, by rows.
pub(crate) type Mat3 = [[f64; 3]; 3];

const ZERO: Mat3 = [[0.0; 3]; 3];

/// How a solid's volume is spread: its volume (cm³), centroid, and second
/// moment about the centroid, ∫ (x − c)(x − c)ᵀ dV (cm⁵).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spread {
    pub(crate) volume: f64,
    pub(crate) centroid: Vector,
    pub(crate) second: Mat3,
}

impl Spread {
    /// A shape's, in its own space.
    pub(crate) fn of(shape: &Shape) -> Spread {
        let pi = std::f64::consts::PI;
        let diag = |v: f64, x: f64, y: f64, z: f64| {
            [[v * x, 0.0, 0.0], [0.0, v * y, 0.0], [0.0, 0.0, v * z]]
        };
        match *shape {
            Shape::Box { half_extent: h } => {
                let v = 8.0 * h.x * h.y * h.z;
                Spread {
                    volume: v,
                    centroid: Vector::ZERO,
                    second: diag(v, h.x * h.x / 3.0, h.y * h.y / 3.0, h.z * h.z / 3.0),
                }
            }
            Shape::Sphere { radius: r } => {
                let v = 4.0 / 3.0 * pi * r.powi(3);
                let k = r * r / 5.0;
                Spread {
                    volume: v,
                    centroid: Vector::ZERO,
                    second: diag(v, k, k, k),
                }
            }
            Shape::Capsule {
                radius: r,
                half_height,
            } => {
                // A cylinder 2a long and two half balls, along z.
                let a = (half_height - r).max(0.0);
                let vc = pi * r * r * 2.0 * a;
                let vb = 4.0 / 3.0 * pi * r.powi(3);
                // About the centre: across the axis, r²/4 for the cylinder
                // and r²/5 for the ball; along it, a²/3 for the cylinder and,
                // for the half balls pushed a out, r²/5 + a² + 3ar/4.
                let across = vc * r * r / 4.0 + vb * r * r / 5.0;
                let along = vc * a * a / 3.0 + vb * (r * r / 5.0 + a * a + 0.75 * a * r);
                Spread {
                    volume: vc + vb,
                    centroid: Vector::ZERO,
                    second: [[across, 0.0, 0.0], [0.0, across, 0.0], [0.0, 0.0, along]],
                }
            }
            Shape::Convex(ref hull) => hull.spread(),
            // A triangle mesh has no volume: it never simulates.
            Shape::Mesh(_) => Spread {
                volume: 0.0,
                centroid: Vector::ZERO,
                second: diag(0.0, 0.0, 0.0, 0.0),
            },
        }
    }

    /// Moved into a parent space by `t` (its scale stretching the solid).
    pub(crate) fn placed(&self, t: &Transform) -> Spread {
        let s = t.scale;
        let det = (s.x * s.y * s.z).abs();
        // The linear part, R S, as columns.
        let cols = [
            t.rotation.rotate_vector(Vector::new(s.x, 0.0, 0.0)),
            t.rotation.rotate_vector(Vector::new(0.0, s.y, 0.0)),
            t.rotation.rotate_vector(Vector::new(0.0, 0.0, s.z)),
        ];
        let l = |i: usize, j: usize| get(cols[j], i);
        let mut second = ZERO;
        for (i, row) in second.iter_mut().enumerate() {
            for (j, out) in row.iter_mut().enumerate() {
                let mut sum = 0.0;
                for k in 0..3 {
                    for m in 0..3 {
                        sum += l(i, k) * self.second[k][m] * l(j, m);
                    }
                }
                *out = sum * det;
            }
        }
        Spread {
            volume: self.volume * det,
            centroid: t.transform_position(self.centroid),
            second,
        }
    }

    /// Several solids as one.
    pub(crate) fn sum(parts: &[Spread]) -> Option<Spread> {
        let volume: f64 = parts.iter().map(|p| p.volume).sum();
        if volume <= 0.0 {
            return None;
        }
        let centroid = parts
            .iter()
            .fold(Vector::ZERO, |acc, p| acc + p.centroid * p.volume)
            * (1.0 / volume);
        let mut second = ZERO;
        for p in parts {
            let d = p.centroid - centroid;
            for (i, row) in second.iter_mut().enumerate() {
                for (j, out) in row.iter_mut().enumerate() {
                    *out += p.second[i][j] + p.volume * get(d, i) * get(d, j);
                }
            }
        }
        Some(Spread {
            volume,
            centroid,
            second,
        })
    }

    /// The inertia tensor of a unit mass spread this way (cm²).
    pub(crate) fn unit_inertia(&self) -> Mat3 {
        let k = 1.0 / self.volume;
        let trace = self.second[0][0] + self.second[1][1] + self.second[2][2];
        let mut out = ZERO;
        for (i, row) in out.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                let id = if i == j { trace } else { 0.0 };
                *v = (id - self.second[i][j]) * k;
            }
        }
        out
    }
}

pub(crate) fn get(v: Vector, i: usize) -> f64 {
    match i {
        0 => v.x,
        1 => v.y,
        _ => v.z,
    }
}

/// The principal moments of a symmetric matrix and the rotation whose axes
/// are its principal axes (Jacobi sweeps): `m = R diag(d) Rᵀ`.
pub(crate) fn principal(m: &Mat3) -> (Vector, Quat) {
    let mut a = *m;
    let mut v: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let scale = a.iter().flatten().fold(0.0_f64, |s, x| s.max(x.abs()));
    for _ in 0..50 {
        let off = a[0][1].abs() + a[0][2].abs() + a[1][2].abs();
        if off <= 1e-15 * scale.max(1e-300) {
            break;
        }
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q].abs() <= 1e-300 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let t = if theta == 0.0 { 1.0 } else { t };
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            for row in &mut a {
                let (akp, akq) = (row[p], row[q]);
                row[p] = c * akp - s * akq;
                row[q] = s * akp + c * akq;
            }
            let (row_p, row_q) = (a[p], a[q]);
            for k in 0..3 {
                a[p][k] = c * row_p[k] - s * row_q[k];
                a[q][k] = s * row_p[k] + c * row_q[k];
            }
            for row in &mut v {
                let (vp, vq) = (row[p], row[q]);
                row[p] = c * vp - s * vq;
                row[q] = s * vp + c * vq;
            }
        }
    }
    // A proper rotation: flip the last axis if the axes are left-handed.
    let det = v[0][0] * (v[1][1] * v[2][2] - v[1][2] * v[2][1])
        - v[0][1] * (v[1][0] * v[2][2] - v[1][2] * v[2][0])
        + v[0][2] * (v[1][0] * v[2][1] - v[1][1] * v[2][0]);
    if det < 0.0 {
        for row in &mut v {
            row[2] = -row[2];
        }
    }
    (Vector::new(a[0][0], a[1][1], a[2][2]), from_matrix(&v))
}

/// The rotation whose matrix (columns: the rotated axes) is `m`.
fn from_matrix(m: &Mat3) -> Quat {
    let trace = m[0][0] + m[1][1] + m[2][2];
    let q = if trace > 0.0 {
        let s = 0.5 / (trace + 1.0).sqrt();
        Quat {
            w: 0.25 / s,
            x: (m[2][1] - m[1][2]) * s,
            y: (m[0][2] - m[2][0]) * s,
            z: (m[1][0] - m[0][1]) * s,
        }
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = 2.0 * (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        Quat {
            w: (m[2][1] - m[1][2]) / s,
            x: 0.25 * s,
            y: (m[0][1] + m[1][0]) / s,
            z: (m[0][2] + m[2][0]) / s,
        }
    } else if m[1][1] > m[2][2] {
        let s = 2.0 * (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        Quat {
            w: (m[0][2] - m[2][0]) / s,
            x: (m[0][1] + m[1][0]) / s,
            y: 0.25 * s,
            z: (m[1][2] + m[2][1]) / s,
        }
    } else {
        let s = 2.0 * (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        Quat {
            w: (m[1][0] - m[0][1]) / s,
            x: (m[0][2] + m[2][0]) / s,
            y: (m[1][2] + m[2][1]) / s,
            z: 0.25 * s,
        }
    };
    q.normalized()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_boxes_side_by_side_are_one_long_box() {
        let cube = Spread::of(&Shape::Box {
            half_extent: Vector::new(10.0, 10.0, 10.0),
        });
        let at = |x: f64| Transform {
            translation: Vector::new(x, 0.0, 0.0),
            ..Transform::IDENTITY
        };
        let both = Spread::sum(&[cube.placed(&at(-10.0)), cube.placed(&at(10.0))]).unwrap();
        let long = Spread::of(&Shape::Box {
            half_extent: Vector::new(20.0, 10.0, 10.0),
        });
        for i in 0..3 {
            for j in 0..3 {
                assert!((both.second[i][j] - long.second[i][j]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn principal_axes_diagonalise() {
        let m = [[5.0, 1.0, 0.5], [1.0, 4.0, -0.3], [0.5, -0.3, 2.0]];
        let (d, q) = principal(&m);
        // R diag(d) Rᵀ x = m x for a few x.
        for x in [Vector::new(1.0, 0.0, 0.0), Vector::new(0.3, -2.0, 1.0)] {
            let local = q.inverse().rotate_vector(x);
            let back = q.rotate_vector(Vector::new(local.x * d.x, local.y * d.y, local.z * d.z));
            for (i, row) in m.iter().enumerate() {
                let want: f64 = (0..3).map(|j| row[j] * get(x, j)).sum();
                assert!((get(back, i) - want).abs() < 1e-9);
            }
        }
    }

    /// UE 5.8.4's mass properties of a body of `parts` (shape, place).
    fn body(parts: &[(Shape, Transform)]) -> (f64, Vector, Vec<f64>) {
        let spread: Vec<Spread> = parts.iter().map(|(s, t)| Spread::of(s).placed(t)).collect();
        let total = Spread::sum(&spread).unwrap();
        let mass = (total.volume / 1000.0).powf(0.75);
        let (d, _) = principal(&total.unit_inertia());
        let mut moments = vec![d.x * mass, d.y * mass, d.z * mass];
        moments.sort_by(f64::total_cmp);
        (mass, total.centroid, moments)
    }

    fn at(x: f64, y: f64, z: f64, pitch: f64, yaw: f64, roll: f64) -> Transform {
        Transform::new(
            unrealrs_core::Rotator::new(pitch, yaw, roll),
            Vector::new(x, y, z),
            Vector::ONE,
        )
    }

    fn cuboid(x: f64, y: f64, z: f64) -> Shape {
        Shape::Box {
            half_extent: Vector::new(x, y, z),
        }
    }

    fn check(got: (f64, Vector, Vec<f64>), mass: f64, com: Vector, moments: [f64; 3]) {
        assert!((got.0 - mass).abs() < 1e-3, "{got:?}");
        assert!(got.1.equals(com, 1e-3), "{got:?}");
        for (g, w) in got.2.iter().zip(moments) {
            assert!((g - w).abs() < 1e-3 * w, "{got:?}");
        }
    }

    #[test]
    fn matches_unreal_for_an_l_of_two_boxes() {
        // compound_mass.ues `C3` and `C11` (UE 5.8.4 GetMass,
        // GetMassSpaceLocal, GetBodyInertiaTensor).
        let l = body(&[
            (cuboid(40.0, 10.0, 10.0), Transform::IDENTITY),
            (cuboid(10.0, 10.0, 30.0), at(30.0, 0.0, 40.0, 0.0, 0.0, 0.0)),
        ]);
        let com = Vector::new(12.857, 0.0, 17.143);
        check(l, 20.471094, com, [5709.625, 17741.615, 22086.5]);
        let turned = body(&[
            (cuboid(40.0, 10.0, 10.0), at(0.0, 0.0, 0.0, 0.0, 30.0, 0.0)),
            (
                cuboid(10.0, 10.0, 30.0),
                at(30.0, 0.0, 40.0, 20.0, 0.0, 0.0),
            ),
        ]);
        check(turned, 20.471094, com, [6953.343, 16879.482, 21704.914]);
    }

    #[test]
    fn matches_unreal_for_a_dumbbell_and_a_capsule() {
        // compound_mass.ues `C4` and `C12`.
        let ball = Shape::Sphere { radius: 20.0 };
        let bar = Shape::Capsule {
            radius: 5.0,
            half_height: 50.0,
        };
        let dumbbell = body(&[
            (ball.clone(), at(-50.0, 0.0, 0.0, 0.0, 0.0, 0.0)),
            (ball, at(50.0, 0.0, 0.0, 0.0, 0.0, 0.0)),
            (bar, at(0.0, 0.0, 0.0, 90.0, 0.0, 0.0)),
        ]);
        check(
            dumbbell,
            25.386927,
            Vector::ZERO,
            [3680.436, 62688.895, 62688.895],
        );
        let capsule = body(&[(
            Shape::Capsule {
                radius: 10.0,
                half_height: 40.0,
            },
            Transform::IDENTITY,
        )]);
        check(
            capsule,
            10.515707,
            Vector::ZERO,
            [506.666, 5023.64, 5023.64],
        );
    }

    #[test]
    fn overlapping_shapes_count_twice_and_scale_counts() {
        // compound_mass.ues `C6` (two cubes in one place) and `C7` (scale 2).
        let cube = cuboid(20.0, 20.0, 20.0);
        let twice = body(&[
            (cube.clone(), Transform::IDENTITY),
            (cube.clone(), Transform::IDENTITY),
        ]);
        check(twice, 38.054626, Vector::ZERO, [10147.9, 10147.9, 10147.9]);
        let scaled = body(&[(
            cube,
            Transform {
                translation: Vector::new(20.0, 0.0, 0.0),
                scale: Vector::ONE * 2.0,
                ..Transform::IDENTITY
            },
        )]);
        check(
            scaled,
            107.63475,
            Vector::new(20.0, 0.0, 0.0),
            [114810.398; 3],
        );
    }

    #[test]
    fn a_convex_cube_is_a_box() {
        // compound_mass.ues `C8`: the same as a box.
        let mut points = Vec::new();
        for i in 0..8 {
            let c = |b: usize| if i & b == 0 { -20.0 } else { 20.0 };
            points.push(Vector::new(c(1), c(2), c(4)));
        }
        let hull = crate::collision::Hull::new(&points).unwrap();
        let got = body(&[(
            Shape::Convex(std::sync::Arc::new(hull)),
            at(5.0, 0.0, 0.0, 0.0, 0.0, 0.0),
        )]);
        check(got, 22.627419, Vector::new(5.0, 0.0, 0.0), [6033.978; 3]);
    }

    fn hull(points: &[[f64; 3]]) -> Shape {
        let points: Vec<Vector> = points
            .iter()
            .map(|p| Vector::new(p[0], p[1], p[2]))
            .collect();
        Shape::Convex(std::sync::Arc::new(
            crate::collision::Hull::new(&points).unwrap(),
        ))
    }

    #[test]
    fn matches_unreal_for_lone_hulls_and_capsules() {
        // single_convex.ues and single_capsule.ues (UE 5.8.4 GetMass,
        // GetMassSpaceLocal, GetBodyInertiaTensor).
        let one = |s: Shape| body(&[(s, Transform::IDENTITY)]);
        let wedge = hull(&[
            [-20.0, -30.0, 0.0],
            [20.0, -30.0, 0.0],
            [-20.0, -30.0, 30.0],
            [-20.0, 30.0, 0.0],
            [20.0, 30.0, 0.0],
            [-20.0, 30.0, 30.0],
        ]);
        let com = Vector::new(-6.667, 0.0, 10.0);
        check(one(wedge), 14.696939, com, [2041.241, 4862.546, 5996.859]);
        let pyramid = hull(&[
            [-25.0, -25.0, 0.0],
            [25.0, -25.0, 0.0],
            [25.0, 25.0, 0.0],
            [-25.0, 25.0, 0.0],
            [0.0, 0.0, 50.0],
        ]);
        let com = Vector::new(0.0, 0.0, 12.5);
        check(one(pyramid), 16.399916, com, [3587.481, 3587.481, 4099.979]);
        let rock = hull(&[
            [22.0, 3.0, -5.0],
            [-18.0, 10.0, -8.0],
            [5.0, -20.0, -12.0],
            [0.0, 4.0, 21.0],
            [-10.0, -12.0, 15.0],
            [14.0, 16.0, 10.0],
            [-6.0, 20.0, -2.0],
            [10.0, -8.0, -18.0],
            [-20.0, -6.0, 6.0],
            [16.0, -14.0, 8.0],
            [3.0, 12.0, -17.0],
            [-12.0, -2.0, -19.0],
        ]);
        let com = Vector::new(0.918, -0.149, -0.969);
        check(one(rock), 11.097054, com, [1439.789, 1508.163, 1560.528]);
        let capsule = Shape::Capsule {
            radius: 10.0,
            half_height: 50.0,
        };
        check(
            one(capsule),
            12.600566,
            Vector::ZERO,
            [612.027, 9522.428, 9522.428],
        );
    }
}
