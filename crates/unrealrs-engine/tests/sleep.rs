//! When simulated bodies fall asleep, against UE 5.8.4: each body's last hit
//! frame with "Simulation Generates Hit Events" on, from the rigid-body probes
//! recorded again with `hitevents=true` (`recordings/sleep_frames.tsv`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use unrealrs_engine::script::Session;
use unrealrs_engine::World;

fn conformance() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../conformance/unreal"
    ))
}

/// The probe, with every simulated actor generating hit events if `all`, as
/// the sleep frames were recorded.
fn with_hit_events(scene: &str, all: bool) -> String {
    let path = conformance().join("probes").join(format!("{scene}.ues"));
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| {
            if all
                && l.starts_with("spawn ")
                && l.contains(" physics=true")
                && !l.contains("hitevents=")
            {
                format!("{l} hitevents=true")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each body's last frame with a hit, in unrealrs.
fn last_hits(scene: &str, all: bool) -> BTreeMap<String, u64> {
    let mut s = Session::new(World::new);
    s.base_dir = Some(conformance().join("probes"));
    let (out, error) = s.run_script(&with_hit_events(scene, all));
    assert_eq!(error, None, "{scene}");
    let mut last = BTreeMap::new();
    for line in out {
        let Some(rest) = line.strip_prefix("[frame") else {
            continue;
        };
        let Some((frame, message)) = rest.split_once(" t=") else {
            continue;
        };
        let frame: u64 = frame.trim().parse().unwrap();
        let words: Vec<&str> = message.split_whitespace().collect();
        if words.get(1) == Some(&"Hit") && words.len() >= 4 {
            last.insert(words[2].to_string(), frame);
        }
    }
    last
}

#[test]
fn bodies_fall_asleep_when_unreals_do() {
    let table = std::fs::read_to_string(conformance().join("recordings/sleep_frames.tsv")).unwrap();
    let mut by_scene: BTreeMap<&str, Vec<(&str, u64)>> = BTreeMap::new();
    for line in table.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        by_scene
            .entry(f[0])
            .or_default()
            .push((f[1], f[2].parse().unwrap()));
    }
    let (mut bodies, mut exact, mut near) = (0, 0, 0);
    for (scene, expected) in &by_scene {
        let ours = last_hits(scene, true);
        for &(body, frame) in expected {
            let d = ours.get(body).map_or(u64::MAX, |&f| f.abs_diff(frame));
            bodies += 1;
            exact += usize::from(d == 0);
            near += usize::from(d <= 2);
        }
    }
    assert_eq!(bodies, 426);
    // 382 within 2 frames and 279 on Unreal's frame when fitted.
    assert!(
        near >= 380 && exact >= 275,
        "{near} within 2 frames, {exact} exact, of {bodies}"
    );
}

#[test]
fn a_body_generating_hit_events_reports_each_frame_it_touches_while_awake() {
    // rigid_hit_events.ues: `Rest` from frame 1 to 5, when it sleeps; `PairA`
    // hits `PairB` (which generates none) once; the floor never reports.
    let ours = last_hits("rigid_hit_events", false);
    assert_eq!(ours.get("Rest"), Some(&5));
    assert!(
        !ours.contains_key("Floor") && !ours.contains_key("PairB") && !ours.contains_key("Off")
    );
}
