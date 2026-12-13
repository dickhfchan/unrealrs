//! `unrealrs`: drives the headless runtime from a scene script, or serves it
//! to an agent as an MCP server.

mod compare;
mod mcp;

use std::io::Read;
use std::process::ExitCode;

use unrealrs_engine::script::{Session, HELP};
use unrealrs_engine::World;

const USAGE: &str = "\
unrealrs - headless Unreal-style gameplay runtime

USAGE:
    unrealrs run <scene.ues | -> [--frames <out.jsonl>]
                                     run a scene script (- reads stdin); --frames
                                     records every actor's pose each frame
    unrealrs compare <a.jsonl> <b.jsonl> [tolerance] [--ignore <Name,Name,...>]
                                     compare two recordings (default 0.01 cm/deg),
                                     leaving out the named actors; exits 1 if they differ
    unrealrs classes                 list spawnable classes
    unrealrs mcp [--allow-fs]        serve the runtime over MCP on stdio;
                                     save/load are disabled unless --allow-fs

SCRIPT
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["classes"] => {
            for (name, parent) in World::new().classes() {
                println!("{name} : {}", parent.as_deref().unwrap_or("-"));
            }
            ExitCode::SUCCESS
        }
        ["run", path] => run(path, None),
        ["run", path, "--frames", out] => run(path, Some(out)),
        ["compare", a, b] => compare_files(a, b, "0.01", ""),
        ["compare", a, b, "--ignore", names] => compare_files(a, b, "0.01", names),
        ["compare", a, b, tolerance] => compare_files(a, b, tolerance, ""),
        ["compare", a, b, tolerance, "--ignore", names] => compare_files(a, b, tolerance, names),
        ["mcp"] => mcp::serve(false),
        ["mcp", "--allow-fs"] => mcp::serve(true),
        _ => {
            eprint!("{USAGE}{HELP}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &str, frames_out: Option<&str>) -> ExitCode {
    let source = if path == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map(|_| s)
    } else {
        std::fs::read_to_string(path)
    };
    let source = match source {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut session = Session::new(World::new);
    // Files a script names (mesh=) are found beside it.
    if path != "-" {
        session.base_dir = std::path::Path::new(path).parent().map(|d| d.to_path_buf());
    }
    session.frame_log = frames_out.map(|_| Vec::new());
    let (output, error) = session.run_script(&source);
    for line in output {
        println!("{line}");
    }
    if let (Some(out), Some(frames)) = (frames_out, &session.frame_log) {
        let mut text = frames.join("\n");
        text.push('\n');
        if let Err(e) = std::fs::write(out, text) {
            eprintln!("error: cannot write {out}: {e}");
            return ExitCode::FAILURE;
        }
    }
    match error {
        Some(e) => {
            eprintln!("error: {path}: {e}");
            ExitCode::FAILURE
        }
        None => ExitCode::SUCCESS,
    }
}

fn compare_files(a_path: &str, b_path: &str, tolerance: &str, ignore: &str) -> ExitCode {
    let (a, b) = (a_path, b_path);
    let ignore: Vec<&str> = ignore.split(',').filter(|n| !n.is_empty()).collect();
    let tolerance = match tolerance.parse::<f64>() {
        Ok(t) if t >= 0.0 => t,
        _ => {
            eprintln!("error: tolerance must be a non-negative number, got '{tolerance}'");
            return ExitCode::FAILURE;
        }
    };
    let load = |path: &str| {
        std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {path}: {e}"))
            .and_then(|text| compare::parse(&text).map_err(|e| format!("{path}: {e}")))
            .map(|mut frames| {
                for poses in frames.values_mut() {
                    poses.retain(|name, _| !ignore.contains(&name.as_str()));
                }
                frames
            })
    };
    let (a, b) = match (load(a), load(b)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let report = compare::compare(&a, &b, tolerance);
    let mut lines = report.lines(tolerance);
    let verdict = lines.pop();
    for line in &lines {
        println!("{line}");
    }
    // Events, where both recordings list them.
    let events = |path: &str| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| compare::parse_events(&text, &ignore).ok())
            .unwrap_or_default()
    };
    let (ea, eb) = (events(a_path), events(b_path));
    let differing = compare::compare_events(&ea, &eb);
    let both = ea.keys().filter(|f| eb.contains_key(f)).count();
    if both > 0 {
        println!(
            "event frames compared: {both}, differing: {}",
            differing.len()
        );
        for (frame, only_a, only_b) in differing.iter().take(5) {
            println!(
                "frame {frame}: events only in the first: {only_a:?}, only in the second: {only_b:?}"
            );
        }
    }
    // Paths, where both recordings list them: shown, but not judged.
    let paths = |path: &str| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| compare::parse_paths(&text, &ignore).ok())
            .unwrap_or_default()
    };
    let (pa, pb) = (paths(a_path), paths(b_path));
    if !pa.is_empty() && !pb.is_empty() {
        let paths = compare::compare_paths(&pa, &pb);
        let max = paths
            .max_error
            .as_ref()
            .map_or("none".to_string(), |(e, name, frame)| {
                format!("{e:.4} cm (frame {frame}, {name})")
            });
        println!(
            "paths compared: {}, max waypoint error: {max}, set differently: {}",
            paths.compared,
            paths.differing.len()
        );
        for (name, frame) in paths.differing.iter().take(5) {
            println!("path of {name} in frame {frame}: set differently");
        }
    }
    let passed = report.passed() && differing.is_empty();
    if passed != report.passed() {
        println!("MISMATCH");
    } else if let Some(verdict) = verdict {
        println!("{verdict}");
    }
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
