//! Compares two frame recordings (`unrealrs run --frames`), such as one from
//! this runtime and one produced from the same scene in Unreal Engine.

use std::collections::{BTreeMap, BTreeSet};

use unrealrs_core::{Json, Rotator};

type Pose = ([f64; 3], [f64; 3]);
type Frames = BTreeMap<u64, BTreeMap<String, Pose>>;
/// Each frame's events, for frames that list them, written so the order of
/// the two actors does not matter: `"Hit A B"` and `"Hit B A"` are one event.
pub type Events = BTreeMap<u64, BTreeSet<String>>;
/// Each AI pawn's paths, as the frames that set them list them (`"paths"`): the
/// frame and the path's points (none when the move ended).
pub type Paths = BTreeMap<String, Vec<(u64, Vec<[f64; 3]>)>>;

fn triple(json: Option<&Json>) -> Option<[f64; 3]> {
    match json?.as_array()? {
        [a, b, c] => Some([a.as_f64()?, b.as_f64()?, c.as_f64()?]),
        _ => None,
    }
}

/// Parses a recording: one JSON object per line, as written by `World::frame_json`.
pub fn parse(text: &str) -> Result<Frames, String> {
    let mut frames = Frames::new();
    for (index, line) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let bad = |what: &str| format!("line {}: {what}", index + 1);
        let json = Json::parse(line).map_err(|e| bad(&e))?;
        let frame = json
            .get("frame")
            .and_then(Json::as_f64)
            .ok_or_else(|| bad("no 'frame'"))?;
        let actors = json
            .get("actors")
            .and_then(Json::as_object)
            .ok_or_else(|| bad("no 'actors' object"))?;
        let mut poses = BTreeMap::new();
        for (name, pose) in actors {
            let loc = triple(pose.get("loc")).ok_or_else(|| bad("actor without 'loc': [x,y,z]"))?;
            let rot = triple(pose.get("rot")).unwrap_or([0.0; 3]);
            poses.insert(name.clone(), (loc, rot));
        }
        frames.insert(frame as u64, poses);
    }
    Ok(frames)
}

/// The `"events"` of each frame of a recording that has them, each event
/// with its two actors in name order, leaving out any that names an actor in
/// `ignore`.
pub fn parse_events(text: &str, ignore: &[&str]) -> Result<Events, String> {
    let mut events = Events::new();
    for (index, line) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let bad = |what: &str| format!("line {}: {what}", index + 1);
        let json = Json::parse(line).map_err(|e| bad(&e))?;
        let frame = json
            .get("frame")
            .and_then(Json::as_f64)
            .ok_or_else(|| bad("no 'frame'"))?;
        let Some(list) = json.get("events") else {
            continue;
        };
        let list = list
            .as_array()
            .ok_or_else(|| bad("'events' is not a list"))?;
        let mut set = BTreeSet::new();
        for event in list {
            let text = event
                .as_str()
                .ok_or_else(|| bad("an event that is not a string"))?;
            let mut words: Vec<&str> = text.split(' ').collect();
            if words.iter().skip(1).any(|w| ignore.contains(w)) {
                continue;
            }
            // Overlaps and hits name two actors, in either order; an AI move's
            // events name the pawn and then the result.
            if matches!(words[0], "BeginOverlap" | "EndOverlap" | "Hit") {
                words[1..].sort_unstable();
            }
            set.insert(words.join(" "));
        }
        events.insert(frame as u64, set);
    }
    Ok(events)
}

/// The `"paths"` of a recording, by pawn, leaving out pawns in `ignore`.
pub fn parse_paths(text: &str, ignore: &[&str]) -> Result<Paths, String> {
    let mut paths = Paths::new();
    for (index, line) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let bad = |what: &str| format!("line {}: {what}", index + 1);
        let json = Json::parse(line).map_err(|e| bad(&e))?;
        let Some(list) = json.get("paths").and_then(Json::as_object) else {
            continue;
        };
        let frame = json
            .get("frame")
            .and_then(Json::as_f64)
            .ok_or_else(|| bad("no 'frame'"))? as u64;
        for (name, points) in list {
            if ignore.contains(&name.as_str()) {
                continue;
            }
            let points = points
                .as_array()
                .ok_or_else(|| bad("a path that is not a list"))?
                .iter()
                .map(|p| triple(Some(p)).ok_or_else(|| bad("a path point that is not [x,y,z]")))
                .collect::<Result<Vec<_>, _>>()?;
            paths.entry(name.clone()).or_default().push((frame, points));
        }
    }
    Ok(paths)
}

/// How two recordings' paths compare.
#[derive(Debug, Default, PartialEq)]
pub struct PathReport {
    /// Paths set in the same frame with the same number of points.
    pub compared: usize,
    /// The largest horizontal distance between their corresponding points:
    /// the distance, the pawn and the frame.
    pub max_error: Option<(f64, String, u64)>,
    /// Paths only one recording sets in a frame, or set with a different
    /// number of points: the pawn and the frame.
    pub differing: Vec<(String, u64)>,
}

/// Compares the paths of two recordings, pawn by pawn and frame by frame.
pub fn compare_paths(a: &Paths, b: &Paths) -> PathReport {
    let mut report = PathReport::default();
    let empty = Vec::new();
    let names: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    for name in names {
        let pa: BTreeMap<u64, &Vec<[f64; 3]>> = a
            .get(name)
            .unwrap_or(&empty)
            .iter()
            .map(|(f, p)| (*f, p))
            .collect();
        let pb: BTreeMap<u64, &Vec<[f64; 3]>> = b
            .get(name)
            .unwrap_or(&empty)
            .iter()
            .map(|(f, p)| (*f, p))
            .collect();
        let frames: BTreeSet<u64> = pa.keys().chain(pb.keys()).copied().collect();
        for frame in frames {
            match (pa.get(&frame), pb.get(&frame)) {
                (Some(x), Some(y)) if x.len() == y.len() => {
                    report.compared += 1;
                    for (p, q) in x.iter().zip(y.iter()) {
                        let e = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
                        if report.max_error.as_ref().is_none_or(|(m, ..)| e > *m) {
                            report.max_error = Some((e, name.clone(), frame));
                        }
                    }
                }
                _ => report.differing.push((name.clone(), frame)),
            }
        }
    }
    report
}

/// Frames listed by both recordings whose events differ: the frame, the
/// events only `a` has and those only `b` has.
pub fn compare_events(a: &Events, b: &Events) -> Vec<(u64, Vec<String>, Vec<String>)> {
    a.iter()
        .filter_map(|(frame, ea)| {
            let eb = b.get(frame)?;
            let only_a: Vec<String> = ea.difference(eb).cloned().collect();
            let only_b: Vec<String> = eb.difference(ea).cloned().collect();
            (!only_a.is_empty() || !only_b.is_empty()).then_some((*frame, only_a, only_b))
        })
        .collect()
}

/// The outcome of comparing two recordings.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub frames_compared: usize,
    /// Frames present in only one recording.
    pub unmatched_frames: usize,
    /// `(frame, actor)` for actors present on only one side of a shared frame (first few).
    pub missing: Vec<(u64, String)>,
    /// Largest location error (cm), with the frame and actor where it occurs.
    pub max_location: (f64, u64, String),
    /// Largest rotation error (degrees), with the frame and actor where it occurs.
    pub max_rotation: (f64, u64, String),
    /// First frame at which any actor exceeds the tolerance.
    pub first_divergence: Option<(u64, String)>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.frames_compared > 0
            && self.unmatched_frames == 0
            && self.missing.is_empty()
            && self.first_divergence.is_none()
    }

    pub fn lines(&self, tolerance: f64) -> Vec<String> {
        let mut out = vec![format!("frames compared: {}", self.frames_compared)];
        if self.unmatched_frames > 0 {
            out.push(format!(
                "frames in only one recording: {}",
                self.unmatched_frames
            ));
        }
        for (frame, actor) in &self.missing {
            out.push(format!(
                "frame {frame}: actor '{actor}' is in only one recording"
            ));
        }
        let worst = |label: &str, unit: &str, (error, frame, actor): &(f64, u64, String)| {
            if actor.is_empty() {
                format!("max {label} error: 0 {unit}")
            } else {
                format!("max {label} error: {error:.4} {unit} (frame {frame}, {actor})")
            }
        };
        out.push(worst("location", "cm", &self.max_location));
        out.push(worst("rotation", "deg", &self.max_rotation));
        match &self.first_divergence {
            Some((frame, actor)) => out.push(format!(
                "first error above tolerance {tolerance}: frame {frame}, {actor}"
            )),
            None => out.push(format!("no error above tolerance {tolerance}")),
        }
        out.push(if self.passed() { "MATCH" } else { "MISMATCH" }.to_string());
        out
    }
}

/// Compares frame by frame. `tolerance` applies to both cm and degrees.
pub fn compare(a: &Frames, b: &Frames, tolerance: f64) -> Report {
    let mut report = Report {
        frames_compared: 0,
        unmatched_frames: a.keys().filter(|f| !b.contains_key(f)).count()
            + b.keys().filter(|f| !a.contains_key(f)).count(),
        missing: Vec::new(),
        max_location: (0.0, 0, String::new()),
        max_rotation: (0.0, 0, String::new()),
        first_divergence: None,
    };
    for (&frame, actors_a) in a {
        let Some(actors_b) = b.get(&frame) else {
            continue;
        };
        report.frames_compared += 1;
        let only_one = actors_a
            .keys()
            .filter(|n| !actors_b.contains_key(*n))
            .chain(actors_b.keys().filter(|n| !actors_a.contains_key(*n)));
        for name in only_one {
            if report.missing.len() < 10 {
                report.missing.push((frame, name.clone()));
            }
        }
        for (name, (loc_a, rot_a)) in actors_a {
            let Some((loc_b, rot_b)) = actors_b.get(name) else {
                continue;
            };
            let loc = (0..3)
                .map(|i| (loc_a[i] - loc_b[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            let rot = rotation_between(*rot_a, *rot_b);
            if loc > report.max_location.0 {
                report.max_location = (loc, frame, name.clone());
            }
            if rot > report.max_rotation.0 {
                report.max_rotation = (rot, frame, name.clone());
            }
            if (loc > tolerance || rot > tolerance) && report.first_divergence.is_none() {
                report.first_divergence = Some((frame, name.clone()));
            }
        }
    }
    report
}

/// The angle (degrees) of the turn from one orientation to the other, so two
/// ways of writing the same rotation, such as pitch 100 and pitch 80 turned
/// round in yaw and roll, do not differ.
fn rotation_between(a: [f64; 3], b: [f64; 3]) -> f64 {
    let qa = Rotator::new(a[0], a[1], a[2]).quaternion();
    let qb = Rotator::new(b[0], b[1], b[2]).quaternion();
    let dot = (qa.x * qb.x + qa.y * qb.y + qa.z * qb.z + qa.w * qb.w).abs();
    2.0 * dot.min(1.0).acos().to_degrees()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unrealrs_engine::script::Session;
    use unrealrs_engine::World;

    fn record(script: &str) -> Frames {
        let mut session = Session::new(World::new);
        session.frame_log = Some(Vec::new());
        assert_eq!(session.run_script(script).1, None);
        parse(&session.frame_log.unwrap().join("\n")).unwrap()
    }

    const DROP: &str = "spawn Actor Floor loc=0,0,-10 box=500,500,10 collision=block\n\
                        spawn Actor Ball loc=0,0,200 radius=10 collision=block vel=50,0,0 bounce=0.5\n";

    #[test]
    fn identical_runs_match() {
        let a = record(&format!("{DROP}run 120"));
        let report = compare(&a, &record(&format!("{DROP}run 120")), 0.001);
        assert_eq!(report.frames_compared, 120);
        assert!(report.passed(), "{report:?}");
        assert_eq!(report.max_location.0, 0.0);
    }

    #[test]
    fn a_different_gravity_diverges_from_the_first_frame() {
        let a = record(&format!("{DROP}run 60"));
        let b = record(&format!("set gravity_z=-490\n{DROP}run 60"));
        let report = compare(&a, &b, 0.01);
        assert!(!report.passed());
        assert_eq!(report.first_divergence, Some((1, "Ball".to_string())));
        assert_eq!(report.max_location.2, "Ball");
        assert!(report.lines(0.01).last().unwrap() == "MISMATCH");
        // Within a loose enough tolerance the same pair passes.
        assert!(compare(&a, &b, 1000.0).passed());
    }

    #[test]
    fn missing_actors_and_frames_are_reported() {
        let a = record(&format!("{DROP}run 10"));
        let b = record(&format!("{DROP}spawn Actor Extra\nrun 12"));
        let report = compare(&a, &b, 0.01);
        assert_eq!(report.frames_compared, 10);
        assert_eq!(report.unmatched_frames, 2);
        assert_eq!(report.missing[0], (1, "Extra".to_string()));
        assert!(!report.passed());
        assert!(
            !compare(&Frames::new(), &Frames::new(), 1.0).passed(),
            "nothing compared"
        );
    }

    #[test]
    fn events_compare_whatever_order_the_actors_are_named_in() {
        let a = parse_events(
            "{\"frame\":1,\"actors\":{},\"events\":[\"Hit A B\",\"Hit B A\"]}\n\
             {\"frame\":2,\"actors\":{},\"events\":[\"BeginOverlap A C\"]}",
            &[],
        )
        .unwrap();
        let b = parse_events(
            "{\"frame\":1,\"actors\":{},\"events\":[\"Hit B A\"]}\n\
             {\"frame\":2,\"actors\":{},\"events\":[]}",
            &[],
        )
        .unwrap();
        assert_eq!(
            compare_events(&a, &b),
            vec![(2, vec!["BeginOverlap A C".to_string()], vec![])]
        );
        // A recording without events is not compared, nor are ignored actors.
        let none = parse_events("{\"frame\":2,\"actors\":{}}", &[]).unwrap();
        assert!(compare_events(&a, &none).is_empty());
        let ignored = parse_events(
            "{\"frame\":2,\"actors\":{},\"events\":[\"BeginOverlap A C\"]}",
            &["C"],
        )
        .unwrap();
        assert!(ignored[&2].is_empty());
    }

    #[test]
    fn paths_compare_point_by_point_and_report_ones_set_differently() {
        let a = parse_paths(
            "{\"frame\":1,\"actors\":{},\"paths\":{\"P\":[[0,0,10],[100,0,10]],\"Q\":[[0,0,0],[5,5,0]]}}\n\
             {\"frame\":9,\"actors\":{},\"paths\":{\"P\":[]}}",
            &[],
        )
        .unwrap();
        let b = parse_paths(
            "{\"frame\":1,\"actors\":{},\"paths\":{\"P\":[[0,0,12],[103,4,10]],\"Q\":[[0,0,0],[2,2,0],[5,5,0]]}}\n\
             {\"frame\":10,\"actors\":{},\"paths\":{\"P\":[]}}",
            &[],
        )
        .unwrap();
        let report = compare_paths(&a, &b);
        assert_eq!(report.compared, 1);
        assert_eq!(report.max_error, Some((5.0, "P".to_string(), 1)));
        assert_eq!(
            report.differing,
            vec![("P".into(), 9), ("P".into(), 10), ("Q".into(), 1)]
        );
        assert!(parse_paths("{\"frame\":1,\"actors\":{},\"paths\":{\"P\":[[1]]}}", &[]).is_err());
    }

    #[test]
    fn rotation_error_ignores_how_a_rotation_is_written() {
        // Pitch 100 is pitch 80 turned round: the same orientation.
        assert!(rotation_between([100.0, 0.0, 0.0], [80.0, 180.0, 180.0]) < 1e-6);
        assert!((rotation_between([0.0, 0.0, 0.0], [0.0, 0.0, 30.0]) - 30.0).abs() < 1e-9);
    }

    #[test]
    fn rotation_error_wraps_around() {
        let line = |yaw: f64| {
            format!(r#"{{"frame":1,"actors":{{"A":{{"loc":[0,0,0],"rot":[0,{yaw},0]}}}}}}"#)
        };
        let (a, b) = (parse(&line(179.0)).unwrap(), parse(&line(-179.0)).unwrap());
        assert!((compare(&a, &b, 5.0).max_rotation.0 - 2.0).abs() < 1e-9);
        assert!(parse("{\"frame\":1}").is_err());
        assert!(parse("nonsense").is_err());
    }
}
