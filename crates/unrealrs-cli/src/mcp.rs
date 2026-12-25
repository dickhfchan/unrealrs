//! A Model Context Protocol server over stdio: newline-delimited JSON-RPC 2.0.
//! One world lives for the whole connection.

use std::io::{BufRead, Write};
use std::process::ExitCode;

use unrealrs_core::Json;
use unrealrs_engine::script::{Session, HELP};
use unrealrs_engine::World;

const DEFAULT_PROTOCOL: &str = "2025-06-18";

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
            "reset",
            "Discard the world and start again with an empty one.",
            vec![],
            &[],
        ),
    ])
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
        assert_eq!(names, ["exec", "inspect", "reset"]);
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
