//! A Model Context Protocol server over stdio: newline-delimited JSON-RPC 2.0.
//! One world lives for the whole connection.

use std::io::{BufRead, Write};
use std::process::ExitCode;

use unrealrs_core::Json;
use unrealrs_engine::script::{Session, HELP};
use unrealrs_engine::World;

const DEFAULT_PROTOCOL: &str = "2025-06-18";

thread_local! {
    /// The game the `play` tool serves, if it is running.
    static PLAYING: std::cell::RefCell<Option<crate::play::Server>> =
        const { std::cell::RefCell::new(None) };
}

pub fn serve(allow_fs: bool, make_world: fn() -> World) -> ExitCode {
    let mut session = Session::new(make_world);
    session.allow_fs = allow_fs;
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            return ExitCode::FAILURE;
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle(&mut session, &line) {
            if writeln!(stdout, "{response}")
                .and_then(|()| stdout.flush())
                .is_err()
            {
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

fn response(id: Json, result: Json) -> Json {
    Json::obj(vec![
        ("jsonrpc", Json::str("2.0")),
        ("id", id),
        ("result", result),
    ])
}

fn error(id: Json, code: f64, message: &str) -> Json {
    let body = Json::obj(vec![
        ("code", Json::Num(code)),
        ("message", Json::str(message)),
    ]);
    Json::obj(vec![
        ("jsonrpc", Json::str("2.0")),
        ("id", id),
        ("error", body),
    ])
}

fn tool(name: &str, description: &str, properties: Vec<(&str, Json)>, required: &[&str]) -> Json {
    let schema = Json::obj(vec![
        ("type", Json::str("object")),
        ("properties", Json::obj(properties)),
        (
            "required",
            Json::Arr(required.iter().map(|r| Json::str(*r)).collect()),
        ),
    ]);
    Json::obj(vec![
        ("name", Json::str(name)),
        ("description", Json::str(description)),
        ("inputSchema", schema),
    ])
}

fn tools() -> Json {
    let script = Json::obj(vec![
        ("type", Json::str("string")),
        ("description", Json::str(format!("Scene script. {HELP}"))),
    ]);
    Json::Arr(vec![
        tool(
            "exec",
            "Run scene-script commands against the session's world: spawn actors, advance \
             frames, trace, dump, and define game logic as Blueprint script classes \
             (class <Name> : <Parent> ... end, with var, event and function blocks). \
             Returns the event log and command output. The world persists between calls.",
            vec![("script", script)],
            &["script"],
        ),
        tool(
            "inspect",
            "Return a world's state as JSON: the session's world, or with `net clients=` \
             one of its clients (`client1`, ...).",
            vec![(
                "world",
                Json::obj(vec![
                    ("type", Json::str("string")),
                    (
                        "description",
                        Json::str("server (the default) or client<N>"),
                    ),
                ]),
            )],
            &[],
        ),
        tool(
            "screenshot",
            "Look at the world: a PNG of it drawn as the play page draws it (flat-shaded \
             collision shapes; a color:rrggbb tag sets an actor's colour, overlap shapes are \
             translucent, a grid marks the floor every 100 cm). Seen through the player's \
             camera, else from above the whole scene, unless a view is given. Also returns \
             the frame number, the view, the HUD text and the widgets (which the picture \
             leaves out).",
            vec![
                (
                    "width",
                    number_arg("pixels across, 16 to 1920 (default 640)"),
                ),
                (
                    "height",
                    number_arg("pixels down, 16 to 1080 (default 360)"),
                ),
                (
                    "location",
                    vector_arg("the eye [x, y, z] in cm; with rotation, the view to use"),
                ),
                (
                    "rotation",
                    vector_arg("the view's [pitch, yaw, roll] in degrees"),
                ),
                (
                    "fov",
                    number_arg("horizontal field of view in degrees (default 90)"),
                ),
                (
                    "camera",
                    Json::obj(vec![
                        ("type", Json::str("string")),
                        (
                            "description",
                            Json::str("player (the default) or overview: from above the scene"),
                        ),
                    ]),
                ),
                (
                    "world",
                    Json::obj(vec![
                        ("type", Json::str("string")),
                        (
                            "description",
                            Json::str("server (the default) or client<N>"),
                        ),
                    ]),
                ),
            ],
            &[],
        ),
        tool(
            "play",
            "Serve the game this session built for a person to play in a browser: the \
             scene script savescene would write (the world as built, before any playtest), \
             run by the play server as `unrealrs play` runs a file. Returns the URL. \
             Calling it again replaces the game with the session's current one; stop=true \
             ends it.",
            vec![
                (
                    "port",
                    number_arg("the port on 127.0.0.1 (default: any free one)"),
                ),
                (
                    "stop",
                    Json::obj(vec![
                        ("type", Json::str("boolean")),
                        ("description", Json::str("stop the game being served")),
                    ]),
                ),
            ],
            &[],
        ),
        tool(
            "reset",
            "Discard the world and start again with an empty one.",
            vec![],
            &[],
        ),
    ])
}

fn number_arg(description: &str) -> Json {
    Json::obj(vec![
        ("type", Json::str("number")),
        ("description", Json::str(description)),
    ])
}

fn vector_arg(description: &str) -> Json {
    Json::obj(vec![
        ("type", Json::str("array")),
        ("items", Json::obj(vec![("type", Json::str("number"))])),
        ("description", Json::str(description)),
    ])
}

/// The three numbers of a `[x, y, z]` argument.
fn triple_arg(arguments: Option<&Json>, key: &str) -> Result<Option<[f64; 3]>, String> {
    let Some(value) = arguments.and_then(|a| a.get(key)) else {
        return Ok(None);
    };
    let items = value
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or(format!("'{key}' must be an array of three numbers"))?;
    let mut out = [0.0; 3];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = item
            .as_f64()
            .ok_or(format!("'{key}' must be an array of three numbers"))?;
    }
    Ok(Some(out))
}

/// Takes a screenshot as the `screenshot` tool's arguments ask.
fn screenshot(session: &Session, arguments: Option<&Json>) -> Result<Json, String> {
    use unrealrs_core::{Rotator, Vector};
    use unrealrs_engine::camera::ViewInfo;
    use unrealrs_engine::render;
    let size = |key: &str, default: f64, max: f64| -> Result<usize, String> {
        match arguments.and_then(|a| a.get(key)) {
            None => Ok(default as usize),
            Some(v) => v
                .as_f64()
                .filter(|n| (16.0..=max).contains(n))
                .map(|n| n.round() as usize)
                .ok_or(format!("'{key}' must be a number from 16 to {max}")),
        }
    };
    let (width, height) = (
        size("width", 640.0, 1920.0)?,
        size("height", 360.0, 1080.0)?,
    );
    let name = arguments
        .and_then(|a| a.get("world"))
        .and_then(Json::as_str)
        .unwrap_or("server");
    let world = session
        .world_named(name)
        .ok_or(format!("no world named '{name}'"))?;
    let fov = match arguments.and_then(|a| a.get("fov")) {
        None => 90.0,
        Some(v) => v.as_f64().ok_or("'fov' must be a number")?,
    };
    let camera = arguments
        .and_then(|a| a.get("camera"))
        .and_then(Json::as_str)
        .unwrap_or("player");
    let view = match (
        triple_arg(arguments, "location")?,
        triple_arg(arguments, "rotation")?,
    ) {
        (Some(l), Some(r)) => Some(ViewInfo {
            location: Vector::new(l[0], l[1], l[2]),
            rotation: Rotator::new(r[0], r[1], r[2]),
            fov,
        }),
        (None, None) => match camera {
            "player" => None,
            "overview" => Some(render::overview(&render::draw_list(world))),
            _ => return Err(format!("unknown camera '{camera}' (player or overview)")),
        },
        _ => return Err("give both 'location' and 'rotation', or neither".into()),
    };
    let (image, view) = render::screenshot(world, view, width, height);
    let mut text = format!("frame {} view {}", world.frame(), view.to_json());
    if !world.hud.is_empty() {
        text.push_str(&format!("\nhud: {}", world.hud));
    }
    if !world.presentation.widgets.is_empty() {
        // The picture leaves the widgets out; list them.
        text.push_str(&format!("\nwidgets: {}", world.presentation.widgets_json()));
    }
    let png = render::encode_png(&image);
    let content = vec![
        Json::obj(vec![
            ("type", Json::str("image")),
            ("data", Json::Str(render::base64(&png))),
            ("mimeType", Json::str("image/png")),
        ]),
        Json::obj(vec![("type", Json::str("text")), ("text", Json::Str(text))]),
    ];
    Ok(Json::obj(vec![
        ("content", Json::Arr(content)),
        ("isError", Json::Bool(false)),
    ]))
}

fn text_result(text: String, is_error: bool) -> Json {
    let content = Json::obj(vec![("type", Json::str("text")), ("text", Json::Str(text))]);
    Json::obj(vec![
        ("content", Json::Arr(vec![content])),
        ("isError", Json::Bool(is_error)),
    ])
}

fn call_tool(session: &mut Session, params: Option<&Json>) -> Result<Json, String> {
    let name = params
        .and_then(|p| p.get("name"))
        .and_then(Json::as_str)
        .ok_or("missing tool name")?;
    let arguments = params.and_then(|p| p.get("arguments"));
    match name {
        "exec" => {
            let script = arguments
                .and_then(|a| a.get("script"))
                .and_then(Json::as_str)
                .ok_or("exec requires a string 'script' argument")?;
            let (mut lines, failure) = session.run_script(script);
            let failed = failure.is_some();
            lines.extend(failure.map(|e| format!("error: {e}")));
            Ok(text_result(lines.join("\n"), failed))
        }
        "inspect" => {
            let name = arguments
                .and_then(|a| a.get("world"))
                .and_then(Json::as_str)
                .unwrap_or("server");
            match session.world_named(name) {
                Some(world) => Ok(text_result(world.to_json(), false)),
                None => Ok(text_result(format!("no world named '{name}'"), true)),
            }
        }
        "screenshot" => match screenshot(session, arguments) {
            Ok(result) => Ok(result),
            Err(e) => Ok(text_result(e, true)),
        },
        "play" => {
            let stop = arguments
                .and_then(|a| a.get("stop"))
                .is_some_and(|v| matches!(v, Json::Bool(true)));
            let port = match arguments.and_then(|a| a.get("port")).and_then(Json::as_f64) {
                Some(p) if (0.0..=65535.0).contains(&p) && p.fract() == 0.0 => p as u16,
                Some(p) => return Ok(text_result(format!("port: not a port number: {p}"), true)),
                None => 0,
            };
            if let Some(old) = PLAYING.with(|p| p.borrow_mut().take()) {
                old.stop();
            }
            if stop {
                return Ok(text_result("The game is stopped".to_string(), false));
            }
            let script = session.scene_script();
            match crate::play::start(
                &script,
                session.base_dir.clone(),
                session.allow_fs,
                port,
                session.world_factory(),
            ) {
                Ok(server) => {
                    let text = format!(
                        "Playing at http://{}/ ({} lines of scene script). Open it in a \
                         browser: WASD or the arrows move, the mouse looks (click to capture \
                         it), space jumps.",
                        server.address,
                        script.lines().filter(|l| !l.starts_with('#')).count()
                    );
                    PLAYING.with(|p| *p.borrow_mut() = Some(server));
                    Ok(text_result(text, false))
                }
                Err(e) => Ok(text_result(format!("play: {e}"), true)),
            }
        }
        "reset" => {
            let allow_fs = session.allow_fs;
            *session = Session::new(session.world_factory());
            session.allow_fs = allow_fs;
            Ok(text_result("World reset".to_string(), false))
        }
        _ => Err(format!("unknown tool '{name}'")),
    }
}

/// Handles one message. Notifications (no `id`) produce no response.
fn handle(session: &mut Session, line: &str) -> Option<Json> {
    let message = match Json::parse(line) {
        Ok(m) => m,
        Err(e) => return Some(error(Json::Null, -32700.0, &e)),
    };
    let id = message.get("id").cloned()?;
    let Some(method) = message.get("method").and_then(Json::as_str) else {
        return Some(error(id, -32600.0, "missing method"));
    };
    let params = message.get("params");
    Some(match method {
        "initialize" => {
            let version = params
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Json::as_str)
                .unwrap_or(DEFAULT_PROTOCOL);
            let info = Json::obj(vec![
                ("name", Json::str("unrealrs")),
                ("version", Json::str(env!("CARGO_PKG_VERSION"))),
            ]);
            let capabilities = Json::obj(vec![("tools", Json::obj(vec![]))]);
            response(
                id,
                Json::obj(vec![
                    ("protocolVersion", Json::str(version)),
                    ("capabilities", capabilities),
                    ("serverInfo", info),
                ]),
            )
        }
        "ping" => response(id, Json::obj(vec![])),
        "tools/list" => response(id, Json::obj(vec![("tools", tools())])),
        "tools/call" => match call_tool(session, params) {
            Ok(result) => response(id, result),
            Err(e) => error(id, -32602.0, &e),
        },
        _ => error(id, -32601.0, &format!("method not found: {method}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(session: &mut Session, request: &str) -> Json {
        handle(session, request).expect("expected a response")
    }

    fn tool_text(reply: &Json) -> (&str, bool) {
        let result = reply.get("result").expect("result");
        let text = result.get("content").and_then(Json::as_array).unwrap()[0]
            .get("text")
            .and_then(Json::as_str)
            .unwrap();
        (text, result.get("isError") == Some(&Json::Bool(true)))
    }

    #[test]
    fn handshake_and_tool_listing() {
        let mut s = Session::new(World::new);
        let init = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        );
        let result = init.get("result").unwrap();
        assert_eq!(
            result.get("protocolVersion").and_then(Json::as_str),
            Some("2025-03-26")
        );
        assert!(handle(
            &mut s,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none());
        let list = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#,
        );
        assert_eq!(list.get("id").and_then(Json::as_str), Some("a"));
        let tools = list
            .get("result")
            .and_then(|r| r.get("tools"))
            .and_then(Json::as_array)
            .unwrap();
        let names: Vec<_> = tools
            .iter()
            .filter_map(|t| t.get("name")?.as_str())
            .collect();
        assert_eq!(names, ["exec", "inspect", "screenshot", "play", "reset"]);
    }

    #[test]
    fn play_serves_the_game_the_session_built() {
        use std::io::{Read, Write};
        let mut s = Session::new(World::new);
        s.allow_fs = false;
        call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"exec","arguments":{"script":"spawn Actor Floor box=500,500,10 collision=block\nspawn Pawn P loc=0,0,100 capsule=34,88 collision=block walk=0,0 player=true\nrun 30\nimpulse P 0,0,500"}}}"#,
        );
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"play","arguments":{}}}"#,
        );
        let (text, is_error) = tool_text(&reply);
        assert!(!is_error, "{text}");
        let address = text
            .strip_prefix("Playing at http://")
            .and_then(|t| t.split('/').next())
            .unwrap()
            .to_string();
        assert!(text.contains("(2 lines of scene script)"), "{text}");
        let get = |path: &str| {
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut body = String::new();
            stream.read_to_string(&mut body).unwrap();
            body
        };
        let frame = get("/frame");
        assert!(frame.starts_with("HTTP/1.1 200"), "{frame}");
        assert!(
            frame.contains("\"actor\":\"P\"") || frame.contains("\"P\""),
            "{frame}"
        );
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"play","arguments":{"stop":true}}}"#,
        );
        assert_eq!(tool_text(&reply), ("The game is stopped", false));
        assert!(
            std::net::TcpStream::connect(&address).is_err(),
            "the port is closed"
        );
    }

    #[test]
    fn inspect_reads_a_client_world() {
        let mut s = Session::new(World::new);
        s.allow_fs = false;
        call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"exec","arguments":{"script":"net clients=1\nspawn ReplicatedActor Box Health=7\nrun 2"}}}"#,
        );
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inspect","arguments":{"world":"client1"}}}"#,
        );
        let (text, is_error) = tool_text(&reply);
        assert!(!is_error);
        assert!(text.contains("\"Health\":7"), "{text}");
        assert!(!text.contains("PC_client2"));
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect","arguments":{"world":"client2"}}}"#,
        );
        assert!(tool_text(&reply).1);
    }

    #[test]
    fn exec_keeps_state_between_calls_and_reports_errors() {
        let mut s = Session::new(World::new);
        s.allow_fs = false;
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"exec","arguments":{"script":"spawn Actor Wall loc=100,0,0 box=10,50,50 collision=block\ntrace 0,0,0 200,0,0"}}}"#,
        );
        let (text, is_error) = tool_text(&reply);
        assert!(!is_error);
        assert!(
            text.starts_with("Hit Wall time=0.4500 distance=90.000"),
            "{text}"
        );

        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inspect"}}"#,
        );
        assert!(tool_text(&reply).0.contains("\"name\":\"Wall\""));

        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"exec","arguments":{"script":"spawn Nope\nsave /tmp/x"}}}"#,
        );
        assert_eq!(
            tool_text(&reply),
            ("error: line 1: unknown class 'Nope'", true)
        );
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"exec","arguments":{"script":"save /tmp/x"}}}"#,
        );
        assert_eq!(
            tool_text(&reply),
            (
                "error: line 1: file access is disabled in this session",
                true
            )
        );

        call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"reset"}}"#,
        );
        assert!(s.world.actor_ids().is_empty());
        assert!(!s.allow_fs, "reset keeps the file-access setting");
    }

    #[test]
    fn screenshot_returns_a_png_of_the_view_and_reports_bad_arguments() {
        let mut s = Session::new(World::new);
        call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"exec","arguments":{"script":"spawn StaticMeshActor Floor loc=0,0,-10 box=500,500,10\nspawn Actor Ball loc=0,0,100 radius=50 tag=color:ff0000"}}}"#,
        );
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"screenshot","arguments":{"width":64,"height":32,"location":[-400,0,100],"rotation":[0,0,0]}}}"#,
        );
        let result = reply.get("result").unwrap();
        let content = result.get("content").and_then(Json::as_array).unwrap();
        assert_eq!(
            content[0].get("mimeType").and_then(Json::as_str),
            Some("image/png")
        );
        let data = content[0].get("data").and_then(Json::as_str).unwrap();
        assert!(data.starts_with("iVBORw0KGgo"), "{}", &data[..20]);
        let text = content[1].get("text").and_then(Json::as_str).unwrap();
        assert!(
            text.starts_with("frame 0 view {\"loc\":[-400,0,100]"),
            "{text}"
        );
        // No player: the overview.
        let reply = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
        );
        let content = reply.get("result").and_then(|r| r.get("content")).unwrap();
        assert_eq!(content.as_array().unwrap().len(), 2);
        let bad = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"screenshot","arguments":{"width":5000}}}"#,
        );
        let (text, failed) = tool_text(&bad);
        assert!(failed && text.contains("'width'"), "{text}");
        let bad = call(
            &mut s,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"screenshot","arguments":{"location":[0,0,0]}}}"#,
        );
        assert!(tool_text(&bad).1);
    }

    #[test]
    fn protocol_errors() {
        let mut s = Session::new(World::new);
        let code = |reply: &Json| {
            reply
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(Json::as_f64)
        };
        assert_eq!(code(&call(&mut s, "not json")), Some(-32700.0));
        assert_eq!(
            code(&call(&mut s, r#"{"id":1,"method":"nope"}"#)),
            Some(-32601.0)
        );
        assert_eq!(code(&call(&mut s, r#"{"id":1}"#)), Some(-32600.0));
        let bad_tool = r#"{"id":1,"method":"tools/call","params":{"name":"nope"}}"#;
        assert_eq!(code(&call(&mut s, bad_tool)), Some(-32602.0));
        let no_script = r#"{"id":1,"method":"tools/call","params":{"name":"exec","arguments":{}}}"#;
        assert_eq!(code(&call(&mut s, no_script)), Some(-32602.0));
    }
}
