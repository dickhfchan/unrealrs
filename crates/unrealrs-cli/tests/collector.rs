//! Plays the sample game headlessly through the `unrealrs` binary, with
//! input injected by the script.

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn the_sample_game_plays_headlessly_with_injected_input() {
    let scene = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/collector.ues"
    ))
    .unwrap();
    let script = format!("{scene}\npress Player W\nrun 120\nrelease Player W\nrun 1\nview\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_unrealrs"))
        .args(["run", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for coin in ["Coin1", "Coin2", "Coin3"] {
        assert!(text.contains(&format!("Collected {coin} (+1)")), "{text}");
    }
    // The view is the spring arm's camera behind the player.
    let view = text.lines().last().unwrap();
    assert!(
        view.starts_with("{\"loc\":[") && view.ends_with("\"fov\":90}"),
        "{view}"
    );
}
